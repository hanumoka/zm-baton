package io.github.hanumoka.zmbaton.server

import io.github.hanumoka.zmbaton.server.auth.LoginService
import io.github.hanumoka.zmbaton.server.auth.LoginThrottle
import io.github.hanumoka.zmbaton.server.bot.BotTurnOrchestrator
import io.github.hanumoka.zmbaton.server.bot.DurableExecutionService
import io.github.hanumoka.zmbaton.server.permission.PermissionFacts
import org.junit.jupiter.api.BeforeEach
import org.junit.jupiter.api.Test
import org.springframework.beans.factory.annotation.Autowired
import org.springframework.boot.test.context.SpringBootTest
import org.springframework.context.annotation.Import
import org.springframework.core.env.Environment
import org.springframework.jdbc.core.simple.JdbcClient
import tools.jackson.core.type.TypeReference
import tools.jackson.databind.ObjectMapper
import java.util.UUID
import kotlin.test.assertContains
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertNotEquals
import kotlin.test.assertNotNull
import kotlin.test.assertTrue

/**
 * End-to-end tests for Slice 3 shared master bot, 1-channel chat MVP, and PG durable state machine
 * (V19, DEC-0247, DEC-0050, DEC-0185 §3).
 */
@Import(TestcontainersConfiguration::class)
@SpringBootTest(
	webEnvironment = SpringBootTest.WebEnvironment.RANDOM_PORT,
	properties = ["zm-baton.auth.mode=required", "zm-baton.auth.bcrypt-strength=4"],
)
class BotMasterTests @Autowired constructor(
	env: Environment,
	private val json: ObjectMapper,
	private val jdbc: JdbcClient,
	private val logins: LoginService,
	private val throttle: LoginThrottle,
	private val durable: DurableExecutionService,
	private val orchestrator: BotTurnOrchestrator,
	private val facts: PermissionFacts,
	private val export: ExportService,
) {
	private val base = "http://localhost:" + env.getRequiredProperty("local.server.port")

	@BeforeEach
	fun clearThrottle() {
		throttle.succeeded(listOf("setup:127.0.0.1", "setup:0:0:0:0:0:0:0:1", "setup:::1"))
	}

	private val listType = object : TypeReference<List<Map<String, Any?>>>() {}

	private fun arr(body: String): List<Map<String, Any?>> = json.readValue(body, listType)

	private fun ownerSession(): AuthHttp = AuthHttp(base, json).signIn(logins)

	private fun signedInMember(name: String, roles: String): Pair<String, AuthHttp> {
		val id = "usr_" + UUID.randomUUID()
		jdbc.sql("insert into users (id, display_name) values (:id, :name)").param("id", id).param("name", name).update()
		jdbc.sql("insert into memberships (org_id, user_id, roles) values ('org_owner', :id, cast(:roles as text[]))")
			.param("id", id).param("roles", "{$roles}").update()
		jdbc.sql("insert into managers (id, org_id, user_id) values (:mgr, 'org_owner', :id)")
			.param("mgr", Ids.managerOf(id)).param("id", id).update()
		val code = logins.issueSetupToken(id, "first_password").first
		val client = AuthHttp(base, json)
		val res = client.send(
			"POST", "/api/auth/setup",
			"""{"setup_token":"$code","login":"bot_${UUID.randomUUID().toString().replace("-", "").take(10)}","password":"synthetic-bot-pass-1"}""",
			signedIn = false,
		)
		assertEquals(200, res.status, res.body)
		client.takeCookie(res)
		client.csrf = client.obj(res.body)["csrf_token"] as String
		return id to client
	}

	@Test
	fun `enforces DEC-0050 private memo exclusion, tool pointerization, idempotency, draft work and inbox approval round-trip`() {
		val owner = ownerSession()

		// Seed: one private manager_notes entry, one personal work item, and one org-shared work item.
		val privateMemoMarker = "PRIVATE-MEMO-NEVER-BOT-${UUID.randomUUID().toString().take(8)}"
		val personalWorkTitle = "PERSONAL-WORK-NEVER-BOT-${UUID.randomUUID().toString().take(8)}"
		val sharedWorkTitle = "SHARED-ORG-WORK-${UUID.randomUUID().toString().take(8)}"

		jdbc.sql("insert into manager_notes (id, manager_id, body) values (:id, 'mgr_owner', :body)")
			.param("id", Ids.managerNote()).param("body", privateMemoMarker).update()
		assertEquals(
			201,
			owner.call("POST", "/api/work-items", """{"title":"$personalWorkTitle","responsible_user_id":"usr_owner","visibility":"personal"}""").first,
		)
		assertEquals(
			201,
			owner.call("POST", "/api/work-items", """{"title":"$sharedWorkTitle","responsible_user_id":"usr_owner","visibility":"org"}""").first,
		)

		// Open 1-channel solo_bot channel.
		val (chStatus, chBody) = owner.call("POST", "/api/chat/channels/solo")
		assertEquals(200, chStatus, chBody)
		val channelId = owner.obj(chBody)["id"] as String
		val initialSessionId = (owner.obj(chBody)["active_session"] as Map<*, *>)["id"] as String

		// Verify Stateless-per-Turn context excludes private notes & personal work items (DEC-0050).
		val ctx = orchestrator.assembleStatelessContext(facts.person("usr_owner"), "org_owner", channelId)
		assertTrue(ctx.sharedWorkTitles.contains(sharedWorkTitle), "org-shared work item must be visible to bot")
		assertFalse(ctx.sharedWorkTitles.contains(personalWorkTitle), "personal work item must never be observed by bot (DEC-0050)")

		// Send turn with long tool output & explicit idempotency key.
		val idempKey = "idem-turn-${UUID.randomUUID()}"
		val bigToolOut = "DIFF_LINE_".repeat(45)
		val (t1Status, t1Body) = owner.call(
			"POST", "/api/chat/channels/$channelId/turns",
			"""{"body":"현재 공유 작업 상황을 요약해줘","idempotency_key":"$idempKey","mode":"chat","tool_output":"$bigToolOut"}""",
		)
		assertEquals(200, t1Status, t1Body)
		val t1 = owner.obj(t1Body)
		assertEquals(false, t1["deduplicated"])
		val botMsg1 = t1["bot_message"] as Map<*, *>
		val botReply1 = botMsg1["body"] as String
		assertFalse(botReply1.contains(privateMemoMarker), "private manager note must never leak into bot reply")
		assertFalse(botReply1.contains(personalWorkTitle), "personal work item must never leak into bot reply")
		val pointers = botMsg1["tool_pointers"] as List<*>
		assertEquals(1, pointers.size, "oversized tool output must be compacted into a pointer")
		assertContains((pointers[0] as Map<*, *>)["ref"] as String, "ptr_")

		// Replay exact same idempotency_key -> deduplicated, no duplicate messages.
		val beforeCount = arr(owner.call("GET", "/api/chat/channels/$channelId/messages").second).size
		val (t2Status, t2Body) = owner.call(
			"POST", "/api/chat/channels/$channelId/turns",
			"""{"body":"현재 공유 작업 상황을 요약해줘","idempotency_key":"$idempKey","mode":"chat"}""",
		)
		assertEquals(200, t2Status, t2Body)
		val t2 = owner.obj(t2Body)
		assertEquals(true, t2["deduplicated"])
		assertEquals((t1["execution"] as Map<*, *>)["id"], (t2["execution"] as Map<*, *>)["id"])
		val afterCount = arr(owner.call("GET", "/api/chat/channels/$channelId/messages").second).size
		assertEquals(beforeCount, afterCount, "replayed idempotency_key must not append duplicate messages")

		// Mode `draft_work` creates a real draft work item linked on the bot message.
		val (dwStatus, dwBody) = owner.call(
			"POST", "/api/chat/channels/$channelId/turns",
			"""{"body":"새 배포 점검 작업을 초안으로 만들어줘","mode":"draft_work","draft_title":"V19 배포 점검 초안"}""",
		)
		assertEquals(200, dwStatus, dwBody)
		val linkedWorkId = (owner.obj(dwBody)["bot_message"] as Map<*, *>)["linked_work_item_id"] as String
		assertTrue(linkedWorkId.startsWith("wrk_"))

		// Mode `propose_approval` creates waiting_approval execution + inbox item; human approval closes inbox & records `approvals`.
		val (apStatus, apBody) = owner.call(
			"POST", "/api/chat/channels/$channelId/turns",
			"""{"body":"위키 문서 갱신 제안을 승인 요청으로 올려줘","mode":"propose_approval","draft_title":"위키 갱신 제안"}""",
		)
		assertEquals(200, apStatus, apBody)
		val execId = (owner.obj(apBody)["execution"] as Map<*, *>)["id"] as String
		assertEquals("waiting_approval", (owner.obj(apBody)["execution"] as Map<*, *>)["state"])

		val inboxOpen = arr(owner.call("GET", "/api/inbox").second)
		assertTrue(
			inboxOpen.any { it["source_id"] == execId && it["kind"] == "bot_proposal" },
			"bot approval proposal must appear in #inbox",
		)

		val (decStatus, decBody) = owner.call(
			"POST", "/api/bot/executions/$execId/decide",
			"""{"decision":"approved","note":"내용 확인 후 승인"}""",
		)
		assertEquals(200, decStatus, decBody)
		val decObj = owner.obj(decBody)
		assertTrue((decObj["approval_id"] as String).startsWith("apv_"))
		assertEquals("succeeded", (decObj["execution"] as Map<*, *>)["state"])

		val inboxAfter = arr(owner.call("GET", "/api/inbox").second)
		assertFalse(inboxAfter.any { it["source_id"] == execId }, "approved bot proposal must close #inbox item")

		// Session rollover creates a new active session linked to parent_session_id without restart.
		val (roStatus, roBody) = owner.call("POST", "/api/chat/channels/$channelId/rollover", """{"summary":"수동 이월 확인"}""")
		assertEquals(200, roStatus, roBody)
		val rolled = owner.obj(roBody)
		assertEquals(initialSessionId, rolled["parent_session_id"])
		assertNotEquals(initialSessionId, rolled["id"])
		assertEquals("active", rolled["state"])
	}

	@Test
	fun `recovers expired durable leases, terminates after max_attempts with inbox failure notice, and enforces isolation`() {
		val owner = ownerSession()
		val (opId, operator) = signedInMember("Bot Op", "operator")

		// Non-owner operator cannot create org bot profile (403) and cannot bind client_local endpoint (400).
		assertEquals(
			403,
			operator.call("POST", "/api/bot/profiles", """{"scope":"org","name":"Bad Org Bot","role_kind":"master"}""").first,
		)
		val localEpId = operator.obj(
			operator.call(
				"POST", "/api/gateway/endpoints",
				"""{"scope":"personal","name":"PC Local Ollama","provider_kind":"ollama","execution_path":"client_local","base_url":"http://127.0.0.1:11434"}""",
			).second,
		)["id"] as String
		assertEquals(
			400,
			operator.call("POST", "/api/bot/profiles", """{"scope":"personal","name":"My Bot","llm_endpoint_id":"$localEpId"}""").first,
		)

		// Owner's solo_bot channel is invisible (404) to operator and excluded from operator's export.
		val ownerChId = owner.obj(owner.call("POST", "/api/chat/channels/solo").second)["id"] as String
		val ownerPropId = (owner.obj(
			owner.call("POST", "/api/chat/channels/$ownerChId/turns", """{"body":"소유자 전용 제안","mode":"propose_approval"}""").second,
		)["execution"] as Map<*, *>)["id"] as String
		val ownerPersonalBotId = owner.obj(
			owner.call("POST", "/api/bot/profiles", """{"scope":"personal","name":"Owner Private Bot"}""").second,
		)["id"] as String
		assertEquals(404, operator.call("GET", "/api/chat/channels/$ownerChId/messages").first)
		assertEquals(404, operator.call("POST", "/api/chat/channels/$ownerChId/turns", """{"body":"snooping"}""").first)
		assertEquals(404, operator.call("POST", "/api/bot/executions/$ownerPropId/decide", """{"decision":"approved"}""").first)
		assertFalse(
			arr(operator.call("GET", "/api/bot/executions").second).any { it["id"] == ownerPropId },
			"other user's durable executions must not appear in GET /api/bot/executions",
		)

		// Operator without Role.APPROVER cannot decide their own channel's proposal (403) and cannot probe owner's idempotency_key (409).
		val opChId = operator.obj(operator.call("POST", "/api/chat/channels/solo").second)["id"] as String
		val sharedKey = "cross-user-key-${UUID.randomUUID()}"
		assertEquals(200, owner.call("POST", "/api/chat/channels/$ownerChId/turns", """{"body":"owner turn","idempotency_key":"$sharedKey"}""").first)
		assertEquals(409, operator.call("POST", "/api/chat/channels/$opChId/turns", """{"body":"probe","idempotency_key":"$sharedKey"}""").first)
		val opPropId = (operator.obj(
			operator.call("POST", "/api/chat/channels/$opChId/turns", """{"body":"운영자 제안","mode":"propose_approval"}""").second,
		)["execution"] as Map<*, *>)["id"] as String
		assertEquals(403, operator.call("POST", "/api/bot/executions/$opPropId/decide", """{"decision":"approved"}""").first)

		// A failing synchronous turn (member without REQUESTER/ASSIGNEE/OPERATOR calling draft_work -> 403) must end as terminal `failed` + `#inbox` `bot_failure` (never stuck `queued`).
		val (viewerId, viewer) = signedInMember("Bot Viewer", "reviewer")
		val viewerChId = viewer.obj(viewer.call("POST", "/api/chat/channels/solo").second)["id"] as String
		val failKey = "sync-fail-${UUID.randomUUID()}"
		assertEquals(403, viewer.call("POST", "/api/chat/channels/$viewerChId/turns", """{"body":"초안 권한 없음","mode":"draft_work","idempotency_key":"$failKey"}""").first)
		val failedExec = arr(viewer.call("GET", "/api/bot/executions").second).first { it["idempotency_key"] == failKey }
		assertEquals("failed", failedExec["state"], "failed synchronous turn must terminate as failed, never stay queued")
		val viewerInbox = arr(viewer.call("GET", "/api/inbox").second)
		assertTrue(
			viewerInbox.any { it["source_id"] == failedExec["id"] && it["kind"] == "bot_failure" },
			"failed synchronous turn must raise a bot_failure item in #inbox for $viewerId",
		)

		val opExport = export.export(opId)
		@Suppress("UNCHECKED_CAST")
		val collections = opExport["collections"] as Map<String, Map<String, Any?>>
		@Suppress("UNCHECKED_CAST")
		fun exportedRows(name: String) = collections.getValue(name)["records"] as List<Map<String, Any?>>
		assertFalse(exportedRows("chat_channels").any { it["id"] == ownerChId }, "other user's solo_bot channel must not appear in export")
		assertFalse(exportedRows("chat_messages").any { it["channel_id"] == ownerChId }, "other user's chat messages must not appear in export")
		assertFalse(exportedRows("durable_executions").any { it["id"] == ownerPropId }, "other user's durable executions must not appear in export")
		assertFalse(exportedRows("bot_sessions").any { it["channel_id"] == ownerChId }, "other user's bot sessions must not appear in export")
		assertFalse(exportedRows("outbox_events").any { it["execution_id"] == ownerPropId }, "other user's outbox events must not appear in export")
		assertFalse(exportedRows("bot_profiles").any { it["id"] == ownerPersonalBotId }, "other user's personal bot profile must not appear in export")

		// Durable execution lease-expiry recovery & terminal failure after max_attempts=2 (without touching local ADE `runs`).
		val runsBefore = jdbc.sql("select count(*) from runs").query(Long::class.java).single()
		val key = "lease-test-${UUID.randomUUID()}"
		val enq = durable.enqueue("org_owner", "usr_owner", "outbox_dispatch", key, ownerChId, null, mapOf("step" to "test"), maxAttempts = 2)
		assertFalse(enq.deduplicated)
		val dexId = enq.execution.id

		// Attempt 1 claimed, lease expires -> recovered back to `queued`.
		val c1 = durable.claimById(dexId, "worker-a", leaseSeconds = 30)
		assertEquals(1, c1.attemptCount)
		assertEquals("running", c1.state)
		jdbc.sql("update durable_executions set lease_until = now() - interval '5 minutes' where id = :id").param("id", dexId).update()
		assertTrue(durable.recoverExpiredLeases() >= 1)
		assertEquals("queued", durable.loadById(dexId)!!.state)

		// Attempt 2 claimed, lease expires -> exhausted max_attempts (2/2) -> terminal `failed` + #inbox `bot_failure`.
		val c2 = durable.claimById(dexId, "worker-b", leaseSeconds = 30)
		assertEquals(2, c2.attemptCount)
		jdbc.sql("update durable_executions set lease_until = now() - interval '5 minutes' where id = :id").param("id", dexId).update()
		assertTrue(durable.recoverExpiredLeases() >= 1)
		val terminal = durable.loadById(dexId)!!
		assertEquals("failed", terminal.state)
		assertNotNull(terminal.completedAt)

		val ownerInbox = arr(owner.call("GET", "/api/inbox").second)
		assertTrue(
			ownerInbox.any { it["source_id"] == dexId && it["kind"] == "bot_failure" },
			"exhausted durable execution must raise a bot_failure item in #inbox",
		)
		val runsAfter = jdbc.sql("select count(*) from runs").query(Long::class.java).single()
		assertEquals(runsBefore, runsAfter, "durable execution engine must never touch local ADE runs (DEC-0185 §3)")
	}
}
