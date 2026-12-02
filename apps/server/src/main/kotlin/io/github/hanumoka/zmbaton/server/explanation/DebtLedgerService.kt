package io.github.hanumoka.zmbaton.server.explanation

import io.github.hanumoka.zmbaton.server.BadRequestException
import io.github.hanumoka.zmbaton.server.Ids
import io.github.hanumoka.zmbaton.server.NotFoundException
import io.github.hanumoka.zmbaton.server.SessionService
import io.github.hanumoka.zmbaton.server.permission.Actor
import io.github.hanumoka.zmbaton.server.permission.PermissionFacts
import io.github.hanumoka.zmbaton.server.permission.PermissionRules
import org.springframework.jdbc.core.simple.JdbcClient
import org.springframework.stereotype.Service
import org.springframework.transaction.annotation.Transactional
import java.sql.ResultSet
import java.time.OffsetDateTime

/**
 * Unified cognitive / technical / intent debt ledger (V20, DEC-0248).
 *
 * Keeps `debt_ledger` synchronized inside the same transaction as `review_items`,
 * `explanation_cards`, `understanding_checks`, and `notices` without ever exposing
 * per-person surveillance metrics (DEC-0092 §4).
 */
@Service
class DebtLedgerService(
	private val jdbc: JdbcClient,
	private val sessions: SessionService,
	private val facts: PermissionFacts,
) {
	companion object {
		val KINDS = setOf("cognitive", "technical", "intent")
		val SEVERITIES = setOf("low", "medium", "high", "critical")
		val STATUSES = setOf("open", "resolved", "waived")
		const val TITLE_MAX = 300
		const val SUMMARY_MAX = 2000
	}

	/**
	 * Opens or updates an open debt entry for `(orgId, debtKind, sourceKind, sourceId)` in the caller's transaction.
	 * Enforces the single open row per source invariant (`debt_ledger_one_open_source`).
	 */
	@Transactional
	fun upsertOpenDebt(
		orgId: String,
		projectId: String?,
		debtKind: String,
		severity: String,
		title: String,
		summary: String?,
		sourceKind: String,
		sourceId: String,
		churnScore: Int = 0,
	): String {
		if (debtKind !in KINDS) throw BadRequestException("debt_kind must be one of $KINDS")
		if (severity !in SEVERITIES) throw BadRequestException("severity must be one of $SEVERITIES")
		val cleanTitle = title.trim().take(TITLE_MAX)
		if (cleanTitle.isEmpty()) throw BadRequestException("title is required")
		val cleanSummary = summary?.trim()?.take(SUMMARY_MAX)?.ifEmpty { null }
		val safeScore = churnScore.coerceAtLeast(0)

		val id = Ids.debtLedger()
		return jdbc.sql(
			"""
			insert into debt_ledger (
				id, org_id, project_id, debt_kind, severity, title, summary,
				source_kind, source_id, churn_complexity_score, status
			) values (
				:id, :org, :project, :kind, :severity, :title, :summary,
				:sk, :sid, :score, 'open'
			)
			on conflict (org_id, debt_kind, source_kind, source_id) where status = 'open'
			do update set severity = excluded.severity, title = excluded.title,
				summary = coalesce(excluded.summary, debt_ledger.summary),
				churn_complexity_score = greatest(debt_ledger.churn_complexity_score, excluded.churn_complexity_score),
				updated_at = now()
			returning id
			""".trimIndent(),
		).param("id", id).param("org", orgId).param("project", projectId).param("kind", debtKind)
			.param("severity", severity).param("title", cleanTitle).param("summary", cleanSummary)
			.param("sk", sourceKind).param("sid", sourceId).param("score", safeScore).query(String::class.java).single()
	}

	/**
	 * Marks open debt items for a given source as `resolved` inside the caller's transaction.
	 */
	@Transactional
	fun resolveBySource(
		orgId: String,
		sourceKind: String,
		sourceId: String,
		actorId: String?,
		debtKind: String? = null,
	): Int = jdbc.sql(
		"""
		update debt_ledger
		   set status = 'resolved', resolved_by = :actor, resolved_at = now(), updated_at = now()
		 where org_id = :org and source_kind = :sk and source_id = :sid and status = 'open'
		   and (cast(:kind as text) is null or debt_kind = :kind)
		""".trimIndent(),
	).param("actor", actorId).param("org", orgId).param("sk", sourceKind).param("sid", sourceId)
		.param("kind", debtKind).update()

	@Transactional
	fun create(input: CreateDebtIn, actor: Actor): DebtLedgerItemView {
		val orgId = actor.orgId ?: throw BadRequestException("actor has no organization")
		val debtKind = input.debtKind.trim()
		val severity = input.severity.trim().ifEmpty { "medium" }
		val sourceKind = input.sourceKind.trim().ifEmpty { "manual" }
		if (sourceKind != "manual") throw BadRequestException("manually recorded debt must use the manual source")
		// Give manual entries their own identity; automated sources use upsertOpenDebt directly.
		if (!input.sourceId.isNullOrBlank()) throw BadRequestException("the server assigns the source_id of a manual entry")
		val sourceId = Ids.debtLedger()
		val projectId = input.projectId?.trim()?.ifEmpty { null }
		if (projectId != null) {
			val exists = jdbc.sql("select count(*) from projects where id = :id and org_id = :org")
				.param("id", projectId).param("org", orgId).query(Long::class.java).single()
			if (exists == 0L) throw NotFoundException("no project $projectId")
		}
		val id = upsertOpenDebt(
			orgId = orgId,
			projectId = projectId,
			debtKind = debtKind,
			severity = severity,
			title = input.title,
			summary = input.summary,
			sourceKind = sourceKind,
			sourceId = sourceId,
			churnScore = input.churnComplexityScore,
		)
		sessions.audit(
			"person", actor.person!!, "debt.opened", "dbt", id,
			mapOf("debt_kind" to debtKind, "severity" to severity, "source_kind" to sourceKind, "source_id" to sourceId),
		)
		return get(id, actor)
	}

	@Transactional
	fun updateStatus(id: String, input: DebtStatusIn, actor: Actor): DebtLedgerItemView {
		val next = input.status.trim()
		if (next !in STATUSES) throw BadRequestException("status must be one of $STATUSES")
		val current = get(id, actor)
		if (current.sourceKind != "manual") throw BadRequestException("연결된 검토나 해설 카드에서 상태를 바꾼다")
		if (next == "open") {
			jdbc.sql("update debt_ledger set status = 'open', resolved_by = null, resolved_at = null, updated_at = now() where id = :id")
				.param("id", id).update()
		} else {
			jdbc.sql("update debt_ledger set status = :status, resolved_by = :by, resolved_at = now(), updated_at = now() where id = :id")
				.param("status", next).param("by", actor.person!!).param("id", id).update()
		}
		sessions.audit(
			"person", actor.person!!, "debt.$next", "dbt", id,
			mapOf("from" to current.status, "to" to next, "note" to input.note?.trim()?.take(500)),
		)
		return get(id, actor)
	}

	fun get(id: String, actor: Actor): DebtLedgerItemView {
		val target = facts.debtLedger(id) ?: throw NotFoundException("no debt item $id")
		if (!PermissionRules.canSee(actor, target)) throw NotFoundException("no debt item $id")
		return jdbc.sql("$SELECT_COLUMNS where id = :id").param("id", id).query { rs, _ -> mapRow(rs) }
			.optional().orElseThrow { NotFoundException("no debt item $id") }
	}

	fun list(actor: Actor, status: String?, debtKind: String?, projectId: String?, limit: Int): List<DebtLedgerItemView> {
		val orgId = actor.orgId ?: return emptyList()
		if (status != null && status !in STATUSES) throw BadRequestException("status must be one of $STATUSES")
		if (debtKind != null && debtKind !in KINDS) throw BadRequestException("debt_kind must be one of $KINDS")
		return visibleRows(actor, orgId, status, debtKind, projectId).take(limit.coerceIn(1, 200)).toList()
	}

	private fun visibleRows(actor: Actor, orgId: String, status: String?, debtKind: String?, projectId: String?): Sequence<DebtLedgerItemView> {
		val rows = jdbc.sql(
			"""
			$SELECT_COLUMNS
			 where org_id = :org
			   and (cast(:status as text) is null or status = :status)
			   and (cast(:kind as text) is null or debt_kind = :kind)
			   and (cast(:project as text) is null or project_id = :project)
			 order by case status when 'open' then 0 else 1 end,
			          case severity when 'critical' then 0 when 'high' then 1 when 'medium' then 2 else 3 end,
			          updated_at desc, id desc
			""".trimIndent(),
		).param("org", orgId).param("status", status).param("kind", debtKind)
			.param("project", projectId)
			.query { rs, _ -> mapRow(rs) }.list()
		return rows.asSequence().filter { row -> row.sourceKind == "manual" || facts.debtLedger(row.id)?.let { PermissionRules.canSee(actor, it) } == true }
	}

	/** Aggregate team/org debt counts visible to [actor] (no per-person breakdown). */
	fun summary(actor: Actor, projectId: String? = null): DebtSummaryView {
		val visible = actor.orgId?.let { visibleRows(actor, it, null, null, projectId).toList() }.orEmpty()
		val open = visible.filter { it.status == "open" }
		return DebtSummaryView(
			openTotal = open.size,
			openCognitive = open.count { it.debtKind == "cognitive" },
			openTechnical = open.count { it.debtKind == "technical" },
			openIntent = open.count { it.debtKind == "intent" },
			openCritical = open.count { it.severity == "critical" || it.severity == "high" },
			resolvedTotal = visible.count { it.status != "open" },
		)
	}

	private fun mapRow(rs: ResultSet): DebtLedgerItemView = DebtLedgerItemView(
		id = rs.getString("id"),
		orgId = rs.getString("org_id"),
		projectId = rs.getString("project_id"),
		debtKind = rs.getString("debt_kind"),
		severity = rs.getString("severity"),
		title = rs.getString("title"),
		summary = rs.getString("summary"),
		sourceKind = rs.getString("source_kind"),
		sourceId = rs.getString("source_id"),
		churnComplexityScore = rs.getInt("churn_complexity_score"),
		status = rs.getString("status"),
		resolvedBy = rs.getString("resolved_by"),
		resolvedAt = rs.getObject("resolved_at", OffsetDateTime::class.java),
		createdAt = rs.getObject("created_at", OffsetDateTime::class.java),
		updatedAt = rs.getObject("updated_at", OffsetDateTime::class.java),
	)

	private val SELECT_COLUMNS = """
		select id, org_id, project_id, debt_kind, severity, title, summary,
		       source_kind, source_id, churn_complexity_score, status,
		       resolved_by, resolved_at, created_at, updated_at
		  from debt_ledger
	""".trimIndent()
}
