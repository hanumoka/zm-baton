package io.github.hanumoka.zmbaton.server

import io.github.hanumoka.zmbaton.server.explanation.ConfirmUnderstandingIn
import io.github.hanumoka.zmbaton.server.explanation.CreateDebtIn
import io.github.hanumoka.zmbaton.server.explanation.CreateExplanationIn
import io.github.hanumoka.zmbaton.server.explanation.DebtLedgerService
import io.github.hanumoka.zmbaton.server.explanation.ExplanationService
import io.github.hanumoka.zmbaton.server.explanation.LogicalCohort
import io.github.hanumoka.zmbaton.server.permission.PermissionFacts
import org.junit.jupiter.api.Test
import org.springframework.beans.factory.annotation.Autowired
import org.springframework.boot.test.context.SpringBootTest
import org.springframework.context.annotation.Import
import org.springframework.core.env.Environment
import org.springframework.jdbc.core.simple.JdbcClient
import tools.jackson.databind.ObjectMapper
import java.net.URI
import java.net.http.HttpClient
import java.net.http.HttpRequest
import java.net.http.HttpResponse
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertTrue

/**
 * V20 Slice 5 integration tests (DEC-0246, DEC-0248, DEC-0092 §4, DEC-0052):
 * - ExplanationCard generation and 2-tier understanding checks (standard 1-click vs critical_hotspot >= 5 chars)
 * - Strictly owner-only `understanding_checks` (no admin/other-user read, excluded from Export)
 * - Transactionally synchronized `review_items` <-> `debt_ledger`
 * - `document_versions` section_hashes/linked_code_refs, `If-Match` optimistic lock, and `git` read-only guard
 * - Per-user `home_view_pref` (Option D: inbox_debt default, chat_bot, project_wiki)
 */
@Import(TestcontainersConfiguration::class)
@SpringBootTest(webEnvironment = SpringBootTest.WebEnvironment.RANDOM_PORT)
class ExplanationDebtTests @Autowired constructor(
	env: Environment,
	private val json: ObjectMapper,
	private val jdbc: JdbcClient,
	private val explanations: ExplanationService,
	private val debtLedger: DebtLedgerService,
	private val facts: PermissionFacts,
	private val reviews: ReviewService,
) {
	private val base = "http://localhost:" + env.getRequiredProperty("local.server.port")
	private val http = HttpClient.newHttpClient()

	private fun call(method: String, path: String, body: Any? = null, headers: Map<String, String> = emptyMap()): HttpResponse<String> {
		val builder = HttpRequest.newBuilder(URI.create(base + path)).header("Content-Type", "application/json")
		headers.forEach { (k, v) -> builder.header(k, v) }
		val payload = body?.let { if (it is String) it else json.writeValueAsString(it) }
		val req = builder.method(method, payload?.let { HttpRequest.BodyPublishers.ofString(it) } ?: HttpRequest.BodyPublishers.noBody()).build()
		return http.send(req, HttpResponse.BodyHandlers.ofString())
	}

	private fun obj(body: String): Map<*, *> = json.readValue(body, Map::class.java)

	private fun createMember(name: String, roles: List<String> = listOf("assignee", "reviewer")): String {
		val res = call("POST", "/api/org/people", mapOf("display_name" to name, "roles" to roles))
		assertEquals(201, res.statusCode(), res.body())
		@Suppress("UNCHECKED_CAST")
		val people = obj(res.body())["people"] as List<Map<String, Any?>>
		return people.last { it["display_name"] == name }["id"] as String
	}

	@Test
	fun `critical hotspot requires 5-char confirmation note while standard allows 1-click and resolves cognitive debt`() {
		val workRes = call("POST", "/api/work-items", mapOf("title" to "Slice 5 auth boundary change", "responsible_user_id" to "usr_owner"))
		assertEquals(201, workRes.statusCode(), workRes.body())
		val workId = obj(workRes.body())["id"] as String

		// Standard tier card: 1-click confirmation without note succeeds and resolves linked cognitive debt.
		val stdRes = call(
			"POST", "/api/v1/explanations",
			mapOf(
				"work_item_id" to workId,
				"risk_tier" to "standard",
				"intent_summary" to "1. 일반 변경 요약",
				"logical_cohorts" to listOf(mapOf("order" to 1, "title" to "UI 정리", "rationale" to "표시 정리", "files" to listOf("apps/web/src/a.tsx"))),
			),
		)
		assertEquals(201, stdRes.statusCode(), stdRes.body())
		val stdCard = obj(stdRes.body())
		val stdId = stdCard["id"] as String
		assertEquals("standard", stdCard["risk_tier"])

		val openBefore = debtLedger.list(facts.person("usr_owner"), "open", "cognitive", null, 50)
		assertTrue(openBefore.any { it.sourceKind == "exp" && it.sourceId == stdId })

		val confirmStd = call("POST", "/api/v1/explanations/$stdId/confirm", mapOf("confirmed_revision" to 1))
		assertEquals(200, confirmStd.statusCode(), confirmStd.body())
		assertTrue((obj(confirmStd.body())["resolved_debt_count"] as Number).toInt() >= 1)

		val openAfter = debtLedger.list(facts.person("usr_owner"), "open", "cognitive", null, 50)
		assertFalse(openAfter.any { it.sourceKind == "exp" && it.sourceId == stdId })

		// Critical hotspot card: < 5 trimmed chars note is refused with HTTP 400; >= 5 chars succeeds.
		val critRes = call(
			"POST", "/api/v1/explanations",
			mapOf("work_item_id" to workId, "risk_tier" to "critical_hotspot", "intent_summary" to "핵심 보안 경로 변경"),
		)
		assertEquals(201, critRes.statusCode(), critRes.body())
		val critId = obj(critRes.body())["id"] as String
		assertEquals(409, call("POST", "/api/v1/explanations/$stdId/confirm").statusCode())

		val tooShort = call("POST", "/api/v1/explanations/$critId/confirm", mapOf("confirm_note" to "  ok  "))
		assertEquals(400, tooShort.statusCode(), tooShort.body())

		val validCrit = call("POST", "/api/v1/explanations/$critId/confirm", mapOf("confirm_note" to "권한 경계와 롤백 경로를 확인했다"))
		assertEquals(200, validCrit.statusCode(), validCrit.body())
		val myChecksRes = call("GET", "/api/v1/me/understanding-checks")
		assertEquals(200, myChecksRes.statusCode(), myChecksRes.body())
		assertTrue(myChecksRes.body().contains(critId))
	}

	@Test
	fun `personal understanding checks are strictly owner-only and excluded from organization export (DEC-0092 section 4)`() {
		val memberId = createMember("slice5-dev", listOf("assignee", "reviewer"))
		val ownerActor = facts.person("usr_owner")
		val memberActor = facts.person(memberId)

		val workRes = call("POST", "/api/work-items", mapOf("title" to "Shared work for privacy check", "responsible_user_id" to "usr_owner"))
		assertEquals(201, workRes.statusCode(), workRes.body())
		val workId = obj(workRes.body())["id"] as String
		val card = explanations.createOrRefresh(
			CreateExplanationIn(
				workItemId = workId,
				riskTier = "critical_hotspot",
				intentSummary = "핵심 변경 요약",
				logicalCohorts = listOf(LogicalCohort(1, "핵심", "이유", listOf("src/Auth.kt"))),
			),
			ownerActor,
		)

		// Member confirms understanding with a private note.
		explanations.confirmUnderstanding(card.id, ConfirmUnderstandingIn(confirmNote = "개발자 본인의 비공개 이해 메모"), memberActor)

		// Owner (organization admin) MUST NOT see member's personal check in card view or myUnderstandingChecks.
		val ownerCardView = explanations.get(card.id, ownerActor)
		assertNull(ownerCardView.myCheck)
		val ownerChecks = explanations.myUnderstandingChecks(ownerActor, 50)
		assertFalse(ownerChecks.any { it.explanationCardId == card.id })

		// Member sees only their own check.
		val memberCardView = explanations.get(card.id, memberActor)
		assertNotNull(memberCardView.myCheck)
		assertEquals("개발자 본인의 비공개 이해 메모", memberCardView.myCheck.confirmNote)

		// Export bundle MUST exclude `understanding_checks` (NOT_EXPORTED) and never leak the private note.
		val exportRes = call("GET", "/api/export")
		assertEquals(200, exportRes.statusCode(), exportRes.body())
		val bundle = obj(exportRes.body())
		val provenance = bundle["provenance"] as Map<*, *>
		val notExported = provenance["not_exported"] as Map<*, *>
		assertTrue("understanding_checks" in notExported)
		val collections = bundle["collections"] as Map<*, *>
		assertFalse("understanding_checks" in collections)
		assertTrue("explanation_cards" in collections)
		assertTrue("debt_ledger" in collections)
		assertFalse(exportRes.body().contains("개발자 본인의 비공개 이해 메모"))
		assertFalse(exportRes.body().contains("understanding.confirmed"))
		assertTrue(debtLedger.list(ownerActor, "open", "cognitive", null, 200).any { it.sourceId == card.id })
		explanations.confirmUnderstanding(card.id, ConfirmUnderstandingIn(confirmNote = "담당자가 확인했습니다"), ownerActor)
		val resolved = debtLedger.list(ownerActor, "resolved", "cognitive", null, 200).single { it.sourceId == card.id }
		assertNull(resolved.resolvedBy)
	}

	@Test
	fun `review_items lifecycle synchronizes cognitive debt_ledger in the same transaction`() {
		val workRes = call("POST", "/api/work-items", mapOf("title" to "Risk review synced work", "responsible_user_id" to "usr_owner"))
		assertEquals(201, workRes.statusCode(), workRes.body())
		val workId = obj(workRes.body())["id"] as String
		val runId = Ids.run()
		jdbc.sql(
			"""
			insert into runs (id, work_item_id, executor, state, end_reason, ended_at)
			values (:id, :wid, 'claude_code', 'ended', 'submitted', now())
			""".trimIndent(),
		).param("id", runId).param("wid", workId).update()

		val revId = Ids.review()
		val targetRef = "0123456789abcdef0123456789abcdef01234567"
		jdbc.sql(
			"""
			insert into review_items (id, org_id, work_item_id, run_id, recipient_user_id, reason, raised_by, target_kind, target_ref, source_key, evidence)
			values (:id, 'org_owner', :wid, :rid, 'usr_owner', 'risk_path', 'rule', 'run_snapshot', :ref, :rid, '{"files":["apps/server/auth/Auth.kt"]}'::jsonb)
			""".trimIndent(),
		).param("id", revId).param("wid", workId).param("rid", runId).param("ref", targetRef).update()

		// Creating an ExplanationCard for a risk_path review enforces critical_hotspot and opens cognitive debt.
		val card = explanations.createOrRefresh(
			CreateExplanationIn(reviewItemId = revId, riskTier = "standard"),
			facts.person("usr_owner"),
		)
		assertEquals("critical_hotspot", card.riskTier)
		assertTrue(debtLedger.list(facts.person("usr_owner"), "open", "cognitive", null, 50).any { it.sourceKind == "rvw" && it.sourceId == revId })

		val owner = facts.person("usr_owner")
		val member = facts.person(createMember("second-review-reader"))
		assertEquals(0, explanations.confirmUnderstanding(card.id, ConfirmUnderstandingIn(confirmNote = "내용을 확인했습니다"), member).resolvedDebtCount)
		val replay = explanations.createOrRefresh(CreateExplanationIn(reviewItemId = revId, intentSummary = "replacement"), owner)
		assertEquals(card.id, replay.id)
		assertEquals(card.intentSummary, replay.intentSummary)
		assertNotNull(explanations.get(card.id, member).myCheck)

		// Approving the review_item resolves its cognitive debt inside the same transaction.
		reviews.decide(revId, ReviewDecisionIn(decision = "approved", targetRef = targetRef, note = "승인"), "person", "usr_owner")
		assertFalse(debtLedger.list(facts.person("usr_owner"), "open", "cognitive", null, 50).any { it.sourceKind == "rvw" && it.sourceId == revId })
		val resolved = debtLedger.list(facts.person("usr_owner"), "resolved", "cognitive", null, 50)
		assertTrue(resolved.any { it.sourceKind == "rvw" && it.sourceId == revId })
	}

	@Test
	fun `document_versions records section hashes and linked_code_refs, supports If-Match lock, and blocks git direct body writes`() {
		// Product document: computes section_hashes and stores linked_code_refs.
		val prodRes = call(
			"POST", "/api/documents",
			mapOf(
				"title" to "Slice 5 Architecture Doc",
				"source_of_truth" to "product",
				"body_markdown" to "## 배경\n내용 하나\n\n## 설계\n내용 둘",
				"linked_code_refs" to listOf("apps/server/src/main/kotlin/Example.kt"),
			),
		)
		assertEquals(201, prodRes.statusCode(), prodRes.body())
		val prod = obj(prodRes.body())
		val docId = (prod["document"] as Map<*, *>)["id"] as String
		val shown = prod["shown"] as Map<*, *>
		val hashes = shown["section_hashes"] as Map<*, *>
		assertTrue("배경" in hashes && "설계" in hashes)
		assertEquals(listOf("apps/server/src/main/kotlin/Example.kt"), shown["linked_code_refs"])

		// If-Match optimistic locking: stale version returns 409, current version 0 returns 200.
		val stalePatch = call("PATCH", "/api/documents/$docId", mapOf("title" to "Stale"), mapOf("If-Match" to "\"99\""))
		assertEquals(409, stalePatch.statusCode(), stalePatch.body())
		val conflictingPatch = call("PATCH", "/api/documents/$docId", mapOf("title" to "Stale", "version" to 0),
			mapOf("If-Match" to "\"99\""))
		assertEquals(409, conflictingPatch.statusCode(), conflictingPatch.body())
		val okPatch = call("PATCH", "/api/documents/$docId", mapOf("title" to "Updated via If-Match"), mapOf("If-Match" to "\"0\""))
		assertEquals(200, okPatch.statusCode(), okPatch.body())

		// Git document (DEC-0052): direct body_markdown write is strictly refused with 400.
		val gitRes = call(
			"POST", "/api/documents",
			mapOf(
				"title" to "Git Sourced Spec",
				"source_of_truth" to "git",
				"git" to mapOf("repo" to "example.org/project/docs", "path" to "docs/spec.md", "branch" to "main"),
			),
		)
		assertEquals(201, gitRes.statusCode(), gitRes.body())
		val gitDocId = (obj(gitRes.body())["document"] as Map<*, *>)["id"] as String
		val overwriteAttempt = call("POST", "/api/documents/$gitDocId/versions", mapOf("body_markdown" to "직접 덮어쓰기 시도"))
		assertEquals(400, overwriteAttempt.statusCode(), overwriteAttempt.body())
	}

	@Test
	fun `home_view_pref defaults to inbox_debt, switches across Option D values, and rejects invalid preferences`() {
		val initial = call("GET", "/api/me")
		assertEquals(200, initial.statusCode(), initial.body())
		assertEquals("inbox_debt", obj(initial.body())["home_view_pref"])

		val toChat = call("PUT", "/api/v1/users/me/preferences", mapOf("home_view_pref" to "chat_bot"))
		assertEquals(200, toChat.statusCode(), toChat.body())
		assertEquals("chat_bot", obj(toChat.body())["home_view_pref"])

		val invalid = call("PUT", "/api/me/home-view", mapOf("home_view_pref" to "unknown_view"))
		assertEquals(400, invalid.statusCode(), invalid.body())

		val backDefault = call("PUT", "/api/me/home-view", mapOf("home_view_pref" to "inbox_debt"))
		assertEquals(200, backDefault.statusCode(), backDefault.body())
		assertEquals("inbox_debt", obj(backDefault.body())["home_view_pref"])

		// Manual debt create + summary check.
		val createdDebt = debtLedger.create(
			CreateDebtIn(debtKind = "technical", severity = "medium", title = "리팩터링 후보"),
			facts.person("usr_owner"),
		)
		assertEquals("open", createdDebt.status)
		val summaryRes = call("GET", "/api/v1/debt/summary")
		assertEquals(200, summaryRes.statusCode(), summaryRes.body())
		assertTrue((obj(summaryRes.body())["open_technical"] as Number).toInt() >= 1)
		assertFailsWith<BadRequestException> {
			explanations.setHomeViewPref("usr_owner", "bad")
		}
	}
}
