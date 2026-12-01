package io.github.hanumoka.zmbaton.server

import io.github.hanumoka.zmbaton.server.vault.VaultConfigurationException
import io.github.hanumoka.zmbaton.server.vault.VaultConfigurationFailureAnalyzer
import io.github.hanumoka.zmbaton.server.vault.VaultCrypto
import io.github.hanumoka.zmbaton.server.vault.VaultDecryptionException
import io.github.hanumoka.zmbaton.server.vault.VaultKek
import io.github.hanumoka.zmbaton.server.vault.VaultSettings
import org.junit.jupiter.api.Test
import org.springframework.mock.env.MockEnvironment
import java.util.Base64
import kotlin.test.assertContains
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse
import kotlin.test.assertNotEquals
import kotlin.test.assertNotNull

/**
 * Unit tests for AES-256-GCM envelope encryption and Fail-Closed KEK startup validation (DEC-0247).
 */
class VaultCryptoTests {

	private val b64Key = Base64.getEncoder().encodeToString(ByteArray(32) { (it + 1).toByte() })
	private val hexKey = (0 until 32).joinToString("") { "%02x".format(it + 10) }

	@Test
	fun `missing or invalid KEK fails closed at startup without leaking key material`() {
		val missing = assertFailsWith<VaultConfigurationException> {
			VaultSettings(MockEnvironment())
		}
		assertContains(missing.reason, "missing")
		val analysis = assertNotNull(VaultConfigurationFailureAnalyzer().analyze(missing))
		assertContains(analysis.description.orEmpty(), "refused to start")
		assertContains(analysis.action.orEmpty(), "ZM_BATON_VAULT_KEK")

		val shortKey = Base64.getEncoder().encodeToString(ByteArray(16) { 7 })
		val wrongLen = assertFailsWith<VaultConfigurationException> {
			VaultKek.parse("base64:$shortKey")
		}
		assertContains(wrongLen.reason, "32 bytes")
		assertFalse(wrongLen.message.orEmpty().contains(shortKey), "key material must not appear in error message")

		val badFormat = assertFailsWith<VaultConfigurationException> {
			VaultKek.parse("not-valid-base64%%%")
		}
		assertFalse(badFormat.message.orEmpty().contains("not-valid-base64%%%"))

		assertFailsWith<VaultConfigurationException> {
			VaultKek.parseKeyId("bad key id/with spaces")
		}
	}

	@Test
	fun `envelope encryption round-trips plaintext with base64 and hex KEKs and binds AAD`() {
		val envB64 = MockEnvironment()
			.withProperty("zm-baton.vault.kek", "base64:$b64Key")
			.withProperty("zm-baton.vault.kek-id", "kek-b64")
		val crypto = VaultCrypto(VaultSettings(envB64))

		val plaintext = "synthetic-api-key-roundtrip-001"
		val first = crypto.seal("vlt_item_a", 1, plaintext)
		val second = crypto.seal("vlt_item_a", 1, plaintext)

		assertEquals("kek-b64", first.kekKeyId)
		assertNotEquals(first.encryptedDek, second.encryptedDek, "fresh DEK and IV per seal")
		assertNotEquals(first.ciphertext, second.ciphertext, "fresh IV per seal")
		assertFalse(first.ciphertext.contains(plaintext))
		assertEquals(plaintext, crypto.open("vlt_item_a", 1, first.encryptedDek, first.ciphertext, first.kekKeyId))

		// Swapping item id or version no must fail GCM AAD authentication.
		assertFailsWith<VaultDecryptionException> {
			crypto.open("vlt_item_b", 1, first.encryptedDek, first.ciphertext, first.kekKeyId)
		}
		assertFailsWith<VaultDecryptionException> {
			crypto.open("vlt_item_a", 2, first.encryptedDek, first.ciphertext, first.kekKeyId)
		}
		// Mismatched KEK id fails cleanly.
		assertFailsWith<VaultDecryptionException> {
			crypto.open("vlt_item_a", 1, first.encryptedDek, first.ciphertext, "kek-other")
		}
		// Wrong KEK bytes fail decryption.
		val otherCrypto = VaultCrypto(
			VaultSettings(
				MockEnvironment()
					.withProperty("zm-baton.vault.kek", hexKey)
					.withProperty("zm-baton.vault.kek-id", "kek-b64"),
			),
		)
		assertFailsWith<VaultDecryptionException> {
			otherCrypto.open("vlt_item_a", 1, first.encryptedDek, first.ciphertext, first.kekKeyId)
		}

		// 64-char hex KEK round-trip works as well.
		val hexSealed = otherCrypto.seal("vlt_hex", 1, "synthetic-hex-secret")
		assertEquals("synthetic-hex-secret", otherCrypto.open("vlt_hex", 1, hexSealed.encryptedDek, hexSealed.ciphertext, hexSealed.kekKeyId))
	}
}
