package io.github.hanumoka.zmbaton.server.gateway

import io.github.hanumoka.zmbaton.server.BadGatewayException
import io.github.hanumoka.zmbaton.server.BadRequestException
import io.github.hanumoka.zmbaton.server.ConflictException
import io.github.hanumoka.zmbaton.server.ForbiddenException
import io.github.hanumoka.zmbaton.server.Ids
import io.github.hanumoka.zmbaton.server.NotFoundException
import io.github.hanumoka.zmbaton.server.SessionService
import io.github.hanumoka.zmbaton.server.permission.Act
import io.github.hanumoka.zmbaton.server.permission.Actor
import io.github.hanumoka.zmbaton.server.permission.PermissionFacts
import io.github.hanumoka.zmbaton.server.permission.PermissionRules
import io.github.hanumoka.zmbaton.server.permission.Permissions
import io.github.hanumoka.zmbaton.server.permission.Target
import io.github.hanumoka.zmbaton.server.vault.VaultService
import org.springframework.jdbc.core.simple.JdbcClient
import org.springframework.stereotype.Service
import org.springframework.transaction.annotation.Transactional
import tools.jackson.core.type.TypeReference
import tools.jackson.databind.ObjectMapper
import java.io.IOException
import java.net.URI
import java.net.http.HttpClient
import java.net.http.HttpRequest
import java.net.http.HttpResponse
import java.time.Duration
import java.time.Instant
import java.time.OffsetDateTime

/**
 * Built-in commercial & local LLM gateway (V18, DEC-0247):
 * - Separates local LLM execution paths:
 *   1. `private_cidr_allowlisted`: org owner (`ACT-OWN`) only, explicit non-metadata CIDR allowlist.
 *   2. `client_local`: metadata only; central server always refuses direct invocation (`400`).
 * - Enforces DEC-0076 (no personal subscription setup-token storage) and DEC-0077 (no automatic
 *   fallback between personal endpoints of the same provider).
 * - Never follows HTTP redirects (`Redirect.NEVER` + explicit 3xx refusal via [SsrfGuard]).
 * - Records every invocation's token and cost accounting in `llm_usage_events`.
 */
@Service
class LlmGatewayService(
	private val jdbc: JdbcClient,
	private val json: ObjectMapper,
	private val ssrf: SsrfGuard,
	private val vault: VaultService,
	private val facts: PermissionFacts,
	private val permissions: Permissions,
	private val sessions: SessionService,
) {
	companion object {
		private val SCOPES = setOf("org", "personal")
		private val PROVIDERS = setOf("openai", "anthropic", "google", "openrouter", "ollama", "vllm", "llama_cpp", "lm_studio")
		private val PATHS = setOf("server_egress", "private_cidr_allowlisted", "client_local")
		private val FORBIDDEN_SETUP_TOKEN = Regex("(?i)(sk-ant-oat[0-9]{2}-|setup[_-]?token)")
		private const val TIMEOUT_SECONDS = 30L
		private const val MAX_ATTEMPTS = 2
	}

	private val http: HttpClient = HttpClient.newBuilder()
		.followRedirects(HttpClient.Redirect.NEVER)
		.connectTimeout(Duration.ofSeconds(10))
		.build()
	private val mapType = object : TypeReference<Map<String, Any?>>() {}

	private data class EndpointRow(
		val id: String,
		val orgId: String,
		val scope: String,
		val ownerUserId: String?,
		val name: String,
		val providerKind: String,
		val executionPath: String,
		val baseUrl: String,
		val defaultModel: String,
		val vaultItemId: String?,
		val allowedCidrs: List<String>,
		val fallbackEndpointId: String?,
		val enabled: Boolean,
		val createdByUserId: String,
		val createdAt: OffsetDateTime,
		val updatedAt: OffsetDateTime,
	)

	fun listEndpoints(actorId: String): LlmEndpointListView {
		val actor = facts.person(actorId)
		val orgId = requireOrg(actor)
		val isOwner = PermissionRules.check(actor, Act.GATEWAY_MANAGE, orgTarget(orgId)).allowed
		val rows = jdbc.sql(
			"""
			$SELECT_ENDPOINT
			 where org_id = :org and (scope = 'org' or owner_user_id = :me)
			 order by enabled desc, updated_at desc, id desc
			""".trimIndent(),
		).param("org", orgId).param("me", actorId).query(::mapEndpoint).list()
		return LlmEndpointListView(
			canManageGateway = isOwner,
			items = rows.map { toView(it, actorId, isOwner) },
		)
	}

	fun listModels(actorId: String): OpenAiModelListResponse {
		val list = listEndpoints(actorId).items.filter { it.enabled }
		val cards = list.map { ep ->
			OpenAiModelCard(
				id = ep.defaultModel.ifBlank { ep.name },
				ownedBy = ep.providerKind,
				endpointId = ep.id,
				executionPath = ep.executionPath,
			)
		}
		return OpenAiModelListResponse(data = cards)
	}

	@Transactional(noRollbackFor = [ForbiddenException::class])
	fun createEndpoint(actorId: String, input: CreateLlmEndpointInput): LlmEndpointView {
		val actor = facts.person(actorId)
		val orgId = requireOrg(actor)
		val scope = input.scope.trim().lowercase()
		if (scope !in SCOPES) throw BadRequestException("scope는 org 또는 personal이어야 한다")
		val provider = input.providerKind.trim().lowercase()
		if (provider !in PROVIDERS) throw BadRequestException("지원하지 않는 provider_kind다: $provider")
		val path = input.executionPath.trim().lowercase()
		if (path !in PATHS) throw BadRequestException("지원하지 않는 execution_path다: $path")
		val name = input.name.trim()
		if (name.length !in 1..120) throw BadRequestException("name은 1자 이상 120자 이하여야 한다")
		val baseUrl = ssrf.parseBaseUrl(input.baseUrl).toString().trimEnd('/')
		val defaultModel = input.defaultModel.trim()
		if (defaultModel.length > 120) throw BadRequestException("default_model은 120자 이하여야 한다")
		rejectSetupTokenText(name, baseUrl, defaultModel)

		// Permissions before any DB write.
		val ownerUserId: String? = if (scope == "org") {
			permissions.require(actor, Act.GATEWAY_MANAGE, orgTarget(orgId))
			null
		} else {
			if (path == "private_cidr_allowlisted") {
				throw BadRequestException("private_cidr_allowlisted 경로는 조직 소유자(scope=org)만 등록할 수 있다. 개인 PC 로컬 LLM은 client_local을 사용한다")
			}
			actorId
		}

		val cleanCidrs = input.allowedCidrs.map { it.trim() }.filter { it.isNotEmpty() }
		if (path == "private_cidr_allowlisted") {
			SsrfGuard.parseAndValidateAllowlistedCidrs(cleanCidrs)
		} else if (cleanCidrs.isNotEmpty()) {
			throw BadRequestException("allowed_cidrs는 private_cidr_allowlisted 경로에서만 지정한다")
		}

		val vaultItemId = input.vaultItemId?.trim()?.ifEmpty { null }
		if (vaultItemId != null) {
			validateVaultBinding(orgId, scope, ownerUserId, vaultItemId)
		}
		val fallbackId = input.fallbackEndpointId?.trim()?.ifEmpty { null }
		if (fallbackId != null) {
			validateFallback(orgId, scope, ownerUserId, provider, fallbackId)
		}

		val id = Ids.llmEndpoint()
		jdbc.sql(
			"""
			insert into llm_endpoints (
				id, org_id, scope, owner_user_id, name, provider_kind, execution_path,
				base_url, default_model, vault_item_id, allowed_cidrs, fallback_endpoint_id, enabled, created_by_user_id
			) values (
				:id, :org, :scope, :owner, :name, :provider, :path,
				:url, :model, :vault, cast(:cidrs as text[]), :fallback, true, :actor
			)
			""".trimIndent(),
		)
			.param("id", id).param("org", orgId).param("scope", scope).param("owner", ownerUserId)
			.param("name", name).param("provider", provider).param("path", path)
			.param("url", baseUrl).param("model", defaultModel).param("vault", vaultItemId)
			.param("cidrs", toPgArray(cleanCidrs)).param("fallback", fallbackId).param("actor", actorId).update()

		sessions.audit(
			"person", actorId, "gateway.endpoint.created", "lep", id,
			mapOf("scope" to scope, "provider_kind" to provider, "execution_path" to path, "vault_item_id" to vaultItemId),
		)
		val created = loadEndpoint(id) ?: throw NotFoundException("no LLM endpoint $id")
		val isOwner = PermissionRules.check(actor, Act.GATEWAY_MANAGE, orgTarget(orgId)).allowed
		return toView(created, actorId, isOwner)
	}

	@Transactional(noRollbackFor = [ForbiddenException::class])
	fun setEndpointEnabled(actorId: String, id: String, enabled: Boolean): LlmEndpointView {
		val actor = facts.person(actorId)
		val row = loadEndpoint(id) ?: throw NotFoundException("no LLM endpoint $id")
		val target = permissions.llmEndpoint(id)
		if (row.scope == "personal") {
			permissions.see(actor, target)
		} else {
			permissions.require(actor, Act.GATEWAY_MANAGE, orgTarget(row.orgId))
		}
		jdbc.sql("update llm_endpoints set enabled = :en, updated_at = now() where id = :id")
			.param("en", enabled).param("id", id).update()
		sessions.audit("person", actorId, if (enabled) "gateway.endpoint.enabled" else "gateway.endpoint.disabled", "lep", id, mapOf())
		val updated = loadEndpoint(id) ?: throw NotFoundException("no LLM endpoint $id")
		val isOwner = PermissionRules.check(actor, Act.GATEWAY_MANAGE, orgTarget(updated.orgId)).allowed
		return toView(updated, actorId, isOwner)
	}

	/** OpenAI-compatible `/v1/chat/completions` execution with SSRF guard, vault key injection and usage accounting. */
	fun chatCompletions(actorId: String, actorKind: String, input: ChatCompletionInput): ChatCompletionResponse {
		val actor = facts.person(actorId)
		val orgId = requireOrg(actor)
		if (input.messages.isEmpty()) throw BadRequestException("messages가 비어 있다")
		val ep = resolveEndpointForInvoke(actor, orgId, input.endpointId, input.model)
		if (!ep.enabled) throw ConflictException("비활성화된 LLM 엔드포인트다: ${ep.name}")
		if (ep.executionPath == "client_local") {
			recordUsage(orgId, ep.id, actorKind, actorId, input.model.ifBlank { ep.defaultModel.ifBlank { ep.providerKind } }, 0, 0, 0L, "blocked")
			throw BadRequestException("개인 PC 로컬 LLM(client_local)은 중앙 서버에서 직접 호출할 수 없다(DEC-0247). 로컬 클라이언트에서 직접 호출한다")
		}
		val model = input.model.trim().ifBlank { ep.defaultModel.ifBlank { throw BadRequestException("model을 지정하거나 엔드포인트에 default_model을 설정한다") } }
		val apiKey = ep.vaultItemId?.let { vault.resolveActiveSecretForScope(orgId, ep.scope, ep.ownerUserId, it) }
		val requestUri = buildChatUri(ep)
		val result = try {
			dispatchChat(ep, requestUri, model, input, apiKey)
		} catch (e: ForbiddenException) {
			recordUsage(orgId, ep.id, actorKind, actorId, model, 0, 0, 0L, "blocked")
			throw e
		} catch (e: RuntimeException) {
			recordUsage(orgId, ep.id, actorKind, actorId, model, 0, 0, 0L, "error")
			throw e
		}
		val costMicros = estimateCostMicros(result.promptTokens, result.completionTokens)
		recordUsage(orgId, ep.id, actorKind, actorId, result.model, result.promptTokens, result.completionTokens, costMicros, "ok")
		return ChatCompletionResponse(
			id = "chatcmpl_${Ids.uuidV7()}",
			created = Instant.now().epochSecond,
			model = result.model,
			endpointId = ep.id,
			choices = listOf(ChatCompletionChoice(0, ChatMessage("assistant", result.content), result.finishReason)),
			usage = ChatCompletionUsage(result.promptTokens, result.completionTokens, result.promptTokens + result.completionTokens),
		)
	}

	fun usageSummary(actorId: String, limit: Int = 50): LlmUsageSummaryView {
		val actor = facts.person(actorId)
		val orgId = requireOrg(actor)
		val clamped = limit.coerceIn(1, 200)
		val events = jdbc.sql(
			"""
			select u.id, u.endpoint_id, u.actor_kind, u.actor_id, u.model,
			       u.prompt_tokens, u.completion_tokens, u.cost_usd_micros, u.status, u.created_at
			  from llm_usage_events u join llm_endpoints e on e.id = u.endpoint_id
			 where u.org_id = :org and (e.scope = 'org' or e.owner_user_id = :me)
			 order by u.created_at desc, u.id desc limit :lim
			""".trimIndent(),
		).param("org", orgId).param("me", actorId).param("lim", clamped).query { rs, _ ->
			LlmUsageEventView(
				rs.getString(1), rs.getString(2), rs.getString(3), rs.getString(4), rs.getString(5),
				rs.getInt(6), rs.getInt(7), rs.getLong(8), rs.getString(9), rs.getObject(10, OffsetDateTime::class.java),
			)
		}.list()
		data class Totals(val calls: Long, val prompt: Long, val completion: Long, val cost: Long)
		val totals = jdbc.sql(
			"""
			select count(*), coalesce(sum(u.prompt_tokens), 0), coalesce(sum(u.completion_tokens), 0), coalesce(sum(u.cost_usd_micros), 0)
			  from llm_usage_events u join llm_endpoints e on e.id = u.endpoint_id
			 where u.org_id = :org and (e.scope = 'org' or e.owner_user_id = :me)
			""".trimIndent(),
		).param("org", orgId).param("me", actorId).query { rs, _ ->
			Totals(rs.getLong(1), rs.getLong(2), rs.getLong(3), rs.getLong(4))
		}.single()
		return LlmUsageSummaryView(totals.calls, totals.prompt, totals.completion, totals.cost, events)
	}

	// ---------------------------------------------------------------- helpers

	private data class ProviderReply(val model: String, val content: String, val finishReason: String, val promptTokens: Int, val completionTokens: Int)

	private fun dispatchChat(ep: EndpointRow, uri: URI, model: String, input: ChatCompletionInput, apiKey: String?): ProviderReply {
		val isAnthropic = ep.providerKind == "anthropic"
		val payload = if (isAnthropic) buildAnthropicBody(model, input) else buildOpenAiBody(model, input)
		val bodyJson = json.writeValueAsString(payload)
		var lastError: RuntimeException? = null
		for (attempt in 1..MAX_ATTEMPTS) {
			verifyEgress(ep, uri)
			val builder = HttpRequest.newBuilder(uri)
				.timeout(Duration.ofSeconds(TIMEOUT_SECONDS))
				.header("Content-Type", "application/json")
			if (apiKey != null) {
				if (isAnthropic) {
					builder.header("x-api-key", apiKey).header("anthropic-version", "2023-06-01")
				} else {
					builder.header("Authorization", "Bearer $apiKey")
				}
			}
			val response = try {
				http.send(builder.POST(HttpRequest.BodyPublishers.ofString(bodyJson)).build(), HttpResponse.BodyHandlers.ofString())
			} catch (e: IOException) {
				lastError = BadGatewayException("LLM 공급자(${ep.providerKind})에 연결하지 못했다(${e.javaClass.simpleName})")
				if (attempt < MAX_ATTEMPTS) continue else throw lastError
			} catch (e: InterruptedException) {
				Thread.currentThread().interrupt()
				throw BadGatewayException("LLM 공급자(${ep.providerKind}) 호출이 중단됐다")
			}
			ssrf.rejectRedirectStatus(response.statusCode(), "LLM 공급자(${ep.providerKind})")
			if (response.statusCode() == 429 || response.statusCode() >= 500) {
				lastError = BadGatewayException("LLM 공급자(${ep.providerKind})가 HTTP ${response.statusCode()} 오류를 반환했다")
				if (attempt < MAX_ATTEMPTS) continue else throw lastError
			}
			if (response.statusCode() !in 200..299) {
				throw BadGatewayException("LLM 공급자(${ep.providerKind})가 HTTP ${response.statusCode()}로 요청을 거절했다")
			}
			return parseProviderReply(ep.providerKind, isAnthropic, model, response.body())
		}
		throw lastError ?: BadGatewayException("LLM 공급자(${ep.providerKind}) 호출에 실패했다")
	}

	private fun buildOpenAiBody(model: String, input: ChatCompletionInput): Map<String, Any?> = linkedMapOf<String, Any?>(
		"model" to model,
		"messages" to input.messages.map { mapOf("role" to it.role, "content" to it.content) },
	).apply {
		input.temperature?.let { put("temperature", it) }
		input.maxTokens?.let { put("max_tokens", it) }
	}

	private fun buildAnthropicBody(model: String, input: ChatCompletionInput): Map<String, Any?> {
		val systemText = input.messages.filter { it.role == "system" }.joinToString("\n") { it.content }.trim()
		val userMessages = input.messages.filter { it.role != "system" }.map { mapOf("role" to it.role, "content" to it.content) }
		return linkedMapOf<String, Any?>(
			"model" to model,
			"max_tokens" to (input.maxTokens ?: 1024),
			"messages" to userMessages.ifEmpty { listOf(mapOf("role" to "user", "content" to systemText)) },
		).apply {
			if (systemText.isNotEmpty() && userMessages.isNotEmpty()) put("system", systemText)
			input.temperature?.let { put("temperature", it) }
		}
	}

	private fun parseProviderReply(providerKind: String, isAnthropic: Boolean, requestedModel: String, body: String): ProviderReply {
		val parsed = try {
			json.readValue(body, mapType)
		} catch (e: Exception) {
			throw BadGatewayException("LLM 공급자($providerKind) 응답을 JSON으로 해석하지 못했다")
		}
		val respModel = (parsed["model"] as? String)?.ifBlank { null } ?: requestedModel
		val usage = parsed["usage"] as? Map<*, *> ?: emptyMap<String, Any?>()
		if (isAnthropic) {
			val text = (parsed["content"] as? List<*>).orEmpty()
				.mapNotNull { (it as? Map<*, *>)?.takeIf { b -> b["type"] == "text" }?.get("text") as? String }
				.joinToString("")
			val prompt = (usage["input_tokens"] as? Number)?.toInt() ?: 0
			val completion = (usage["output_tokens"] as? Number)?.toInt() ?: 0
			val finish = (parsed["stop_reason"] as? String) ?: "stop"
			return ProviderReply(respModel, text, finish, prompt, completion)
		}
		val firstChoice = (parsed["choices"] as? List<*>)?.firstOrNull() as? Map<*, *>
		val msg = firstChoice?.get("message") as? Map<*, *>
		val content = (msg?.get("content") as? String) ?: ""
		val finish = (firstChoice?.get("finish_reason") as? String) ?: "stop"
		val prompt = (usage["prompt_tokens"] as? Number)?.toInt() ?: 0
		val completion = (usage["completion_tokens"] as? Number)?.toInt() ?: 0
		return ProviderReply(respModel, content, finish, prompt, completion)
	}

	private fun buildChatUri(ep: EndpointRow): URI {
		val base = ep.baseUrl.trimEnd('/')
		val suffix = if (ep.providerKind == "anthropic") {
			if (base.endsWith("/v1/messages")) "" else if (base.endsWith("/v1")) "/messages" else "/v1/messages"
		} else {
			if (base.endsWith("/chat/completions")) "" else if (base.endsWith("/v1")) "/chat/completions" else "/v1/chat/completions"
		}
		return URI.create(base + suffix)
	}

	private fun verifyEgress(ep: EndpointRow, uri: URI) {
		when (ep.executionPath) {
			"server_egress" -> ssrf.verifyPublicEgress(uri)
			"private_cidr_allowlisted" -> ssrf.verifyPrivateAllowlistedEgress(uri, ep.allowedCidrs)
			else -> throw BadRequestException("지원하지 않는 execution_path다: ${ep.executionPath}")
		}
	}

	private fun resolveEndpointForInvoke(actor: Actor, orgId: String, endpointId: String?, model: String): EndpointRow {
		if (!endpointId.isNullOrBlank()) {
			val target = permissions.llmEndpoint(endpointId.trim())
			permissions.see(actor, target)
			return loadEndpoint(endpointId.trim()) ?: throw NotFoundException("no LLM endpoint $endpointId")
		}
		val modelTrim = model.trim()
		val candidates = jdbc.sql(
			"""
			$SELECT_ENDPOINT
			 where org_id = :org and enabled = true and (scope = 'org' or owner_user_id = :me)
			 order by case when default_model = :model then 0 else 1 end, updated_at desc, id desc
			""".trimIndent(),
		).param("org", orgId).param("me", actor.id).param("model", modelTrim).query(::mapEndpoint).list()
		return candidates.firstOrNull { it.defaultModel == modelTrim && modelTrim.isNotEmpty() }
			?: candidates.firstOrNull()
			?: throw NotFoundException("호출 가능한 활성 LLM 엔드포인트가 없다")
	}

	private fun validateVaultBinding(orgId: String, scope: String, ownerUserId: String?, vaultItemId: String) {
		data class Row(val scope: String, val ownerUserId: String?, val status: String)
		val row = jdbc.sql("select scope, owner_user_id, status from vault_items where id = :id and org_id = :org")
			.param("id", vaultItemId).param("org", orgId)
			.query { rs, _ -> Row(rs.getString(1), rs.getString(2), rs.getString(3)) }
			.optional().orElse(null) ?: throw NotFoundException("no vault item $vaultItemId")
		if (row.scope != scope || (scope == "personal" && row.ownerUserId != ownerUserId)) {
			throw ForbiddenException("연결하려는 금고 항목의 범위가 엔드포인트 범위($scope)와 맞지 않는다")
		}
		if (row.status != "active") {
			throw ConflictException("사용 중(active)인 금고 항목만 연결할 수 있다(현재 상태: ${row.status})")
		}
	}

	private fun validateFallback(orgId: String, scope: String, ownerUserId: String?, provider: String, fallbackId: String) {
		val fb = loadEndpoint(fallbackId) ?: throw NotFoundException("no fallback LLM endpoint $fallbackId")
		if (fb.orgId != orgId) throw NotFoundException("no fallback LLM endpoint $fallbackId")
		if (fb.scope == "personal" && fb.ownerUserId != ownerUserId) throw NotFoundException("no fallback LLM endpoint $fallbackId")
		// DEC-0077: never allow automatic fallback between personal endpoints of the same provider.
		if (scope == "personal" && fb.scope == "personal" && fb.providerKind == provider) {
			throw BadRequestException("같은 공급자($provider)의 개인 계정 간 자동 폴백은 금지된다(DEC-0077)")
		}
	}

	private fun recordUsage(orgId: String, endpointId: String, actorKind: String, actorId: String, model: String, prompt: Int, completion: Int, costMicros: Long, status: String) {
		jdbc.sql(
			"""
			insert into llm_usage_events (id, org_id, endpoint_id, actor_kind, actor_id, model, prompt_tokens, completion_tokens, cost_usd_micros, status)
			values (:id, :org, :ep, :kind, :actor, :model, :pt, :ct, :cost, :status)
			""".trimIndent(),
		)
			.param("id", Ids.llmUsageEvent()).param("org", orgId).param("ep", endpointId)
			.param("kind", actorKind).param("actor", actorId).param("model", model.take(120))
			.param("pt", prompt.coerceAtLeast(0)).param("ct", completion.coerceAtLeast(0))
			.param("cost", costMicros.coerceAtLeast(0L)).param("status", status).update()
	}

	private fun estimateCostMicros(promptTokens: Int, completionTokens: Int): Long =
		(promptTokens.toLong() * 2L + completionTokens.toLong() * 6L)

	private fun rejectSetupTokenText(vararg fields: String) {
		if (fields.any { FORBIDDEN_SETUP_TOKEN.containsMatchIn(it) }) {
			throw BadRequestException("개인 구독 setup-token은 게이트웨이 설정에 넣을 수 없다(DEC-0076)")
		}
	}

	private fun requireOrg(actor: Actor): String {
		if (!actor.member || actor.orgId == null) throw ForbiddenException(PermissionRules.NOT_MEMBER)
		return actor.orgId
	}

	private fun orgTarget(orgId: String): Target = Target("org", orgId, orgId, owner = facts.ownerOf(orgId))

	private fun toPgArray(items: List<String>): String =
		"{" + items.joinToString(",") { "\"" + it.replace("\\", "\\\\").replace("\"", "\\\"") + "\"" } + "}"

	private fun loadEndpoint(id: String): EndpointRow? =
		jdbc.sql("$SELECT_ENDPOINT where id = :id").param("id", id).query(::mapEndpoint).optional().orElse(null)

	private fun mapEndpoint(rs: java.sql.ResultSet, @Suppress("UNUSED_PARAMETER") rowNum: Int): EndpointRow {
		@Suppress("UNCHECKED_CAST")
		val cidrs = (rs.getArray(11).array as Array<String>).toList()
		return EndpointRow(
			id = rs.getString(1), orgId = rs.getString(2), scope = rs.getString(3), ownerUserId = rs.getString(4),
			name = rs.getString(5), providerKind = rs.getString(6), executionPath = rs.getString(7),
			baseUrl = rs.getString(8), defaultModel = rs.getString(9), vaultItemId = rs.getString(10),
			allowedCidrs = cidrs, fallbackEndpointId = rs.getString(12), enabled = rs.getBoolean(13),
			createdByUserId = rs.getString(14), createdAt = rs.getObject(15, OffsetDateTime::class.java),
			updatedAt = rs.getObject(16, OffsetDateTime::class.java),
		)
	}

	private fun toView(row: EndpointRow, actorId: String, isOwner: Boolean) = LlmEndpointView(
		id = row.id, orgId = row.orgId, scope = row.scope, ownerUserId = row.ownerUserId, name = row.name,
		providerKind = row.providerKind, executionPath = row.executionPath, baseUrl = row.baseUrl,
		defaultModel = row.defaultModel, vaultItemId = row.vaultItemId, allowedCidrs = row.allowedCidrs,
		fallbackEndpointId = row.fallbackEndpointId, enabled = row.enabled, createdByUserId = row.createdByUserId,
		createdAt = row.createdAt, updatedAt = row.updatedAt,
		canManage = if (row.scope == "personal") row.ownerUserId == actorId else isOwner,
	)
}

private const val SELECT_ENDPOINT = """
select id, org_id, scope, owner_user_id, name, provider_kind, execution_path, base_url,
       default_model, vault_item_id, allowed_cidrs, fallback_endpoint_id, enabled, created_by_user_id, created_at, updated_at
  from llm_endpoints
"""
