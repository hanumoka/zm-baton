package io.github.hanumoka.zmbaton.server.gateway

import com.fasterxml.jackson.annotation.JsonProperty
import io.github.hanumoka.zmbaton.server.auth.Access
import io.github.hanumoka.zmbaton.server.auth.AccessKind
import io.github.hanumoka.zmbaton.server.permission.Permissions
import org.springframework.http.HttpHeaders
import org.springframework.http.HttpStatus
import org.springframework.web.bind.annotation.GetMapping
import org.springframework.web.bind.annotation.PathVariable
import org.springframework.web.bind.annotation.PostMapping
import org.springframework.web.bind.annotation.RequestBody
import org.springframework.web.bind.annotation.RequestHeader
import org.springframework.web.bind.annotation.RequestParam
import org.springframework.web.bind.annotation.ResponseStatus
import org.springframework.web.bind.annotation.RestController

data class CreateLlmEndpointRequest(
	val scope: String = "org",
	val name: String = "",
	@JsonProperty("provider_kind") val providerKind: String = "openai",
	@JsonProperty("execution_path") val executionPath: String = "server_egress",
	@JsonProperty("base_url") val baseUrl: String = "",
	@JsonProperty("default_model") val defaultModel: String = "",
	@JsonProperty("vault_item_id") val vaultItemId: String? = null,
	@JsonProperty("allowed_cidrs") val allowedCidrs: List<String> = emptyList(),
	@JsonProperty("fallback_endpoint_id") val fallbackEndpointId: String? = null,
)

data class ToggleEnabledRequest(val enabled: Boolean = true)

data class CreateSearchProviderRequest(
	val name: String = "",
	val capability: String = "web_search",
	@JsonProperty("provider_kind") val providerKind: String = "ddgs",
	@JsonProperty("base_url") val baseUrl: String = "",
	val priority: Int = 100,
	@JsonProperty("vault_item_id") val vaultItemId: String? = null,
)

data class WebSearchRequest(
	val query: String = "",
	@JsonProperty("provider_id") val providerId: String? = null,
	@JsonProperty("max_results") val maxResults: Int = 5,
)

/**
 * OpenAI-compatible gateway endpoints (`/v1/models`, `/v1/chat/completions`) and
 * management/search REST endpoints (`/api/gateway/...`, DEC-0247).
 */
@RestController
class OpenAiCompatController(
	private val llm: LlmGatewayService,
	private val search: SearchGatewayService,
	private val permissions: Permissions,
) {
	@GetMapping("/v1/models")
	@Access(AccessKind.PERSON)
	fun models(@RequestHeader(HttpHeaders.AUTHORIZATION, required = false) authorization: String?): OpenAiModelListResponse {
		val actor = permissions.person(authorization, "LLM 모델 목록 보기")
		return llm.listModels(actor.id)
	}

	@PostMapping("/v1/chat/completions")
	@Access(AccessKind.PERSON)
	fun chatCompletions(
		@RequestHeader(HttpHeaders.AUTHORIZATION, required = false) authorization: String?,
		@RequestBody body: ChatCompletionInput,
	): ChatCompletionResponse {
		val actor = permissions.person(authorization, "LLM 게이트웨이 호출")
		return llm.chatCompletions(actor.id, "person", body)
	}

	@GetMapping("/api/gateway/endpoints")
	@Access(AccessKind.PERSON)
	fun listEndpoints(@RequestHeader(HttpHeaders.AUTHORIZATION, required = false) authorization: String?): LlmEndpointListView {
		val actor = permissions.person(authorization, "LLM 엔드포인트 목록 보기")
		return llm.listEndpoints(actor.id)
	}

	@PostMapping("/api/gateway/endpoints")
	@ResponseStatus(HttpStatus.CREATED)
	@Access(AccessKind.PERSON)
	fun createEndpoint(
		@RequestHeader(HttpHeaders.AUTHORIZATION, required = false) authorization: String?,
		@RequestBody body: CreateLlmEndpointRequest,
	): LlmEndpointView {
		val actor = permissions.person(authorization, "LLM 엔드포인트 등록")
		return llm.createEndpoint(
			actor.id,
			CreateLlmEndpointInput(
				scope = body.scope,
				name = body.name,
				providerKind = body.providerKind,
				executionPath = body.executionPath,
				baseUrl = body.baseUrl,
				defaultModel = body.defaultModel,
				vaultItemId = body.vaultItemId,
				allowedCidrs = body.allowedCidrs,
				fallbackEndpointId = body.fallbackEndpointId,
			),
		)
	}

	@PostMapping("/api/gateway/endpoints/{id}/toggle")
	@Access(AccessKind.PERSON)
	fun toggleEndpoint(
		@RequestHeader(HttpHeaders.AUTHORIZATION, required = false) authorization: String?,
		@PathVariable id: String,
		@RequestBody body: ToggleEnabledRequest,
	): LlmEndpointView {
		val actor = permissions.person(authorization, "LLM 엔드포인트 상태 변경")
		return llm.setEndpointEnabled(actor.id, id, body.enabled)
	}

	@GetMapping("/api/gateway/usage")
	@Access(AccessKind.PERSON)
	fun usage(
		@RequestHeader(HttpHeaders.AUTHORIZATION, required = false) authorization: String?,
		@RequestParam(defaultValue = "50") limit: Int,
	): LlmUsageSummaryView {
		val actor = permissions.person(authorization, "LLM 사용량 조회")
		return llm.usageSummary(actor.id, limit)
	}

	@GetMapping("/api/gateway/search-providers")
	@Access(AccessKind.PERSON)
	fun listSearchProviders(@RequestHeader(HttpHeaders.AUTHORIZATION, required = false) authorization: String?): SearchProviderListView {
		val actor = permissions.person(authorization, "웹 검색 공급자 목록 보기")
		return search.listProviders(actor.id)
	}

	@PostMapping("/api/gateway/search-providers")
	@ResponseStatus(HttpStatus.CREATED)
	@Access(AccessKind.PERSON)
	fun createSearchProvider(
		@RequestHeader(HttpHeaders.AUTHORIZATION, required = false) authorization: String?,
		@RequestBody body: CreateSearchProviderRequest,
	): SearchProviderView {
		val actor = permissions.person(authorization, "웹 검색 공급자 등록")
		return search.createProvider(
			actor.id,
			CreateSearchProviderInput(
				name = body.name,
				capability = body.capability,
				providerKind = body.providerKind,
				baseUrl = body.baseUrl,
				priority = body.priority,
				vaultItemId = body.vaultItemId,
			),
		)
	}

	@PostMapping("/api/gateway/search-providers/{id}/toggle")
	@Access(AccessKind.PERSON)
	fun toggleSearchProvider(
		@RequestHeader(HttpHeaders.AUTHORIZATION, required = false) authorization: String?,
		@PathVariable id: String,
		@RequestBody body: ToggleEnabledRequest,
	): SearchProviderView {
		val actor = permissions.person(authorization, "웹 검색 공급자 상태 변경")
		return search.setProviderEnabled(actor.id, id, body.enabled)
	}

	@PostMapping("/api/gateway/search")
	@Access(AccessKind.PERSON)
	fun webSearch(
		@RequestHeader(HttpHeaders.AUTHORIZATION, required = false) authorization: String?,
		@RequestBody body: WebSearchRequest,
	): SearchResponseView {
		val actor = permissions.person(authorization, "웹 검색 실행")
		return search.search(actor.id, body.query, body.providerId, body.maxResults)
	}
}
