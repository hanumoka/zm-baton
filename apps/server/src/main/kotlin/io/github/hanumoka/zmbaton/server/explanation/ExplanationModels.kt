package io.github.hanumoka.zmbaton.server.explanation

import com.fasterxml.jackson.annotation.JsonProperty
import java.time.OffsetDateTime

/** Logical change cohort inside an ExplanationCard (V20, DEC-0248). */
data class LogicalCohort(
	val order: Int,
	val title: String,
	val rationale: String,
	val files: List<String> = emptyList(),
)

/** Personal understanding confirmation evidence for the requesting user only (DEC-0092 §4). */
data class UnderstandingCheckView(
	val id: String,
	@JsonProperty("explanation_card_id") val explanationCardId: String,
	@JsonProperty("risk_tier") val riskTier: String,
	@JsonProperty("confirm_note") val confirmNote: String?,
	@JsonProperty("confirmed_revision") val confirmedRevision: Int,
	@JsonProperty("confirmed_at") val confirmedAt: OffsetDateTime,
)

data class ExplanationCardView(
	val id: String,
	@JsonProperty("org_id") val orgId: String,
	@JsonProperty("project_id") val projectId: String?,
	@JsonProperty("work_item_id") val workItemId: String?,
	@JsonProperty("run_id") val runId: String?,
	@JsonProperty("agent_session_id") val agentSessionId: String?,
	@JsonProperty("review_item_id") val reviewItemId: String?,
	val revision: Int,
	@JsonProperty("risk_tier") val riskTier: String,
	@JsonProperty("intent_summary") val intentSummary: String,
	@JsonProperty("logical_cohorts") val logicalCohorts: List<LogicalCohort>,
	@JsonProperty("mermaid_diagram") val mermaidDiagram: String?,
	@JsonProperty("audience_views") val audienceViews: Map<String, String>,
	@JsonProperty("source_ref") val sourceRef: String?,
	@JsonProperty("created_by") val createdBy: String,
	@JsonProperty("created_at") val createdAt: OffsetDateTime,
	@JsonProperty("updated_at") val updatedAt: OffsetDateTime,
	/** The requesting person's own confirmation for the current revision; never another person's. */
	@JsonProperty("my_check") val myCheck: UnderstandingCheckView?,
)

data class CreateExplanationIn(
	@JsonProperty("work_item_id") val workItemId: String? = null,
	@JsonProperty("run_id") val runId: String? = null,
	@JsonProperty("agent_session_id") val agentSessionId: String? = null,
	@JsonProperty("review_item_id") val reviewItemId: String? = null,
	@JsonProperty("risk_tier") val riskTier: String? = null,
	@JsonProperty("intent_summary") val intentSummary: String? = null,
	@JsonProperty("logical_cohorts") val logicalCohorts: List<LogicalCohort>? = null,
	@JsonProperty("mermaid_diagram") val mermaidDiagram: String? = null,
	@JsonProperty("audience_views") val audienceViews: Map<String, String>? = null,
	@JsonProperty("source_ref") val sourceRef: String? = null,
)

data class ConfirmUnderstandingIn(
	/** Required (>= 5 trimmed chars) when the card's risk_tier is `critical_hotspot`; optional for `standard`. */
	@JsonProperty("confirm_note") val confirmNote: String? = null,
	/** Optional optimistic revision check; defaults to the card's current revision when omitted. */
	@JsonProperty("confirmed_revision") val confirmedRevision: Int? = null,
)

data class ConfirmUnderstandingOut(
	val check: UnderstandingCheckView,
	val card: ExplanationCardView,
	@JsonProperty("resolved_debt_count") val resolvedDebtCount: Int,
)

data class DebtLedgerItemView(
	val id: String,
	@JsonProperty("org_id") val orgId: String,
	@JsonProperty("project_id") val projectId: String?,
	@JsonProperty("debt_kind") val debtKind: String,
	val severity: String,
	val title: String,
	val summary: String?,
	@JsonProperty("source_kind") val sourceKind: String,
	@JsonProperty("source_id") val sourceId: String,
	@JsonProperty("churn_complexity_score") val churnComplexityScore: Int,
	val status: String,
	@JsonProperty("resolved_by") val resolvedBy: String?,
	@JsonProperty("resolved_at") val resolvedAt: OffsetDateTime?,
	@JsonProperty("created_at") val createdAt: OffsetDateTime,
	@JsonProperty("updated_at") val updatedAt: OffsetDateTime,
)

data class CreateDebtIn(
	@JsonProperty("project_id") val projectId: String? = null,
	@JsonProperty("debt_kind") val debtKind: String,
	val severity: String = "medium",
	val title: String,
	val summary: String? = null,
	@JsonProperty("source_kind") val sourceKind: String = "manual",
	@JsonProperty("source_id") val sourceId: String? = null,
	@JsonProperty("churn_complexity_score") val churnComplexityScore: Int = 0,
)

data class DebtStatusIn(
	val status: String,
	val note: String? = null,
)

/** Aggregate debt counts only (no per-person surveillance metrics; DEC-0092 §4). */
data class DebtSummaryView(
	@JsonProperty("open_total") val openTotal: Int,
	@JsonProperty("open_cognitive") val openCognitive: Int,
	@JsonProperty("open_technical") val openTechnical: Int,
	@JsonProperty("open_intent") val openIntent: Int,
	@JsonProperty("open_critical") val openCritical: Int,
	@JsonProperty("resolved_total") val resolvedTotal: Int,
)

data class HomeViewPrefIn(
	@JsonProperty("home_view_pref") val homeViewPref: String,
)
