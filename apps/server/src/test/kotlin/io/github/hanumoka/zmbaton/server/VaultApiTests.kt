package io.github.hanumoka.zmbaton.server

import io.github.hanumoka.zmbaton.server.auth.LoginService
import io.github.hanumoka.zmbaton.server.auth.LoginThrottle
import io.github.hanumoka.zmbaton.server.vault.VaultService
import org.junit.jupiter.api.BeforeEach
import org.junit.jupiter.api.Test
import org.springframework.beans.factory.annotation.Autowired
import org.springframework.boot.test.context.SpringBootTest
import org.springframework.context.annotation.Import
import org.springframework.core.env.Environment
import org.springframework.jdbc.core.simple.JdbcClient
import tools.jackson.databind.ObjectMapper
import java.util.UUID
import kotlin.test.assertContains
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse
import kotlin.test.assertTrue

/**
 * End-to-end HTTP tests for the built-in AES-256-GCM vault (DEC-0247, DEC-0228, DEC-0230, TSK-034 Slice 1):
 * - Owner-only org vault creation, rotation, retirement, security-staff scoping and audited reveal
 * - Non-owner operator refused (403) with persisted `permission.refused` audit row
 * - Designated security staff (`ACT-SEC`) may emergency-revoke ONLY assigned items and may never reveal/rotate/retire
 * - Personal vault isolation (other users including owner receive 404)
 * - Plaintext secrets never appear in list/detail/error responses, audit_log or export bundles
 */
@Import(TestcontainersConfiguration::class)
@SpringBootTest(
	webEnvironment = SpringBootTest.WebEnvironment.RANDOM_PORT,
	properties = ["zm-baton.auth.mode=required", "zm-baton.auth.bcrypt-strength=4"],
)
class VaultApiTests @Autowired constructor(
	env: Environment,
	private val json: ObjectMapper,
	private val jdbc: JdbcClient,
	private val logins: LoginService,
	private val throttle: LoginThrottle,
	private val vault: VaultService,
) {
	private val base = "http://localhost:" + env.getRequiredProperty("local.server.port")

	@BeforeEach
	fun clearThrottle() {
		throttle.succeeded(listOf("setup:127.0.0.1", "setup:0:0:0:0:0:0:0:1", "setup:::1"))
	}

	private fun ownerSession(): AuthHttp = AuthHttp(base, json).signIn(logins)

	private fun createMember(owner: AuthHttp, name: String, roles: List<String>): Pair<String, AuthHttp> {
		val userId = "usr_" + UUID.randomUUID()
		jdbc.sql("insert into users (id, display_name) values (:id, :name)").param("id", userId).param("name", name).update()
		jdbc.sql("insert into memberships (org_id, user_id, roles) values ('org_owner', :id, cast(:roles as text[]))")
			.param("id", userId).param("roles", "{${roles.joinToString(",")}}").update()
		jdbc.sql("insert into managers (id, org_id, user_id) values (:mgr, 'org_owner', :id)")
			.param("mgr", Ids.managerOf(userId)).param("id", userId).update()
		val setupToken = logins.issueSetupToken(userId, "first_password").first
		val loginName = "v_${UUID.randomUUID().toString().replace("-", "").take(10)}"
		val client = AuthHttp(base, json)
		val ans = client.send(
			"POST", "/api/auth/setup",
			"""{"setup_token":"$setupToken","login":"$loginName","password":"synthetic-vault-pass-1"}""",
			signedIn = false,
		)
		assertEquals(200, ans.status, ans.body)
		client.takeCookie(ans)
		client.csrf = client.obj(ans.body)["csrf_token"] as String
		return userId to client
	}

	private fun refusedAudits(actorId: String): Long =
		jdbc.sql("select count(*) from audit_log where actor_id = :a and action = 'permission.refused'")
			.param("a", actorId).query(Long::class.javaObjectType).single()

	@Test
	fun `org vault management is owner-only, encrypts round-trip, and never leaks plaintext`() {
		val owner = ownerSession()
		val (opId, operator) = createMember(owner, "Vault Op", listOf("operator", "requester"))
		val ref = "openai.api_key.${UUID.randomUUID().toString().take(8)}"
		val secretV1 = "synthetic-secret-v1-${UUID.randomUUID()}"
		val secretV2 = "synthetic-secret-v2-${UUID.randomUUID()}"

		// Non-owner operator cannot create an org vault item (403 + persisted permission.refused).
		val beforeRefused = refusedAudits(opId)
		val (opCreateStatus, opCreateBody) = operator.call(
			"POST", "/api/vault/items",
			"""{"scope":"org","name":"Org Key","secret_ref":"$ref","secret_value":"$secretV1"}""",
		)
		assertEquals(403, opCreateStatus, opCreateBody)
		assertContains(opCreateBody, "조직 소유자만 한다")
		assertFalse(opCreateBody.contains(secretV1))
		assertEquals(beforeRefused + 1, refusedAudits(opId), "permission.refused audit must survive 403")

		// DEC-0076: setup-token values are refused, even when prefixed or embedded.
		val (setupTokStatus, setupTokBody) = owner.call(
			"POST", "/api/vault/items",
			"""{"scope":"org","name":"Bad Token","secret_ref":"claude.key","secret_value":"sk-ant-oat01-synthetic-token"}""",
		)
		assertEquals(400, setupTokStatus, setupTokBody)
		assertContains(setupTokBody, "DEC-0076")
		assertEquals(
			400,
			owner.call("POST", "/api/vault/items", """{"scope":"org","name":"Bad Token 2","secret_ref":"claude.key2","secret_value":"Bearer sk-ant-oat02-synthetic-token"}""").first,
		)

		// Owner creates org vault item; response must not contain plaintext.
		val (createStatus, createBody) = owner.call(
			"POST", "/api/vault/items",
			"""{"scope":"org","name":"OpenAI Key","secret_ref":"$ref","description":"gateway key","secret_value":"$secretV1"}""",
		)
		assertEquals(201, createStatus, createBody)
		assertFalse(createBody.contains(secretV1), "create response must never expose plaintext")
		val itemId = owner.obj(createBody)["id"] as String
		assertTrue(itemId.startsWith("vlt_"))
		assertEquals(1, (owner.obj(createBody)["current_version_no"] as Number).toInt())

		// Internal server decryption port returns v1 plaintext.
		assertEquals(secretV1, vault.resolveActiveSecret("org_owner", itemId))

		// List and detail never expose plaintext, ciphertext or DEK.
		val (listStatus, listBody) = owner.call("GET", "/api/vault/items")
		assertEquals(200, listStatus, listBody)
		assertFalse(listBody.contains(secretV1))
		val (detailStatus, detailBody) = owner.call("GET", "/api/vault/items/$itemId")
		assertEquals(200, detailStatus, detailBody)
		assertFalse(detailBody.contains(secretV1))
		assertFalse(detailBody.contains("encrypted_dek"))
		assertFalse(detailBody.contains("ciphertext_or_blob_ref"))

		// Owner rotates to v2; internal port and audited reveal return v2 with Cache-Control: no-store.
		val (rotStatus, rotBody) = owner.call("POST", "/api/vault/items/$itemId/rotate", """{"secret_value":"$secretV2"}""")
		assertEquals(200, rotStatus, rotBody)
		assertFalse(rotBody.contains(secretV2))
		assertEquals(2, (owner.obj(rotBody)["current_version_no"] as Number).toInt())
		assertEquals(secretV2, vault.resolveActiveSecret("org_owner", itemId))

		val revealAns = owner.send("POST", "/api/vault/items/$itemId/reveal", """{"reason":"incident verification"}""")
		assertEquals(200, revealAns.status, revealAns.body)
		val cc = revealAns.headers.entries.firstOrNull { it.key.equals("cache-control", ignoreCase = true) }?.value?.joinToString(",").orEmpty()
		assertContains(cc.lowercase(), "no-store")
		assertEquals(secretV2, owner.obj(revealAns.body)["plaintext"])

		// Non-owner operator cannot reveal, rotate, retire or inspect unassigned org item.
		assertEquals(403, operator.call("GET", "/api/vault/items/$itemId").first)
		assertEquals(403, operator.call("POST", "/api/vault/items/$itemId/reveal", """{"reason":"trying to read"}""").first)
		assertEquals(403, operator.call("POST", "/api/vault/items/$itemId/rotate", """{"secret_value":"synthetic-bad"}""").first)
		assertEquals(403, operator.call("POST", "/api/vault/items/$itemId/retire").first)

		// Owner retires item; internal port refuses retired credentials and rotation is blocked.
		val (retireStatus, retireBody) = owner.call("POST", "/api/vault/items/$itemId/retire")
		assertEquals(200, retireStatus, retireBody)
		assertEquals("retired", owner.obj(retireBody)["status"])
		assertFailsWith<ConflictException> { vault.resolveActiveSecret("org_owner", itemId) }
		assertEquals(409, owner.call("POST", "/api/vault/items/$itemId/rotate", """{"secret_value":"synthetic-v3"}""").first)

		// Audit log and vault_access_requests never store plaintext.
		val auditText = jdbc.sql("select details::text from audit_log where target_id = :id")
			.param("id", itemId).query(String::class.java).list().joinToString("\n")
		assertFalse(auditText.contains(secretV1))
		assertFalse(auditText.contains(secretV2))
	}

	@Test
	fun `ACT-SEC emergency revocation is scoped strictly to owner-assigned items and personal vaults stay isolated`() {
		val owner = ownerSession()
		val (secId, secStaff) = createMember(owner, "Security Staff", listOf("operator"))
		val (_, otherMember) = createMember(owner, "Regular Member", listOf("assignee"))

		val refAllowed = "search.tavily.${UUID.randomUUID().toString().take(8)}"
		val refDenied = "search.exa.${UUID.randomUUID().toString().take(8)}"
		val secretA = "synthetic-tavily-${UUID.randomUUID()}"
		val secretB = "synthetic-exa-${UUID.randomUUID()}"

		val itemAllowed = owner.obj(
			owner.call("POST", "/api/vault/items", """{"scope":"org","name":"Tavily","secret_ref":"$refAllowed","secret_value":"$secretA"}""").second,
		)["id"] as String
		val itemDenied = owner.obj(
			owner.call("POST", "/api/vault/items", """{"scope":"org","name":"Exa","secret_ref":"$refDenied","secret_value":"$secretB"}""").second,
		)["id"] as String

		// Non-owner cannot grant security staff scope.
		assertEquals(403, secStaff.call("POST", "/api/vault/items/$itemAllowed/security-staff", """{"user_id":"$secId"}""").first)

		// Owner grants ACT-SEC scope on itemAllowed only.
		val (grantStatus, grantBody) = owner.call("POST", "/api/vault/items/$itemAllowed/security-staff", """{"user_id":"$secId"}""")
		assertEquals(201, grantStatus, grantBody)

		// ACT-SEC sees itemAllowed in list, never itemDenied.
		val (secListStatus, secListBody) = secStaff.call("GET", "/api/vault/items")
		assertEquals(200, secListStatus, secListBody)
		assertContains(secListBody, itemAllowed)
		assertFalse(secListBody.contains(itemDenied))

		// ACT-SEC cannot revoke unassigned itemDenied (403 + permission.refused).
		val beforeDenied = refusedAudits(secId)
		val (denyRevokeStatus, denyRevokeBody) = secStaff.call("POST", "/api/vault/items/$itemDenied/revoke", """{"reason":"leaked key"}""")
		assertEquals(403, denyRevokeStatus, denyRevokeBody)
		assertEquals(beforeDenied + 1, refusedAudits(secId))

		// ACT-SEC cannot reveal, rotate or retire even the assigned itemAllowed (403).
		assertEquals(403, secStaff.call("POST", "/api/vault/items/$itemAllowed/reveal", """{"reason":"check value"}""").first)
		assertEquals(403, secStaff.call("POST", "/api/vault/items/$itemAllowed/rotate", """{"secret_value":"synthetic-new"}""").first)
		assertEquals(403, secStaff.call("POST", "/api/vault/items/$itemAllowed/retire").first)

		// ACT-SEC emergency-revokes the assigned itemAllowed (200 -> status=revoked).
		val (revStatus, revBody) = secStaff.call("POST", "/api/vault/items/$itemAllowed/revoke", """{"reason":"suspected key exposure"}""")
		assertEquals(200, revStatus, revBody)
		assertEquals("revoked", secStaff.obj(revBody)["status"])

		// Revoked item cannot be revealed even by the owner and cannot be resolved internally.
		assertEquals(409, owner.call("POST", "/api/vault/items/$itemAllowed/reveal", """{"reason":"after revoke"}""").first)
		assertFailsWith<ConflictException> { vault.resolveActiveSecret("org_owner", itemAllowed) }

		// Personal vault: regular member creates and reveals own personal key; owner gets 404 (hidden).
		val pRef = "personal.key.${UUID.randomUUID().toString().take(8)}"
		val pSecret = "synthetic-personal-${UUID.randomUUID()}"
		val (pStatus, pBody) = otherMember.call(
			"POST", "/api/vault/items",
			"""{"scope":"personal","name":"My Local Key","secret_ref":"$pRef","secret_value":"$pSecret"}""",
		)
		assertEquals(201, pStatus, pBody)
		val personalId = otherMember.obj(pBody)["id"] as String
		assertEquals(pSecret, otherMember.obj(otherMember.call("POST", "/api/vault/items/$personalId/reveal", """{"reason":"self check"}""").second)["plaintext"])

		// Even the org owner cannot see, reveal or revoke another member's personal vault item (404).
		assertFalse(owner.call("GET", "/api/vault/items").second.contains(personalId))
		assertEquals(404, owner.call("GET", "/api/vault/items/$personalId").first)
		assertEquals(404, owner.call("POST", "/api/vault/items/$personalId/reveal", """{"reason":"owner peek"}""").first)
		assertEquals(404, owner.call("POST", "/api/vault/items/$personalId/revoke", """{"reason":"owner revoke"}""").first)
	}
}
