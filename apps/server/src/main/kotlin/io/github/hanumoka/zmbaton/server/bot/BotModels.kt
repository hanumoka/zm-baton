package io.github.hanumoka.zmbaton.server.bot

import com.fasterxml.jackson.annotation.JsonProperty
import java.time.OffsetDateTime

data class BotProfileView(
	val id: String,
	@JsonProperty("org_id") val orgId: String,
	val scope: String,
	@JsonProperty("team_id") val teamId: String?,
	@JsonProperty("owner_user_id") val ownerUserId: String?,
	val name: String,
	@JsonProperty("role_kind") val roleKind: String,
	@JsonProperty("llm_endpoint_id") val llmEndpointId: String?,
	val guardrails: Map<String, Any?>,
	val revision: Int,
	val enabled: Boolean,
	@JsonProperty("created_by_user_id") val createdByUserId: String,
	@JsonProperty("created_at") val createdAt: OffsetDateTime,
	@JsonProperty("updated_at") val updatedAt: OffsetDateTime,
	@JsonProperty("can_manage") val canManage: Boolean,
)

data class BotProfileListView(
	@JsonProperty("can_manage_org_bot") val canManageOrgBot: Boolean,
	val items: List<BotProfileView>,
)

data class CreateBotProfileInput(
	val scope: String = "org",
	val teamId: String? = null,
	val name: String,
	val roleKind: String = "master",
	val llmEndpointId: String? = null,
	val guardrails: Map<String, Any?> = emptyMap(),
)

data class ChatChannelView(
	val id: String,
	@JsonProperty("org_id") val orgId: String,
	@JsonProperty("channel_kind") val channelKind: String,
	@JsonProperty("project_id") val projectId: String?,
	@JsonProperty("team_id") val teamId: String?,
	@JsonProperty("owner_user_id") val ownerUserId: String?,
	val name: String,
	@JsonProperty("active_session") val activeSession: BotSessionView?,
	@JsonProperty("bot_profile") val botProfile: BotProfileView?,
	@JsonProperty("created_at") val createdAt: OffsetDateTime,
	@JsonProperty("updated_at") val updatedAt: OffsetDateTime,
)

data class BotSessionView(
	val id: String,
	@JsonProperty("bot_profile_id") val botProfileId: String,
	@JsonProperty("channel_id") val channelId: String,
	@JsonProperty("parent_session_id") val parentSessionId: String?,
	val state: String,
	@JsonProperty("turn_count") val turnCount: Int,
	@JsonProperty("token_estimate") val tokenEstimate: Int,
	@JsonProperty("rollover_summary") val rolloverSummary: String?,
	@JsonProperty("created_at") val createdAt: OffsetDateTime,
	@JsonProperty("rolled_over_at") val rolledOverAt: OffsetDateTime?,
)

/** Compact pointer reference replacing raw long tool outputs inside turn context (DEC-0247). */
data class ToolPointerView(
	val ref: String,
	val kind: String,
	val summary: String,
	@JsonProperty("byte_length") val byteLength: Int,
)

data class ChatMessageView(
	val id: String,
	@JsonProperty("channel_id") val channelId: String,
	@JsonProperty("thread_root_id") val threadRootId: String?,
	@JsonProperty("sender_kind") val senderKind: String,
	@JsonProperty("sender_id") val senderId: String,
	val body: String,
	@JsonProperty("tool_pointers") val toolPointers: List<ToolPointerView>,
	@JsonProperty("linked_work_item_id") val linkedWorkItemId: String?,
	@JsonProperty("linked_approval_id") val linkedApprovalId: String?,
	@JsonProperty("linked_execution_id") val linkedExecutionId: String?,
	@JsonProperty("linked_execution_state") val linkedExecutionState: String?,
	@JsonProperty("bot_session_id") val botSessionId: String?,
	@JsonProperty("created_at") val createdAt: OffsetDateTime,
)

data class DurableExecutionView(
	val id: String,
	@JsonProperty("org_id") val orgId: String,
	@JsonProperty("execution_kind") val executionKind: String,
	@JsonProperty("idempotency_key") val idempotencyKey: String,
	@JsonProperty("requested_by_user_id") val requestedByUserId: String,
	@JsonProperty("channel_id") val channelId: String?,
	@JsonProperty("bot_session_id") val botSessionId: String?,
	val state: String,
	val payload: Map<String, Any?>,
	val checkpoint: Map<String, Any?>,
	val result: Map<String, Any?>?,
	@JsonProperty("attempt_count") val attemptCount: Int,
	@JsonProperty("max_attempts") val maxAttempts: Int,
	@JsonProperty("lease_owner") val leaseOwner: String?,
	@JsonProperty("lease_until") val leaseUntil: OffsetDateTime?,
	@JsonProperty("last_error") val lastError: String?,
	@JsonProperty("created_at") val createdAt: OffsetDateTime,
	@JsonProperty("updated_at") val updatedAt: OffsetDateTime,
	@JsonProperty("completed_at") val completedAt: OffsetDateTime?,
)

data class OutboxEventView(
	val id: String,
	@JsonProperty("execution_id") val executionId: String?,
	@JsonProperty("event_kind") val eventKind: String,
	val payload: Map<String, Any?>,
	val state: String,
	@JsonProperty("attempt_count") val attemptCount: Int,
	@JsonProperty("last_error") val lastError: String?,
	@JsonProperty("created_at") val createdAt: OffsetDateTime,
	@JsonProperty("published_at") val publishedAt: OffsetDateTime?,
)

data class BotTurnInput(
	val body: String,
	@JsonProperty("idempotency_key") val idempotencyKey: String? = null,
	/** `chat`, `draft_work`, or `propose_approval`. */
	val mode: String = "chat",
	@JsonProperty("draft_title") val draftTitle: String? = null,
	@JsonProperty("tool_output") val toolOutput: String? = null,
)

data class BotTurnResponse(
	val deduplicated: Boolean,
	val execution: DurableExecutionView,
	val session: BotSessionView,
	@JsonProperty("user_message") val userMessage: ChatMessageView?,
	@JsonProperty("bot_message") val botMessage: ChatMessageView?,
	@JsonProperty("visible_context_counts") val visibleContextCounts: Map<String, Int>,
)

data class BotApprovalDecisionResponse(
	@JsonProperty("approval_id") val approvalId: String,
	val decision: String,
	val execution: DurableExecutionView,
	@JsonProperty("confirmation_message") val confirmationMessage: ChatMessageView?,
)
