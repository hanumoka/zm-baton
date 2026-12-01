package io.github.hanumoka.zmbaton.server.vault

import org.springframework.boot.diagnostics.AbstractFailureAnalyzer
import org.springframework.boot.diagnostics.FailureAnalysis
import org.springframework.core.env.Environment
import org.springframework.stereotype.Component
import java.nio.charset.StandardCharsets
import java.security.GeneralSecurityException
import java.security.SecureRandom
import java.util.Arrays
import java.util.Base64
import javax.crypto.Cipher
import javax.crypto.spec.GCMParameterSpec
import javax.crypto.spec.SecretKeySpec

/**
 * Thrown at startup when ZM_BATON_VAULT_KEK is missing or invalid (DEC-0247 Fail-Closed).
 * Never includes the raw key material in its message.
 */
class VaultConfigurationException(val reason: String) : IllegalStateException("zm-baton vault refuses to start: $reason")

/** Thrown when envelope decryption fails (wrong KEK, tampered ciphertext or mismatched AAD). */
class VaultDecryptionException(message: String, cause: Throwable? = null) : IllegalStateException(message, cause)

/** Explains a Fail-Closed vault KEK startup failure without logging any key material. */
class VaultConfigurationFailureAnalyzer : AbstractFailureAnalyzer<VaultConfigurationException>() {
	override fun analyze(rootFailure: Throwable, cause: VaultConfigurationException): FailureAnalysis =
		FailureAnalysis(
			"zm-baton server refused to start because the vault key encryption key (KEK) is invalid: ${cause.reason}",
			"Set ZM_BATON_VAULT_KEK to a 32-byte (256-bit) key encoded as Base64 (optional `base64:` prefix) or 64 hex characters, " +
				"and back it up separately from pg_dump (see docs/stage1/vault-kek-runbook.md).",
			cause,
		)
}

/** Pure KEK parser: accepts 32-byte Base64 (with optional `base64:` prefix) or 64-char hex. */
object VaultKek {
	const val KEY_BYTES = 32
	private val HEX = Regex("^[0-9a-fA-F]{64}$")
	private val KEY_ID = Regex("^[a-zA-Z0-9._-]{1,64}$")

	fun parse(raw: String?): ByteArray {
		val value = raw?.trim().orEmpty()
		if (value.isEmpty()) {
			throw VaultConfigurationException("ZM_BATON_VAULT_KEK is missing (32-byte key required)")
		}
		val bytes = when {
			value.startsWith("base64:", ignoreCase = true) -> decodeBase64(value.substring(7).trim())
			HEX.matches(value) -> decodeHex(value)
			else -> decodeBase64(value)
		}
		if (bytes.size != KEY_BYTES) {
			Arrays.fill(bytes, 0)
			throw VaultConfigurationException("ZM_BATON_VAULT_KEK must decode to exactly $KEY_BYTES bytes (got ${bytes.size} bytes)")
		}
		return bytes
	}

	fun parseKeyId(raw: String?): String {
		val id = raw?.trim().orEmpty().ifEmpty { "kek-v1" }
		if (!KEY_ID.matches(id)) {
			throw VaultConfigurationException("ZM_BATON_VAULT_KEK_ID must match ^[a-zA-Z0-9._-]{1,64}$")
		}
		return id
	}

	private fun decodeBase64(encoded: String): ByteArray {
		if (encoded.isEmpty()) {
			throw VaultConfigurationException("ZM_BATON_VAULT_KEK base64 payload is empty")
		}
		return try {
			Base64.getDecoder().decode(encoded)
		} catch (e: IllegalArgumentException) {
			throw VaultConfigurationException("ZM_BATON_VAULT_KEK is neither valid Base64 nor 64 hex characters")
		}
	}

	private fun decodeHex(hex: String): ByteArray {
		val out = ByteArray(KEY_BYTES)
		for (i in 0 until KEY_BYTES) {
			val hi = Character.digit(hex[i * 2], 16)
			val lo = Character.digit(hex[i * 2 + 1], 16)
			out[i] = ((hi shl 4) or lo).toByte()
		}
		return out
	}
}

/** Validated at Spring context startup (Fail-Closed) before the web server accepts traffic. */
@Component
class VaultSettings(env: Environment) {
	val kekId: String = VaultKek.parseKeyId(env.getProperty("zm-baton.vault.kek-id"))
	private val kekBytes: ByteArray = VaultKek.parse(env.getProperty("zm-baton.vault.kek"))

	internal fun kekKey(): SecretKeySpec = SecretKeySpec(kekBytes, "AES")
}

/** Envelope-encrypted fields stored in `vault_item_versions`. */
data class SealedEnvelope(
	val encryptedDek: String,
	val ciphertext: String,
	val kekKeyId: String,
)

/**
 * AES-256-GCM envelope encryption (DEC-0247):
 * 1. Generate a fresh 32-byte DEK per version.
 * 2. Encrypt plaintext with DEK + fresh 12-byte IV + AAD bound to `(vaultItemId, versionNo)`.
 * 3. Wrap DEK with KEK + fresh 12-byte IV + AAD bound to `(vaultItemId, versionNo, kekKeyId)`.
 * Working DEK and plaintext byte arrays are zeroed in finally blocks; JVM String/SecretKeySpec copies remain subject to GC.
 */
@Component
class VaultCrypto(private val settings: VaultSettings) {
	companion object {
		private const val TRANSFORMATION = "AES/GCM/NoPadding"
		private const val IV_BYTES = 12
		private const val TAG_BITS = 128
	}

	private val random = SecureRandom()

	val activeKekId: String get() = settings.kekId

	fun seal(vaultItemId: String, versionNo: Int, plaintext: String): SealedEnvelope {
		val dek = ByteArray(VaultKek.KEY_BYTES).also(random::nextBytes)
		val plainBytes = plaintext.toByteArray(StandardCharsets.UTF_8)
		try {
			val dekSpec = SecretKeySpec(dek, "AES")
			val encryptedSecret = gcmEncrypt(dekSpec, plainBytes, secretAad(vaultItemId, versionNo))
			val encryptedDek = gcmEncrypt(settings.kekKey(), dek, dekAad(vaultItemId, versionNo, settings.kekId))
			return SealedEnvelope(
				encryptedDek = Base64.getEncoder().encodeToString(encryptedDek),
				ciphertext = Base64.getEncoder().encodeToString(encryptedSecret),
				kekKeyId = settings.kekId,
			)
		} finally {
			Arrays.fill(dek, 0)
			Arrays.fill(plainBytes, 0)
		}
	}

	fun open(vaultItemId: String, versionNo: Int, encryptedDek: String, ciphertext: String, kekKeyId: String): String {
		if (kekKeyId != settings.kekId) {
			throw VaultDecryptionException("vault version was encrypted with KEK '$kekKeyId', but active KEK is '${settings.kekId}'")
		}
		val dek = try {
			gcmDecrypt(settings.kekKey(), decodeEnvelope(encryptedDek), dekAad(vaultItemId, versionNo, kekKeyId))
		} catch (e: GeneralSecurityException) {
			throw VaultDecryptionException("failed to unwrap vault DEK for $vaultItemId v$versionNo", e)
		}
		if (dek.size != VaultKek.KEY_BYTES) {
			Arrays.fill(dek, 0)
			throw VaultDecryptionException("unwrapped DEK has invalid length for $vaultItemId v$versionNo")
		}
		var plainBytes: ByteArray? = null
		try {
			val dekSpec = SecretKeySpec(dek, "AES")
			plainBytes = try {
				gcmDecrypt(dekSpec, decodeEnvelope(ciphertext), secretAad(vaultItemId, versionNo))
			} catch (e: GeneralSecurityException) {
				throw VaultDecryptionException("failed to decrypt vault secret for $vaultItemId v$versionNo", e)
			}
			return String(plainBytes, StandardCharsets.UTF_8)
		} finally {
			Arrays.fill(dek, 0)
			plainBytes?.let { Arrays.fill(it, 0) }
		}
	}

	private fun gcmEncrypt(key: SecretKeySpec, plain: ByteArray, aad: ByteArray): ByteArray {
		val iv = ByteArray(IV_BYTES).also(random::nextBytes)
		val cipher = Cipher.getInstance(TRANSFORMATION)
		cipher.init(Cipher.ENCRYPT_MODE, key, GCMParameterSpec(TAG_BITS, iv))
		cipher.updateAAD(aad)
		val body = cipher.doFinal(plain)
		return ByteArray(iv.size + body.size).also { out ->
			System.arraycopy(iv, 0, out, 0, iv.size)
			System.arraycopy(body, 0, out, iv.size, body.size)
		}
	}

	private fun gcmDecrypt(key: SecretKeySpec, blob: ByteArray, aad: ByteArray): ByteArray {
		if (blob.size <= IV_BYTES + TAG_BITS / 8) {
			throw VaultDecryptionException("encrypted vault payload is truncated")
		}
		val iv = blob.copyOfRange(0, IV_BYTES)
		val body = blob.copyOfRange(IV_BYTES, blob.size)
		val cipher = Cipher.getInstance(TRANSFORMATION)
		cipher.init(Cipher.DECRYPT_MODE, key, GCMParameterSpec(TAG_BITS, iv))
		cipher.updateAAD(aad)
		return cipher.doFinal(body)
	}

	private fun decodeEnvelope(encoded: String): ByteArray =
		try {
			Base64.getDecoder().decode(encoded)
		} catch (e: IllegalArgumentException) {
			throw VaultDecryptionException("stored vault envelope is not valid Base64", e)
		}

	private fun dekAad(vaultItemId: String, versionNo: Int, kekKeyId: String): ByteArray =
		"zm-baton:vault:dek:v1:$vaultItemId:$versionNo:$kekKeyId".toByteArray(StandardCharsets.UTF_8)

	private fun secretAad(vaultItemId: String, versionNo: Int): ByteArray =
		"zm-baton:vault:secret:v1:$vaultItemId:$versionNo".toByteArray(StandardCharsets.UTF_8)
}
