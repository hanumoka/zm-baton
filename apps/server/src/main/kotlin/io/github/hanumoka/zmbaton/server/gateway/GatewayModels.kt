package io.github.hanumoka.zmbaton.server.gateway

import com.fasterxml.jackson.annotation.JsonProperty
import java.time.OffsetDateTime

data class LlmEndpointView(
	val id: String,
	@JsonProperty("org_id") val orgId: String,
	val scope: String,
	@JsonProperty("owner_user_id") val ownerUserId: String?,
	val name: String,
	@JsonProperty("provider_kind") val providerKind: String,
	@JsonProperty("execution_path") val executionPath: String,
	@JsonProperty("base_url") val baseUrl: String,
	@JsonProperty("default_model") val defaultModel: String,
	@JsonProperty("vault_item_id") val vaultItemId: String?,
	@JsonProperty("allowed_cidrs") val allowedCidrs: List<String>,
	@JsonProperty("fallback_endpoint_id") val fallbackEndpointId: String?,
	val enabled: Boolean,
	@JsonProperty("created_by_user_id") val createdByUserId: String,
	@JsonProperty("created_at") val createdAt: OffsetDateTime,
	@JsonProperty("updated_at") val updatedAt: OffsetDateTime,
	@JsonProperty("can_manage") val canManage: Boolean,
)

data class LlmEndpointListView(
	@JsonProperty("can_manage_gateway") val canManageGateway: Boolean,
	val items: List<LlmEndpointView>,
)

data class LlmUsageEventView(
	val id: String,
	@JsonProperty("endpoint_id") val endpointId: String,
	@JsonProperty("actor_kind") val actorKind: String,
	@JsonProperty("actor_id") val actorId: String,
	val model: String,
	@JsonProperty("prompt_tokens") val promptTokens: Int,
	@JsonProperty("completion_tokens") val completionTokens: Int,
	@JsonProperty("cost_usd_micros") val costUsdMicros: Long,
	val status: String,
	@JsonProperty("created_at") val createdAt: OffsetDateTime,
)

data class LlmUsageSummaryView(
	@JsonProperty("total_calls") val totalCalls: Long,
	@JsonProperty("total_prompt_tokens") val totalPromptTokens: Long,
	@JsonProperty("total_completion_tokens") val totalCompletionTokens: Long,
	@JsonProperty("total_cost_usd_micros") val totalCostUsdMicros: Long,
	val events: List<LlmUsageEventView>,
)

data class SearchProviderView(
	val id: String,
	@JsonProperty("org_id") val orgId: String,
	val name: String,
	val capability: String,
	@JsonProperty("provider_kind") val providerKind: String,
	@JsonProperty("base_url") val baseUrl: String,
	val priority: Int,
	@JsonProperty("vault_item_id") val vaultItemId: String?,
	val enabled: Boolean,
	@JsonProperty("created_by_user_id") val createdByUserId: String,
	@JsonProperty("created_at") val createdAt: OffsetDateTime,
	@JsonProperty("updated_at") val updatedAt: OffsetDateTime,
)

data class SearchProviderListView(
	@JsonProperty("can_manage_gateway") val canManageGateway: Boolean,
	val items: List<SearchProviderView>,
)

data class CreateLlmEndpointInput(
	val scope: String = "org",
	val name: String,
	val providerKind: String,
	val executionPath: String = "server_egress",
	val baseUrl: String,
	val defaultModel: String = "",
	val vaultItemId: String? = null,
	val allowedCidrs: List<String> = emptyList(),
	val fallbackEndpointId: String? = null,
)

data class CreateSearchProviderInput(
	val name: String,
	val capability: String = "web_search",
	val providerKind: String,
	val baseUrl: String,
	val priority: Int = 100,
	val vaultItemId: String? = null,
)

/** OpenAI-compatible chat message (`POST /v1/chat/completions`). */
data class ChatMessage(
	val role: String = "user",
	val content: String = "",
)

data class ChatCompletionInput(
	val model: String = "",
	@JsonProperty("endpoint_id") val endpointId: String? = null,
	val messages: List<ChatMessage> = emptyList(),
	val temperature: Double? = null,
	@JsonProperty("max_tokens") val maxTokens: Int? = null,
)

data class ChatCompletionChoice(
	val index: Int,
	val message: ChatMessage,
	@JsonProperty("finish_reason") val finishReason: String,
)

data class ChatCompletionUsage(
	@JsonProperty("prompt_tokens") val promptTokens: Int,
	@JsonProperty("completion_tokens") val completionTokens: Int,
	@JsonProperty("total_tokens") val totalTokens: Int,
)

data class ChatCompletionResponse(
	val id: String,
	val `object`: String = "chat.completion",
	val created: Long,
	val model: String,
	@JsonProperty("endpoint_id") val endpointId: String,
	val choices: List<ChatCompletionChoice>,
	val usage: ChatCompletionUsage,
)

data class OpenAiModelCard(
	val id: String,
	val `object`: String = "model",
	@JsonProperty("owned_by") val ownedBy: String,
	@JsonProperty("endpoint_id") val endpointId: String,
	@JsonProperty("execution_path") val executionPath: String,
)

data class OpenAiModelListResponse(
	val `object`: String = "list",
	val data: List<OpenAiModelCard>,
)

data class SearchResultHit(
	val title: String,
	val url: String,
	val snippet: String,
)

data class SearchResponseView(
	@JsonProperty("provider_id") val providerId: String,
	@JsonProperty("provider_kind") val providerKind: String,
	val query: String,
	val results: List<SearchResultHit>,
)
