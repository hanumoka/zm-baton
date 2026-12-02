package io.github.hanumoka.zmbaton.server.explanation

import io.github.hanumoka.zmbaton.server.BadRequestException
import io.github.hanumoka.zmbaton.server.ConflictException
import io.github.hanumoka.zmbaton.server.Ids
import io.github.hanumoka.zmbaton.server.NotFoundException
import io.github.hanumoka.zmbaton.server.SessionService
import io.github.hanumoka.zmbaton.server.permission.Actor
import io.github.hanumoka.zmbaton.server.permission.PermissionFacts
import io.github.hanumoka.zmbaton.server.permission.PermissionRules
import org.springframework.jdbc.core.simple.JdbcClient
import org.springframework.stereotype.Service
import org.springframework.transaction.annotation.Transactional
import tools.jackson.core.type.TypeReference
import tools.jackson.databind.ObjectMapper
import java.sql.ResultSet
import java.time.OffsetDateTime

/**
 * ExplanationCard generation and 2-tier understanding check service (V20, DEC-0248).
 *
 * Security & privacy invariants:
 * - `standard` risk tier allows 1-click confirmation (note optional).
 * - `critical_hotspot` risk tier requires a non-trivial confirmation note (>= 5 trimmed chars).
 * - Personal `understanding_checks` are strictly owner-only: no method accepts another user's ID
 *   or returns another person's confirmation history (DEC-0092 §4, DEC-0248).
 * - Synchronizes `debt_ledger` inside the same transaction as card creation and confirmation.
 */
@Service
class ExplanationService(
	private val jdbc: JdbcClient,
	private val json: ObjectMapper,
	private val debtLedger: DebtLedgerService,
	private val sessions: SessionService,
	private val facts: PermissionFacts,
) {
	companion object {
		val RISK_TIERS = setOf("standard", "critical_hotspot")
		const val CRITICAL_NOTE_MIN = 5
		const val NOTE_MAX = 1000
		const val SUMMARY_MAX = 4000
		const val DIAGRAM_MAX = 8000
		val HOME_VIEW_PREFS = setOf("inbox_debt", "chat_bot", "project_wiki")
	}

	private val cohortListType = object : TypeReference<List<LogicalCohort>>() {}
	private val audienceMapType = object : TypeReference<Map<String, String>>() {}
	private val anyMapType = object : TypeReference<Map<String, Any?>>() {}

	private data class ReviewAnchor(
		val id: String,
		val orgId: String,
		val workItemId: String?,
		val runId: String?,
		val reason: String,
		val targetRef: String,
		val evidence: Map<String, Any?>,
	)

	@Transactional
	fun createOrRefresh(input: CreateExplanationIn, actor: Actor): ExplanationCardView {
		val orgId = actor.orgId ?: throw BadRequestException("actor has no organization")
		val reviewId = input.reviewItemId?.trim()?.ifEmpty { null }
		var workItemId = input.workItemId?.trim()?.ifEmpty { null }
		var runId = input.runId?.trim()?.ifEmpty { null }
		val sessionId = input.agentSessionId?.trim()?.ifEmpty { null }

		val review = reviewId?.let { loadVisibleReview(it, actor) }
		if (review != null) {
			if (review.orgId != orgId || (workItemId != null && workItemId != review.workItemId) ||
				(runId != null && runId != review.runId)) throw BadRequestException("review and change references must match")
			workItemId = review.workItemId
			runId = review.runId
		}
		if (workItemId == null && reviewId == null && sessionId == null) {
			throw BadRequestException("review_item_id, work_item_id, or agent_session_id is required")
		}
		val workInfo = workItemId?.let { loadVisibleWork(it, actor) }
		if (runId != null) {
			val target = facts.run(runId) ?: throw NotFoundException("no run $runId")
			if (target.orgId != orgId || !PermissionRules.canSee(actor, target)) throw NotFoundException("no run $runId")
			val runWork = jdbc.sql("select work_item_id from runs where id = :id").param("id", runId).query(String::class.java).single()
			if (runWork != workItemId) throw BadRequestException("run and work item must match")
		}
		if (sessionId != null) {
			if (reviewId != null || workItemId != null) throw BadRequestException("a session-only card has one source")
			val exists = jdbc.sql("select count(*) from agent_sessions where id = :id and org_id = :org and user_id = :me")
				.param("id", sessionId).param("org", orgId).param("me", actor.person).query(Long::class.java).single()
			if (exists == 0L) throw NotFoundException("no session $sessionId")
		}

		// Review cards describe the immutable submitted result. Repeated requests use its canonical evidence.
		val id = if (review != null) {
			persist(CreateExplanationIn(), orgId, review, workItemId, runId, null, workInfo, "system")
		} else {
			persist(input, orgId, null, workItemId, runId, sessionId, workInfo, actor.person!!)
		}
		return get(id, actor)
	}

	/** Called in the result-submission transaction, with the persisted review as the source. */
	fun createForSubmission(reviewId: String, projectId: String?, title: String) {
		val review = readReview(reviewId)
		persist(CreateExplanationIn(), review.orgId, review, review.workItemId, review.runId, null, projectId to title, "system")
	}

	private fun persist(
		input: CreateExplanationIn, orgId: String, review: ReviewAnchor?, workItemId: String?, runId: String?,
		sessionId: String?, workInfo: Pair<String?, String>?, creator: String,
	): String {
		val reviewId = review?.id
		val anchor = anchor(reviewId, workItemId, sessionId)
		lockAnchor(anchor)
		val previous = latestId(anchor)
		if (reviewId != null && previous != null) return previous.first
		if (reviewId != null && jdbc.sql("select state from review_items where id = :id").param("id", reviewId)
			.query(String::class.java).single() != "open") throw ConflictException("이미 판정한 검토다")
		val inferredTier = if (review != null && review.reason in setOf("risk_path", "extra_billing")) "critical_hotspot" else "standard"
		val riskTier = input.riskTier?.trim()?.ifEmpty { null } ?: inferredTier
		if (riskTier !in RISK_TIERS) throw BadRequestException("risk_tier must be one of $RISK_TIERS")
		// Risk-path reviews cannot be downgraded below critical_hotspot.
		val effectiveTier = if (inferredTier == "critical_hotspot") "critical_hotspot" else riskTier

		val summary = input.intentSummary?.trim()?.take(SUMMARY_MAX)?.ifEmpty { null }
			?: buildDefaultSummary(workInfo?.second, review)
		val cohorts = input.logicalCohorts?.takeIf { it.isNotEmpty() }?.let { groups ->
			if (groups.any { it.order < 1 } || groups.distinctBy { it.order }.size != groups.size) {
				throw BadRequestException("each group needs a unique positive order")
			}
			groups.sortedBy { it.order }.map { it.copy(files = it.files.distinct()) }
		} ?: buildDefaultCohorts(review)
		val diagram = input.mermaidDiagram?.trim()?.take(DIAGRAM_MAX)?.ifEmpty { null }
			?: buildDefaultDiagram(workInfo?.second ?: review?.reason ?: "변경", cohorts)
		val audienceViews = input.audienceViews?.filterKeys { it.isNotBlank() }?.mapValues { it.value.trim().take(1500) }
			?: mapOf(
				"developer" to summary,
				"non_developer" to "핵심 목적: ${summary.lineSequence().firstOrNull() ?: summary}",
			)
		val sourceRef = input.sourceRef?.trim()?.take(200)?.ifEmpty { null } ?: review?.targetRef

		val revision = previous?.second?.plus(1) ?: 1
		val id = Ids.explanationCard()
		val projectId = workInfo?.first

		jdbc.sql(
			"""
			insert into explanation_cards (
				id, org_id, project_id, work_item_id, run_id, agent_session_id, review_item_id,
				revision, risk_tier, intent_summary, logical_cohorts_json, mermaid_diagram,
				audience_views_json, source_ref, created_by
			) values (
				:id, :org, :project, :wrk, :run, :ses, :rvw,
				:rev, :tier, :summary, cast(:cohorts as jsonb), :diagram,
				cast(:views as jsonb), :ref, :by
			)
			""".trimIndent(),
		).param("id", id).param("org", orgId).param("project", projectId).param("wrk", workItemId)
			.param("run", runId).param("ses", sessionId).param("rvw", reviewId)
			.param("rev", revision).param("tier", effectiveTier).param("summary", summary)
			.param("cohorts", json.writeValueAsString(cohorts)).param("diagram", diagram)
			.param("views", json.writeValueAsString(audienceViews)).param("ref", sourceRef)
			.param("by", creator).update()

		// Synchronize open cognitive debt inside the same transaction.
		if (reviewId == null && previous != null) debtLedger.resolveBySource(orgId, "exp", previous.first, null, "cognitive")
		val debtSourceKind = if (reviewId != null) "rvw" else "exp"
		val debtSourceId = reviewId ?: id
		debtLedger.upsertOpenDebt(
			orgId = orgId,
			projectId = projectId,
			debtKind = "cognitive",
			severity = if (effectiveTier == "critical_hotspot") "high" else "medium",
			title = "이해 확인 필요: ${workInfo?.second ?: summary.lineSequence().firstOrNull() ?: id}",
			summary = summary.take(300),
			sourceKind = debtSourceKind,
			sourceId = debtSourceId,
			churnScore = cohorts.sumOf { it.files.size }.coerceAtLeast(1),
		)

		sessions.audit(
			if (creator == "system") "system" else "person", creator, "explanation.created", "exp", id,
			mapOf("review_item_id" to reviewId, "work_item_id" to workItemId, "revision" to revision, "risk_tier" to effectiveTier),
		)
		return id
	}

	// Table and column names only come from these three fixed choices.
	private data class Anchor(val table: String, val column: String, val id: String, val qualifier: String)
	private fun anchor(review: String?, work: String?, session: String?): Anchor = when {
		review != null -> Anchor("review_items", "review_item_id", review, "")
		work != null -> Anchor("work_items", "work_item_id", work, "and review_item_id is null")
		else -> Anchor("agent_sessions", "agent_session_id", requireNotNull(session), "and review_item_id is null and work_item_id is null")
	}

	private fun lockAnchor(anchor: Anchor) {
		jdbc.sql("select id from ${anchor.table} where id = :id for update").param("id", anchor.id).query(String::class.java).single()
	}

	private fun latestId(anchor: Anchor): Pair<String, Int>? =
		jdbc.sql("select id, revision from explanation_cards where ${anchor.column} = :id ${anchor.qualifier} order by revision desc limit 1")
			.param("id", anchor.id).query { rs, _ -> rs.getString(1) to rs.getInt(2) }.optional().orElse(null)

	fun get(id: String, actor: Actor): ExplanationCardView {
		val target = facts.explanationCard(id) ?: throw NotFoundException("no explanation card $id")
		if (!PermissionRules.canSee(actor, target)) throw NotFoundException("no explanation card $id")
		val row = jdbc.sql("$SELECT_CARD where id = :id").param("id", id).query { rs, _ -> mapCard(rs, actor.person!!) }
			.optional().orElseThrow { NotFoundException("no explanation card $id") }
		return row
	}

	fun latestForReview(reviewId: String, actor: Actor): ExplanationCardView? {
		loadVisibleReview(reviewId, actor)
		return jdbc.sql("$SELECT_CARD where review_item_id = :rvw order by revision desc, created_at desc limit 1")
			.param("rvw", reviewId).query { rs, _ -> mapCard(rs, actor.person!!) }.optional().orElse(null)
	}

	fun listForWork(workItemId: String, actor: Actor): List<ExplanationCardView> {
		loadVisibleWork(workItemId, actor)
		return jdbc.sql("select id from explanation_cards where work_item_id = :wrk and org_id = :org order by created_at desc")
			.param("wrk", workItemId).param("org", actor.orgId).query(String::class.java).list().filterNotNull().asSequence()
			.filter { id -> facts.explanationCard(id)?.let { PermissionRules.canSee(actor, it) } == true }
			.take(20).map { get(it, actor) }.toList()
	}

	/**
	 * Records a personal 2-tier understanding confirmation and resolves linked cognitive debt
	 * inside a single transaction (V20, DEC-0248).
	 */
	@Transactional
	fun confirmUnderstanding(cardId: String, input: ConfirmUnderstandingIn, actor: Actor): ConfirmUnderstandingOut {
		val personId = actor.person ?: throw BadRequestException("person actor is required")
		val card = get(cardId, actor)
		val anchor = anchor(card.reviewItemId, card.workItemId, card.agentSessionId)
		lockAnchor(anchor)
		if (latestId(anchor)?.first != cardId) throw ConflictException("새 판본이 있다. 해설 카드를 다시 읽는다")
		val targetRevision = input.confirmedRevision ?: card.revision
		if (targetRevision != card.revision) {
			throw ConflictException("해설 카드가 판본 ${card.revision}으로 바뀌었다(보낸 판본 $targetRevision). 다시 읽고 확인한다")
		}
		val note = input.confirmNote?.trim()?.ifEmpty { null }
		if (note != null && note.codePointCount(0, note.length) > NOTE_MAX) {
			throw BadRequestException("confirm_note must be at most $NOTE_MAX characters")
		}
		if (card.riskTier == "critical_hotspot" && (note == null || note.codePointCount(0, note.length) < CRITICAL_NOTE_MIN)) {
			throw BadRequestException("핵심 변경(critical_hotspot) 이해 확인은 최소 ${CRITICAL_NOTE_MIN}자 이상의 확인 메모가 필요하다")
		}

		val checkId = Ids.understandingCheck()
		val saved = jdbc.sql(
			"""
			insert into understanding_checks (
				id, org_id, explanation_card_id, user_id, risk_tier, confirm_note, confirmed_revision
			) values (
				:id, :org, :card, :user, :tier, :note, :rev
			)
			on conflict (explanation_card_id, user_id, confirmed_revision)
			do update set confirm_note = excluded.confirm_note, confirmed_at = now()
			returning id, explanation_card_id, risk_tier, confirm_note, confirmed_revision, confirmed_at
			""".trimIndent(),
		).param("id", checkId).param("org", card.orgId).param("card", card.id).param("user", personId)
			.param("tier", card.riskTier).param("note", note).param("rev", targetRevision)
			.query { rs, _ -> mapCheck(rs) }.single()

		// Personal checks are absent from shared audit and export, including the identity of the confirmer.
		val responsible = when {
			card.reviewItemId != null -> jdbc.sql("select recipient_user_id from review_items where id = :id")
				.param("id", card.reviewItemId).query(String::class.java).single()
			card.workItemId != null -> jdbc.sql("select responsible_user_id from work_items where id = :id")
				.param("id", card.workItemId).query(String::class.java).optional().orElse(null) ?: card.createdBy
			else -> card.createdBy
		}
		val resolved = when {
			responsible != personId -> 0
			card.reviewItemId != null -> debtLedger.resolveBySource(card.orgId, "rvw", card.reviewItemId, null, "cognitive")
			else -> debtLedger.resolveBySource(card.orgId, "exp", card.id, null, "cognitive")
		}
		return ConfirmUnderstandingOut(check = saved, card = get(card.id, actor), resolvedDebtCount = resolved)
	}

	/**
	 * Strictly self-only understanding check history (DEC-0092 §4, DEC-0248).
	 * Never accepts a target user_id parameter and never returns another person's records.
	 */
	fun myUnderstandingChecks(actor: Actor, limit: Int): List<UnderstandingCheckView> {
		val personId = actor.person ?: return emptyList()
		return jdbc.sql(
			"""
			select id, explanation_card_id, risk_tier, confirm_note, confirmed_revision, confirmed_at
			  from understanding_checks
			 where user_id = :me
			 order by confirmed_at desc, id desc
			 limit :limit
			""".trimIndent(),
		).param("me", personId).param("limit", limit.coerceIn(1, 100)).query { rs, _ -> mapCheck(rs) }.list()
	}

	/** Updates the signed-in person's own start-screen preference (Option D, DEC-0246 §4). */
	@Transactional
	fun setHomeViewPref(personId: String, rawPref: String): String {
		val pref = rawPref.trim()
		if (pref !in HOME_VIEW_PREFS) {
			throw BadRequestException("home_view_pref must be one of $HOME_VIEW_PREFS")
		}
		val updated = jdbc.sql("update users set home_view_pref = :pref where id = :id")
			.param("pref", pref).param("id", personId).update()
		if (updated == 0) throw NotFoundException("no user $personId")
		sessions.audit("person", personId, "user.home_view_pref_updated", "usr", personId, mapOf("home_view_pref" to pref))
		return pref
	}

	private fun loadVisibleReview(reviewId: String, actor: Actor): ReviewAnchor {
		val target = facts.review(reviewId) ?: throw NotFoundException("no review $reviewId")
		if (target.orgId != actor.orgId || !PermissionRules.canSee(actor, target)) throw NotFoundException("no review $reviewId")
		return readReview(reviewId)
	}

	private fun readReview(reviewId: String): ReviewAnchor =
		jdbc.sql(
			"""
			select id, org_id, work_item_id, run_id, reason, target_ref, evidence::text as evidence
			  from review_items where id = :id
			""".trimIndent(),
		).param("id", reviewId).query { rs, _ ->
			ReviewAnchor(
				id = rs.getString("id"),
				orgId = rs.getString("org_id"),
				workItemId = rs.getString("work_item_id"),
				runId = rs.getString("run_id"),
				reason = rs.getString("reason"),
				targetRef = rs.getString("target_ref"),
				evidence = rs.getString("evidence")?.let { json.readValue(it, anyMapType) } ?: emptyMap(),
			)
		}.optional().orElseThrow { NotFoundException("no review $reviewId") }

	private fun loadVisibleWork(workItemId: String, actor: Actor): Pair<String?, String> {
		val target = facts.workItem(workItemId) ?: throw NotFoundException("no work item $workItemId")
		if (target.orgId != actor.orgId || !PermissionRules.canSee(actor, target)) throw NotFoundException("no work item $workItemId")
		return jdbc.sql("select project_id, title from work_items where id = :id").param("id", workItemId)
			.query { rs, _ -> rs.getString(1) to rs.getString(2) }.optional()
			.orElseThrow { NotFoundException("no work item $workItemId") }
	}

	private fun buildDefaultSummary(workTitle: String?, review: ReviewAnchor?): String {
		val lines = mutableListOf<String>()
		lines += "1. 변경 대상: ${workTitle ?: review?.id ?: "제출된 변경"}"
		lines += "2. 검토 사유: ${review?.reason ?: "변경 해설 요청"}"
		val files = extractEvidenceFiles(review)
		lines += "3. 영향 파일 수: ${files.size}개"
		lines += "4. 기준 스냅샷: ${review?.targetRef?.take(12) ?: "미지정"}"
		lines += "5. 확인 안내: 핵심 경계와 부작용 여부를 논리 묶음 순서대로 확인한다."
		return lines.joinToString("\n")
	}

	private fun buildDefaultCohorts(review: ReviewAnchor?): List<LogicalCohort> {
		val files = extractEvidenceFiles(review)
		if (files.isEmpty()) {
			return listOf(LogicalCohort(1, "변경 요약", "제출된 변경의 목적과 영향 범위를 확인한다", emptyList()))
		}
		val stages = listOf("데이터베이스", "업무 로직", "API", "화면", "테스트")
		val grouped = files.groupBy { path ->
			val name = path.substringAfterLast('/').lowercase()
			when {
				"/test/" in path || "/tests/" in path || "test." in name || "tests." in name || "_test." in name -> stages[4]
				"/migration/" in path || name.endsWith(".sql") -> stages[0]
				"api." in name || "controller." in name || "/api/" in path -> stages[2]
				path.startsWith("apps/web/") || path.startsWith("apps/desktop/") -> stages[3]
				else -> stages[1]
			}
		}
		return stages.filter { it in grouped }.mapIndexed { idx, stage ->
			val paths = grouped.getValue(stage)
			LogicalCohort(idx + 1, stage, "변경된 파일 ${paths.size}개", paths)
		}
	}

	private fun buildDefaultDiagram(label: String, cohorts: List<LogicalCohort>): String {
		val safeLabel = label.replace("\"", "'").take(40)
		val sb = StringBuilder("flowchart LR\n  A[\"$safeLabel\"]")
		cohorts.take(5).forEachIndexed { idx, c ->
			val node = "C${idx + 1}"
			val title = c.title.replace("\"", "'").take(40)
			sb.append("\n  A --> $node[\"$title\"]")
		}
		return sb.toString()
	}

	@Suppress("UNCHECKED_CAST")
	private fun extractEvidenceFiles(review: ReviewAnchor?): List<String> {
		if (review == null) return emptyList()
		val files = (review.evidence["files"] as? List<*>)?.mapNotNull { it as? String } ?: emptyList()
		val matches = (review.evidence["matches"] as? List<*>)
			?.flatMap { ((it as? Map<*, *>)?.get("files") as? List<*>)?.mapNotNull { f -> f as? String } ?: emptyList() }
			?: emptyList()
		return (matches + files).distinct()
	}

	private fun mapCard(rs: ResultSet, viewerPersonId: String): ExplanationCardView {
		val id = rs.getString("id")
		val revision = rs.getInt("revision")
		val myCheck = jdbc.sql(
			"""
			select id, explanation_card_id, risk_tier, confirm_note, confirmed_revision, confirmed_at
			  from understanding_checks
			 where explanation_card_id = :card and user_id = :me and confirmed_revision = :rev
			 limit 1
			""".trimIndent(),
		).param("card", id).param("me", viewerPersonId).param("rev", revision)
			.query { crs, _ -> mapCheck(crs) }.optional().orElse(null)

		return ExplanationCardView(
			id = id,
			orgId = rs.getString("org_id"),
			projectId = rs.getString("project_id"),
			workItemId = rs.getString("work_item_id"),
			runId = rs.getString("run_id"),
			agentSessionId = rs.getString("agent_session_id"),
			reviewItemId = rs.getString("review_item_id"),
			revision = revision,
			riskTier = rs.getString("risk_tier"),
			intentSummary = rs.getString("intent_summary"),
			logicalCohorts = json.readValue(rs.getString("logical_cohorts_json"), cohortListType),
			mermaidDiagram = rs.getString("mermaid_diagram"),
			audienceViews = json.readValue(rs.getString("audience_views_json"), audienceMapType),
			sourceRef = rs.getString("source_ref"),
			createdBy = rs.getString("created_by"),
			createdAt = rs.getObject("created_at", OffsetDateTime::class.java),
			updatedAt = rs.getObject("updated_at", OffsetDateTime::class.java),
			myCheck = myCheck,
		)
	}

	private fun mapCheck(rs: ResultSet): UnderstandingCheckView = UnderstandingCheckView(
		id = rs.getString("id"),
		explanationCardId = rs.getString("explanation_card_id"),
		riskTier = rs.getString("risk_tier"),
		confirmNote = rs.getString("confirm_note"),
		confirmedRevision = rs.getInt("confirmed_revision"),
		confirmedAt = rs.getObject("confirmed_at", OffsetDateTime::class.java),
	)

	private val SELECT_CARD = """
		select id, org_id, project_id, work_item_id, run_id, agent_session_id, review_item_id,
		       revision, risk_tier, intent_summary, logical_cohorts_json::text as logical_cohorts_json,
		       mermaid_diagram, audience_views_json::text as audience_views_json, source_ref,
		       created_by, created_at, updated_at
		  from explanation_cards
	""".trimIndent()
}
