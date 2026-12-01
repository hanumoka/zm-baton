package io.github.hanumoka.zmbaton.server

import io.github.hanumoka.zmbaton.server.auth.LoginService
import io.github.hanumoka.zmbaton.server.auth.LoginThrottle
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
import kotlin.test.assertTrue

/**
 * Verifies owner-only admin authority boundaries (DEC-0146, DEC-0168, DEC-0169, DEC-0170,
 * DEC-0172, DEC-0173, DEC-0248): non-owner operators may still manage ordinary members,
 * but cannot grant/revoke the operator role or suspend/unsuspend any operator.
 */
@Import(TestcontainersConfiguration::class)
@SpringBootTest(
	webEnvironment = SpringBootTest.WebEnvironment.RANDOM_PORT,
	properties = ["zm-baton.auth.mode=required", "zm-baton.auth.bcrypt-strength=4"],
)
class OrgAdminAuthorityTests @Autowired constructor(
	env: Environment,
	private val json: ObjectMapper,
	private val jdbc: JdbcClient,
	private val logins: LoginService,
	private val throttle: LoginThrottle,
) {
	private val base = "http://localhost:" + env.getRequiredProperty("local.server.port")
	private fun web() = AuthHttp(base, json)
	private fun owner() = web().signIn(logins)

	@BeforeEach
	fun clearThrottle() {
		throttle.succeeded(listOf("setup:127.0.0.1", "setup:0:0:0:0:0:0:0:1", "setup:::1"))
	}

	private fun signedInMember(displayName: String, roles: String): Pair<String, AuthHttp> {
		val id = "usr_" + UUID.randomUUID()
		jdbc.sql("insert into users (id, display_name) values (:id, :name)").param("id", id).param("name", displayName).update()
		jdbc.sql("insert into memberships (org_id, user_id, roles) values ('org_owner', :id, cast(:roles as text[]))")
			.param("id", id).param("roles", "{$roles}").update()
		jdbc.sql("insert into managers (id, org_id, user_id) values (:mgr, 'org_owner', :id)")
			.param("mgr", Ids.managerOf(id)).param("id", id).update()
		val code = logins.issueSetupToken(id, "first_password").first
		val client = web()
		val res = client.send(
			"POST", "/api/auth/setup",
			json.writeValueAsString(mapOf("setup_token" to code, "login" to id, "password" to AuthHttp.OWNER_PASSWORD)),
			signedIn = false,
		)
		assertEquals(200, res.status, res.body)
		client.takeCookie(res)
		client.csrf = client.obj(res.body)["csrf_token"] as String
		return id to client
	}

	private fun memberRoles(id: String): List<String> =
		jdbc.sql("select roles from memberships where org_id = 'org_owner' and user_id = :id").param("id", id)
			.query { rs, _ ->
				@Suppress("UNCHECKED_CAST")
				(rs.getArray(1).array as Array<String>).toList()
			}.single()

	private fun memberStatus(id: String): String =
		jdbc.sql("select status from users where id = :id").param("id", id).query(String::class.java).single()

	private fun memberName(id: String): String =
		jdbc.sql("select display_name from users where id = :id").param("id", id).query(String::class.java).single()

	private fun refusedAudits(actorId: String): Long =
		jdbc.sql("select count(*) from audit_log where action = 'permission.refused' and actor_id = :actor and details ->> 'act' = 'admin.manage'")
			.param("actor", actorId).query(Long::class.javaObjectType).single()

	@Test
	fun `only the owner may appoint or revoke operator roles while operators manage ordinary member roles`() {
		val own = owner()
		val (opId, operator) = signedInMember("운영자A", "operator")
		val (otherOpId, _) = signedInMember("운영자B", "operator,assignee")
		val (memberId, member) = signedInMember("일반구성원", "requester")

		assertEquals(true, own.obj(own.call("GET", "/api/org").second)["can_manage_admins"])
		val opOrg = operator.obj(operator.call("GET", "/api/org").second)
		assertEquals(true, opOrg["can_manage"])
		assertEquals(false, opOrg["can_manage_admins"])
		assertEquals(false, member.obj(member.call("GET", "/api/org").second)["can_manage_admins"])

		// Non-owner operator cannot create a new person with the operator role.
		val beforeRefusals = refusedAudits(opId)
		val createAdmin = operator.call("POST", "/api/org/people", json.writeValueAsString(mapOf("display_name" to "불법관리자", "roles" to listOf("operator"))))
		assertEquals(403, createAdmin.first, createAdmin.second)
		assertContains(createAdmin.second, "조직 소유자만 한다")
		assertEquals(beforeRefusals + 1, refusedAudits(opId), "refusal audit must survive the transaction")

		// Non-owner operator may still create an ordinary member.
		val createMember = operator.call("POST", "/api/org/people", json.writeValueAsString(mapOf("display_name" to "신규일반", "roles" to listOf("assignee"))))
		assertEquals(201, createMember.first, createMember.second)

		// Non-owner operator cannot grant operator role, even when mixed with display_name.
		val promote = operator.call(
			"PATCH", "/api/org/people/$memberId",
			json.writeValueAsString(mapOf("display_name" to "바뀌면안됨", "roles" to listOf("requester", "operator"))),
		)
		assertEquals(403, promote.first, promote.second)
		assertEquals("일반구성원", memberName(memberId), "mixed patch must not partially update display_name")
		assertEquals(listOf("requester"), memberRoles(memberId))

		// Non-owner operator cannot revoke another operator's or their own operator role.
		assertEquals(403, operator.call("PATCH", "/api/org/people/$otherOpId", json.writeValueAsString(mapOf("roles" to listOf("assignee")))).first)
		assertEquals(403, operator.call("PATCH", "/api/org/people/$opId", json.writeValueAsString(mapOf("roles" to listOf("requester")))).first)
		assertTrue("operator" in memberRoles(otherOpId))
		assertTrue("operator" in memberRoles(opId))

		// Non-owner operator may change non-operator roles of an ordinary member.
		val changeOrdinary = operator.call("PATCH", "/api/org/people/$memberId", json.writeValueAsString(mapOf("roles" to listOf("assignee", "reviewer"))))
		assertEquals(200, changeOrdinary.first, changeOrdinary.second)
		assertEquals(listOf("assignee", "reviewer"), memberRoles(memberId))

		// Owner may appoint and revoke operator role (DEC-0146).
		val ownerPromote = own.call("PATCH", "/api/org/people/$memberId", json.writeValueAsString(mapOf("roles" to listOf("assignee", "operator"))))
		assertEquals(200, ownerPromote.first, ownerPromote.second)
		assertTrue("operator" in memberRoles(memberId))

		val ownerDemote = own.call("PATCH", "/api/org/people/$memberId", json.writeValueAsString(mapOf("roles" to listOf("assignee"))))
		assertEquals(200, ownerDemote.first, ownerDemote.second)
		assertEquals(listOf("assignee"), memberRoles(memberId))
	}

	@Test
	fun `only the owner may suspend or unsuspend an operator while operators may suspend and unsuspend ordinary members`() {
		val own = owner()
		val (opId, operator) = signedInMember("운영자1", "operator")
		val (otherOpId, _) = signedInMember("운영자2", "operator")
		val (memberId, _) = signedInMember("일반원", "assignee")

		// Ordinary member suspension & unsuspension allowed for operator (DEC-0168, DEC-0172).
		assertEquals(200, operator.call("PATCH", "/api/org/people/$memberId", """{"status":"inactive"}""").first)
		assertEquals("inactive", memberStatus(memberId))
		assertEquals(200, operator.call("PATCH", "/api/org/people/$memberId", """{"status":"active"}""").first)
		assertEquals("active", memberStatus(memberId))

		// Operator cannot suspend another operator or themselves (DEC-0169).
		assertEquals(403, operator.call("PATCH", "/api/org/people/$otherOpId", """{"status":"inactive"}""").first)
		assertEquals("active", memberStatus(otherOpId))
		assertEquals(403, operator.call("PATCH", "/api/org/people/$opId", """{"status":"inactive"}""").first)
		assertEquals("active", memberStatus(opId))

		// Combined role-strip + suspend bypass attempt is refused atomically.
		val bypass = operator.call("PATCH", "/api/org/people/$otherOpId", """{"roles":["assignee"],"status":"inactive"}""")
		assertEquals(403, bypass.first, bypass.second)
		assertTrue("operator" in memberRoles(otherOpId))
		assertEquals("active", memberStatus(otherOpId))

		// Owner suspends the other operator; non-owner operator cannot unsuspend them (DEC-0169, DEC-0173).
		assertEquals(200, own.call("PATCH", "/api/org/people/$otherOpId", """{"status":"inactive"}""").first)
		assertEquals("inactive", memberStatus(otherOpId))
		assertEquals(403, operator.call("PATCH", "/api/org/people/$otherOpId", """{"status":"active"}""").first)
		assertEquals("inactive", memberStatus(otherOpId))

		// Owner unsuspends the operator (DEC-0173).
		assertEquals(200, own.call("PATCH", "/api/org/people/$otherOpId", """{"status":"active"}""").first)
		assertEquals("active", memberStatus(otherOpId))

		// Owner self-suspension remains blocked with 409 (DEC-0170).
		assertEquals(409, own.call("PATCH", "/api/org/people/usr_owner", """{"status":"inactive"}""").first)
		assertEquals(409, operator.call("PATCH", "/api/org/people/usr_owner", """{"status":"inactive"}""").first)
	}
}
