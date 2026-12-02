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
import org.springframework.dao.DuplicateKeyException
import org.springframework.jdbc.core.simple.JdbcClient
import org.springframework.stereotype.Service
import org.springframework.transaction.annotation.Transactional
import tools.jackson.core.type.TypeReference
import tools.jackson.databind.ObjectMapper
import java.io.IOException
import java.net.URI
import java.net.URLEncoder
import java.net.http.HttpClient
import java.net.http.HttpRequest
import java.net.http.HttpResponse
import java.nio.charset.StandardCharsets
import java.time.Duration
import java.time.OffsetDateTime

/**
 * Lightweight web search gateway (V18, DEC-0247):
 * - Supports V1.0 HTTP providers (`ddgs`, `tavily`, `exa`) with strict public-egress [SsrfGuard]
 *   (all private, loopback, link-local, cloud-metadata IPs and HTTP 3xx redirects are unconditionally blocked).
 * - Provider registration/toggling is org owner (`ACT-OWN`) only; active members can search.
 */
@Service
class SearchGatewayService(
	private val jdbc: JdbcClient,
	private val json: ObjectMapper,
	private val ssrf: SsrfGuard,
	private val vault: VaultService,
	private val facts: PermissionFacts,
	private val permissions: Permissions,
	private val sessions: SessionService,
) {
	companion object {
		private val CAPABILITIES = setOf("web_search", "web_extract")
		private val PROVIDERS = setOf("ddgs", "tavily", "exa", "perplexity", "brave", "searxng", "firecrawl")
		private val FORBIDDEN_SETUP_TOKEN = Regex("(?i)(sk-ant-oat[0-9]{2}-|setup[_-]?token)")
		private const val TIMEOUT_SECONDS = 15L
		private const val MAX_ATTEMPTS = 2
	}

	private val http: HttpClient = HttpClient.newBuilder()
		.followRedirects(HttpClient.Redirect.NEVER)
		.connectTimeout(Duration.ofSeconds(8))
		.build()
	private val mapType = object : TypeReference<Map<String, Any?>>() {}

	fun listProviders(actorId: String): SearchProviderListView {
		val actor = facts.person(actorId)
		val orgId = requireOrg(actor)
		val isOwner = PermissionRules.check(actor, Act.GATEWAY_MANAGE, orgTarget(orgId)).allowed
		val items = jdbc.sql(
			"""
			select id, org_id, name, capability, provider_kind, base_url, priority, vault_item_id, enabled, created_by_user_id, created_at, updated_at
			  from search_providers where org_id = :org order by enabled desc, priority asc, id asc
			""".trimIndent(),
		).param("org", orgId).query(::mapProvider).list()
		return SearchProviderListView(canManageGateway = isOwner, items = items)
	}

	@Transactional(noRollbackFor = [ForbiddenException::class])
	fun createProvider(actorId: String, input: CreateSearchProviderInput): SearchProviderView {
		val actor = facts.person(actorId)
		val orgId = requireOrg(actor)
		permissions.require(actor, Act.GATEWAY_MANAGE, orgTarget(orgId))

		val name = input.name.trim()
		if (name.length !in 1..120) throw BadRequestException("name은 1자 이상 120자 이하여야 한다")
		val cap = input.capability.trim().lowercase().ifEmpty { "web_search" }
		if (cap !in CAPABILITIES) throw BadRequestException("capability는 web_search 또는 web_extract여야 한다")
		val kind = input.providerKind.trim().lowercase()
		if (kind !in PROVIDERS) throw BadRequestException("지원하지 않는 search provider_kind다: $kind")
		if (input.priority !in 1..10000) throw BadRequestException("priority는 1..10000 범위여야 한다")
		val baseUrl = ssrf.parseBaseUrl(input.baseUrl).toString().trimEnd('/')
		if (FORBIDDEN_SETUP_TOKEN.containsMatchIn(name) || FORBIDDEN_SETUP_TOKEN.containsMatchIn(baseUrl)) {
			throw BadRequestException("개인 구독 setup-token은 검색 공급자 설정에 넣을 수 없다(DEC-0076)")
		}
		val vaultItemId = input.vaultItemId?.trim()?.ifEmpty { null }
		if (vaultItemId != null) {
			val row = jdbc.sql("select scope, status from vault_items where id = :id and org_id = :org")
				.param("id", vaultItemId).param("org", orgId)
				.query { rs, _ -> rs.getString(1) to rs.getString(2) }
				.optional().orElse(null) ?: throw NotFoundException("no vault item $vaultItemId")
			if (row.first != "org") throw ForbiddenException("검색 공급자에는 조직(org) 금고 항목만 연결할 수 있다")
			if (row.second != "active") throw ConflictException("사용 중(active)인 금고 항목만 연결할 수 있다")
		}
		val id = Ids.searchProvider()
		try {
			jdbc.sql(
				"""
				insert into search_providers (id, org_id, name, capability, provider_kind, base_url, priority, vault_item_id, enabled, created_by_user_id)
				values (:id, :org, :name, :cap, :kind, :url, :prio, :vault, true, :actor)
				""".trimIndent(),
			)
				.param("id", id).param("org", orgId).param("name", name).param("cap", cap)
				.param("kind", kind).param("url", baseUrl).param("prio", input.priority)
				.param("vault", vaultItemId).param("actor", actorId).update()
		} catch (e: DuplicateKeyException) {
			throw ConflictException("검색 공급자 이름 '$name'이 이미 등록되어 있다")
		}
		sessions.audit(
			"person", actorId, "gateway.search_provider.created", "spr", id,
			mapOf("provider_kind" to kind, "capability" to cap, "priority" to input.priority),
		)
		return loadProvider(id) ?: throw NotFoundException("no search provider $id")
	}

	@Transactional(noRollbackFor = [ForbiddenException::class])
	fun setProviderEnabled(actorId: String, id: String, enabled: Boolean): SearchProviderView {
		val actor = facts.person(actorId)
		val row = loadProvider(id) ?: throw NotFoundException("no search provider $id")
		permissions.require(actor, Act.GATEWAY_MANAGE, orgTarget(row.orgId))
		jdbc.sql("update search_providers set enabled = :en, updated_at = now() where id = :id")
			.param("en", enabled).param("id", id).update()
		sessions.audit("person", actorId, if (enabled) "gateway.search_provider.enabled" else "gateway.search_provider.disabled", "spr", id, mapOf())
		return loadProvider(id) ?: throw NotFoundException("no search provider $id")
	}

	/** Executes a web search query through the selected or highest-priority enabled provider with strict SSRF protection. */
	fun search(actorId: String, query: String, providerId: String? = null, maxResults: Int = 5): SearchResponseView {
		val actor = facts.person(actorId)
		val orgId = requireOrg(actor)
		val cleanQuery = query.trim()
		if (cleanQuery.length !in 1..500) throw BadRequestException("검색어(query)는 1자 이상 500자 이하여야 한다")
		val limit = maxResults.coerceIn(1, 20)
		val provider = if (!providerId.isNullOrBlank()) {
			val p = loadProvider(providerId.trim()) ?: throw NotFoundException("no search provider $providerId")
			if (p.orgId != orgId) throw NotFoundException("no search provider $providerId")
			if (!p.enabled) throw ConflictException("비활성화된 검색 공급자다: ${p.name}")
			p
		} else {
			jdbc.sql(
				"""
				select id, org_id, name, capability, provider_kind, base_url, priority, vault_item_id, enabled, created_by_user_id, created_at, updated_at
				  from search_providers where org_id = :org and enabled = true order by priority asc, id asc limit 1
				""".trimIndent(),
			).param("org", orgId).query(::mapProvider).optional().orElse(null)
				?: throw NotFoundException("활성화된 검색 공급자가 없다")
		}
		val apiKey = provider.vaultItemId?.let { vault.resolveActiveSecretForScope(orgId, "org", null, it) }
		val hits = executeSearch(provider, cleanQuery, limit, apiKey)
		return SearchResponseView(provider.id, provider.providerKind, cleanQuery, hits)
	}

	private fun executeSearch(provider: SearchProviderView, query: String, maxResults: Int, apiKey: String?): List<SearchResultHit> {
		val (uri, bodyJson) = when (provider.providerKind) {
			"ddgs" -> {
				val q = URLEncoder.encode(query, StandardCharsets.UTF_8)
				val sep = if ('?' in provider.baseUrl) "&" else "?"
				URI.create("${provider.baseUrl}${sep}q=$q&format=json&no_redirect=1") to null
			}
			"tavily" -> {
				val url = if (provider.baseUrl.endsWith("/search")) provider.baseUrl else "${provider.baseUrl}/search"
				val payload = linkedMapOf<String, Any?>("query" to query, "max_results" to maxResults)
				if (apiKey != null) payload["api_key"] = apiKey
				URI.create(url) to json.writeValueAsString(payload)
			}
			"exa" -> {
				val url = if (provider.baseUrl.endsWith("/search")) provider.baseUrl else "${provider.baseUrl}/search"
				URI.create(url) to json.writeValueAsString(mapOf("query" to query, "numResults" to maxResults))
			}
			else -> {
				val url = if (provider.baseUrl.endsWith("/search")) provider.baseUrl else "${provider.baseUrl}/search"
				URI.create(url) to json.writeValueAsString(mapOf("query" to query, "max_results" to maxResults))
			}
		}
		var lastError: RuntimeException? = null
		for (attempt in 1..MAX_ATTEMPTS) {
			// Re-verify immediately before each attempt (public-egress only, no private/loopback/metadata).
			ssrf.verifyPublicEgress(uri)
			val builder = HttpRequest.newBuilder(uri).timeout(Duration.ofSeconds(TIMEOUT_SECONDS))
			if (provider.providerKind == "exa" && apiKey != null) builder.header("x-api-key", apiKey)
			else if (provider.providerKind !in setOf("ddgs", "tavily") && apiKey != null) builder.header("Authorization", "Bearer $apiKey")
			val request = if (bodyJson == null) {
				builder.GET().build()
			} else {
				builder.header("Content-Type", "application/json").POST(HttpRequest.BodyPublishers.ofString(bodyJson)).build()
			}
			val response = try {
				http.send(request, HttpResponse.BodyHandlers.ofString())
			} catch (e: IOException) {
				lastError = BadGatewayException("웹 검색 공급자(${provider.providerKind})에 연결하지 못했다(${e.javaClass.simpleName})")
				if (attempt < MAX_ATTEMPTS) continue else throw lastError
			} catch (e: InterruptedException) {
				Thread.currentThread().interrupt()
				throw BadGatewayException("웹 검색 공급자(${provider.providerKind}) 호출이 중단됐다")
			}
			ssrf.rejectRedirectStatus(response.statusCode(), "웹 검색 공급자(${provider.providerKind})")
			if (response.statusCode() == 429 || response.statusCode() >= 500) {
				lastError = BadGatewayException("웹 검색 공급자(${provider.providerKind})가 HTTP ${response.statusCode()} 오류를 반환했다")
				if (attempt < MAX_ATTEMPTS) continue else throw lastError
			}
			if (response.statusCode() !in 200..299) {
				throw BadGatewayException("웹 검색 공급자(${provider.providerKind})가 HTTP ${response.statusCode()}로 거절했다")
			}
			return parseHits(provider.providerKind, response.body(), maxResults)
		}
		throw lastError ?: BadGatewayException("웹 검색 공급자(${provider.providerKind}) 호출에 실패했다")
	}

	private fun parseHits(kind: String, body: String, limit: Int): List<SearchResultHit> {
		val parsed = try {
			json.readValue(body, mapType)
		} catch (e: Exception) {
			throw BadGatewayException("웹 검색 공급자($kind) 응답을 JSON으로 해석하지 못했다")
		}
		val rawList = (parsed["results"] as? List<*>) ?: (parsed["RelatedTopics"] as? List<*>) ?: emptyList<Any?>()
		return rawList.mapNotNull { entry ->
			val m = entry as? Map<*, *> ?: return@mapNotNull null
			val title = (m["title"] as? String) ?: (m["Text"] as? String)?.take(120) ?: return@mapNotNull null
			val url = (m["url"] as? String) ?: (m["FirstURL"] as? String) ?: ""
			val snippet = (m["content"] as? String) ?: (m["text"] as? String) ?: (m["Text"] as? String) ?: ""
			SearchResultHit(title, url, snippet.take(400))
		}.take(limit)
	}

	private fun requireOrg(actor: Actor): String {
		if (!actor.member || actor.orgId == null) throw ForbiddenException(PermissionRules.NOT_MEMBER)
		return actor.orgId
	}

	private fun orgTarget(orgId: String): Target = Target("org", orgId, orgId, owner = facts.ownerOf(orgId))

	private fun loadProvider(id: String): SearchProviderView? =
		jdbc.sql(
			"""
			select id, org_id, name, capability, provider_kind, base_url, priority, vault_item_id, enabled, created_by_user_id, created_at, updated_at
			  from search_providers where id = :id
			""".trimIndent(),
		).param("id", id).query(::mapProvider).optional().orElse(null)

	private fun mapProvider(rs: java.sql.ResultSet, @Suppress("UNUSED_PARAMETER") rowNum: Int) = SearchProviderView(
		id = rs.getString(1), orgId = rs.getString(2), name = rs.getString(3), capability = rs.getString(4),
		providerKind = rs.getString(5), baseUrl = rs.getString(6), priority = rs.getInt(7),
		vaultItemId = rs.getString(8), enabled = rs.getBoolean(9), createdByUserId = rs.getString(10),
		createdAt = rs.getObject(11, OffsetDateTime::class.java), updatedAt = rs.getObject(12, OffsetDateTime::class.java),
	)
}
