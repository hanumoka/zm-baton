package io.github.hanumoka.zmbaton.server

import java.security.SecureRandom
import java.util.UUID

/**
 * Prefixed, time-ordered identifiers (contract v1 "식별자"): `wrk_<uuidv7>`, `run_<uuidv7>`, `dlg_<uuidv7>`.
 */
object Ids {
	private val random = SecureRandom()

	fun workItem(): String = "wrk_" + uuidV7()

	fun run(): String = "run_" + uuidV7()

	fun delegation(): String = "dlg_" + uuidV7()

	fun device(): String = "dev_" + uuidV7()

	fun session(): String = "ses_" + uuidV7()

	fun inbox(): String = "inb_" + uuidV7()

	fun notice(): String = "ntc_" + uuidV7()

	fun event(): String = "evt_" + uuidV7()

	fun project(): String = "prj_" + uuidV7()

	fun decision(): String = "dcs_" + uuidV7()

	fun review(): String = "rvw_" + uuidV7()

	fun question(): String = "qst_" + uuidV7()

	/** An instruction a person sends to a running executor. Beyond the contract's prefixes, like `aud_`. */
	fun input(): String = "inp_" + uuidV7()

	/** Approvals have no contract prefix either; `apv_` keeps them readable. */
	fun approval(): String = "apv_" + uuidV7()

	fun document(): String = "doc_" + uuidV7()

	/** Document versions have no contract prefix; `dvr_` keeps them readable. */
	fun documentVersion(): String = "dvr_" + uuidV7()

	/** An AI account reference (contract "식별자" `acc_`): never a login, only whose account it is. */
	fun account(): String = "acc_" + uuidV7()

	/** A usage signal has no contract prefix; `usg_` keeps it readable. */
	fun usageSignal(): String = "usg_" + uuidV7()

	/** A person (contract "식별자" `usr_`). */
	fun user(): String = "usr_" + uuidV7()

	/**
	 * A person's manager (contract `mgr_`): the person's id with `mgr_` in place of `usr_`, so a person
	 * and their one manager record are read together (V13 named the owner's `mgr_owner`).
	 */
	fun managerOf(userId: String): String = "mgr_" + userId.removePrefix("usr_")

	/** Beyond the contract's prefixes, like `aud_`: a note in a manager record, a team, a product, a repository, an environment. */
	fun managerNote(): String = "mnt_" + uuidV7()

	fun team(): String = "tem_" + uuidV7()

	fun product(): String = "prd_" + uuidV7()

	fun repository(): String = "rep_" + uuidV7()

	fun environment(): String = "env_" + uuidV7()

	/** A master check (MasterChecks.kt) has no contract prefix; `mck_` keeps it readable. */
	fun masterCheck(): String = "mck_" + uuidV7()

	/** Audit rows have no contract prefix; `aud_` keeps them readable next to the others. */
	fun audit(): String = "aud_" + uuidV7()

	/** Built-in vault metadata, encrypted versions, security-staff scopes and reveal/revoke requests (DEC-0247). */
	fun vaultItem(): String = "vlt_" + uuidV7()

	fun vaultVersion(): String = "vlv_" + uuidV7()

	fun vaultSecurityScope(): String = "vss_" + uuidV7()

	fun vaultAccessRequest(): String = "var_" + uuidV7()

	/** LLM & lightweight search gateway records (V18, DEC-0247). */
	fun llmEndpoint(): String = "lep_" + uuidV7()

	fun llmUsageEvent(): String = "lus_" + uuidV7()

	fun searchProvider(): String = "spr_" + uuidV7()

	/** Always-on shared master bot, 1-channel chat & PG durable state machine (V19, DEC-0247). */
	fun chatChannel(): String = "chn_" + uuidV7()

	fun chatMessage(): String = "msg_" + uuidV7()

	fun botProfile(): String = "bot_" + uuidV7()

	fun botSession(): String = "bsn_" + uuidV7()

	fun durableExecution(): String = "dex_" + uuidV7()

	fun outboxEvent(): String = "obx_" + uuidV7()

	/** ExplanationCard, 2-tier understanding checks and unified debt ledger (V20, DEC-0248). */
	fun explanationCard(): String = "exp_" + uuidV7()

	fun understandingCheck(): String = "uch_" + uuidV7()

	fun debtLedger(): String = "dbt_" + uuidV7()

	/** RFC 9562 UUIDv7: 48-bit Unix milliseconds, version 7, variant 10, the rest random. */
	fun uuidV7(nowMillis: Long = System.currentTimeMillis()): UUID {
		val randomBits = ByteArray(10).also(random::nextBytes)
		var msb = (nowMillis and 0xFFFF_FFFF_FFFFL) shl 16
		msb = msb or (0x7L shl 12)
		msb = msb or (((randomBits[0].toLong() and 0x0F) shl 8) or (randomBits[1].toLong() and 0xFF))
		var lsb = 0x2L shl 62
		for (i in 2 until 10) {
			lsb = lsb or ((randomBits[i].toLong() and 0xFF) shl ((9 - i) * 8))
		}
		lsb = (lsb and 0x3FFF_FFFF_FFFF_FFFFL) or (0x2L shl 62)
		return UUID(msb, lsb)
	}
}
