package io.github.hanumoka.zmbaton.server

import com.sun.net.httpserver.HttpServer
import io.github.hanumoka.zmbaton.server.auth.LoginService
import io.github.hanumoka.zmbaton.server.auth.LoginThrottle
import io.github.hanumoka.zmbaton.server.gateway.CidrBlock
import io.github.hanumoka.zmbaton.server.gateway.GatewayDnsResolver
import io.github.hanumoka.zmbaton.server.gateway.SsrfGuard
import org.junit.jupiter.api.BeforeEach
import org.junit.jupiter.api.Test
import org.springframework.beans.factory.annotation.Autowired
import org.springframework.boot.test.context.SpringBootTest
import org.springframework.context.annotation.Import
import org.springframework.core.env.Environment
import org.springframework.jdbc.core.simple.JdbcClient
import tools.jackson.databind.ObjectMapper
import java.net.InetAddress
import java.net.InetSocketAddress
import java.net.URI
import java.nio.charset.StandardCharsets
import java.util.UUID
import java.util.concurrent.atomic.AtomicReference
import kotlin.test.assertContains
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse
import kotlin.test.assertTrue

/** Unit tests for SSRF guard, CIDR parsing and public vs private-allowlisted separation (DEC-0247). */
class SsrfGuardTests {

	private fun guardWith(vararg ips: String) = SsrfGuard(GatewayDnsResolver { ips.map { InetAddress.getByName(it) } })

	@Test
	fun `public egress blocks loopback, private, link-local metadata and mixed DNS responses`() {
		for (ip in listOf("127.0.0.1", "::1", "10.0.0.1", "172.16.5.4", "192.168.1.10", "169.254.169.254", "fe80::1", "0.0.0.0", "100.64.0.1")) {
			assertFailsWith<ForbiddenException>("$ip must be blocked") {
				guardWith(ip).verifyPublicEgress(URI.create("https://api.example.com/v1/chat/completions"))
			}
		}
		// Mixed DNS (one public + one private) must still fail closed.
		assertFailsWith<ForbiddenException> {
			guardWith("93.184.216.34", "169.254.169.254").verifyPublicEgress(URI.create("https://api.example.com/search"))
		}
		// Clean public IP passes.
		val ok = guardWith("93.184.216.34").verifyPublicEgress(URI.create("https://api.example.com/v1/chat/completions"))
		assertEquals(1, ok.resolvedAddresses.size)
	}

	@Test
	fun `private CIDR allowlist permits only explicit non-metadata CIDRs and rejects redirects`() {
		val g = guardWith("10.20.30.40")
		assertEquals(1, g.verifyPrivateAllowlistedEgress(URI.create("http://ollama.internal:11434"), listOf("10.20.30.0/24")).resolvedAddresses.size)
		assertFailsWith<ForbiddenException> {
			g.verifyPrivateAllowlistedEgress(URI.create("http://ollama.internal:11434"), listOf("192.168.1.0/24"))
		}
		// Cloud metadata / link-local can never be allowlisted even by the owner (including partial sub-ranges).
		for (badCidr in listOf("169.254.169.254/32", "169.254.0.0/24", "fe80::2/128")) {
			assertFailsWith<BadRequestException>("$badCidr must be rejected") {
				SsrfGuard.parseAndValidateAllowlistedCidrs(listOf(badCidr))
			}
		}
		assertFailsWith<BadRequestException> {
			CidrBlock.parse("0.0.0.0/0")
		}
		// Redirect status codes 301/302/307/308 are always rejected.
		for (code in listOf(301, 302, 307, 308)) {
			assertFailsWith<ForbiddenException> { g.rejectRedirectStatus(code, "upstream") }
		}
	}
}

/**
 * End-to-end HTTP tests for Slice 2 LLM & lightweight search gateway (V18, DEC-0247, DEC-0076, DEC-0077):
 * - OpenAI-compatible `/v1/chat/completions` & `/v1/models` with auth enforcement on `/v1/...`
 * - Vault key injection (OpenAI Bearer & Anthropic x-api-key), `llm_usage_events` accounting, no secret leak on errors
 * - Local LLM 2-path separation (`private_cidr_allowlisted` vs `client_local` refused by central server)
 * - 302 redirect & loopback/metadata SSRF blocking in LLM and search gateways
 * - `DEC-0076` setup-token rejection and `DEC-0077` same-provider personal fallback rejection
 */
@Import(TestcontainersConfiguration::class)
@SpringBootTest(
	webEnvironment = SpringBootTest.WebEnvironment.RANDOM_PORT,
	properties = ["zm-baton.auth.mode=required", "zm-baton.auth.bcrypt-strength=4"],
)
class LlmGatewayTests @Autowired constructor(
	env: Environment,
	private val json: ObjectMapper,
	private val jdbc: JdbcClient,
	private val logins: LoginService,
	private val throttle: LoginThrottle,
) {
	private val base = "http://localhost:" + env.getRequiredProperty("local.server.port")

	@BeforeEach
	fun clearThrottle() {
		throttle.succeeded(listOf("setup:127.0.0.1", "setup:0:0:0:0:0:0:0:1", "setup:::1"))
	}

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
			"""{"setup_token":"$code","login":"gw_${UUID.randomUUID().toString().replace("-", "").take(10)}","password":"synthetic-gw-pass-1"}""",
			signedIn = false,
		)
		assertEquals(200, res.status, res.body)
		client.takeCookie(res)
		client.csrf = client.obj(res.body)["csrf_token"] as String
		return id to client
	}

	private fun withMockServer(block: (port: Int, server: HttpServer) -> Unit) {
		val server = HttpServer.create(InetSocketAddress("127.0.0.1", 0), 0)
		try {
			block(server.address.port, server)
		} finally {
			server.stop(0)
		}
	}

	@Test
	fun `OpenAI and Anthropic mock routes inject vault keys, log usage, block 302 redirects and hide secrets on error`() {
		val owner = ownerSession()
		val openAiKey = "synthetic-openai-key-${UUID.randomUUID()}"
		val anthropicKey = "synthetic-anthropic-key-${UUID.randomUUID()}"
		val vOpenAi = owner.obj(
			owner.call("POST", "/api/vault/items", """{"scope":"org","name":"GW OpenAI","secret_ref":"gw.openai.${UUID.randomUUID().toString().take(8)}","secret_value":"$openAiKey"}""").second,
		)["id"] as String
		val vAnthropic = owner.obj(
			owner.call("POST", "/api/vault/items", """{"scope":"org","name":"GW Anthropic","secret_ref":"gw.anth.${UUID.randomUUID().toString().take(8)}","secret_value":"$anthropicKey"}""").second,
		)["id"] as String

		// Unauthenticated request to `/v1/models` and `/v1/chat/completions` must be refused with 401.
		val anon = AuthHttp(base, json)
		assertEquals(401, anon.send("GET", "/v1/models", signedIn = false).status)
		assertEquals(401, anon.send("POST", "/v1/chat/completions", """{"model":"x","messages":[{"role":"user","content":"hi"}]}""", signedIn = false).status)

		val seenOpenAiAuth = AtomicReference<String>()
		val seenAnthropicKey = AtomicReference<String>()
		withMockServer { port, server ->
			server.createContext("/v1/chat/completions") { ex ->
				seenOpenAiAuth.set(ex.requestHeaders.getFirst("Authorization"))
				val bytes = """{"id":"m1","model":"gpt-mock-1","choices":[{"index":0,"message":{"role":"assistant","content":"hello from openai"},"finish_reason":"stop"}],"usage":{"prompt_tokens":12,"completion_tokens":8}}"""
					.toByteArray(StandardCharsets.UTF_8)
				ex.sendResponseHeaders(200, bytes.size.toLong())
				ex.responseBody.use { it.write(bytes) }
			}
			server.createContext("/v1/messages") { ex ->
				seenAnthropicKey.set(ex.requestHeaders.getFirst("x-api-key"))
				val bytes = """{"id":"a1","model":"claude-mock-1","stop_reason":"end_turn","content":[{"type":"text","text":"hello from claude"}],"usage":{"input_tokens":15,"output_tokens":10}}"""
					.toByteArray(StandardCharsets.UTF_8)
				ex.sendResponseHeaders(200, bytes.size.toLong())
				ex.responseBody.use { it.write(bytes) }
			}
			server.createContext("/redirect/v1/chat/completions") { ex ->
				ex.responseHeaders.add("Location", "http://169.254.169.254/latest/meta-data/")
				ex.sendResponseHeaders(302, -1)
				ex.close()
			}
			server.createContext("/fail/v1/chat/completions") { ex ->
				val bytes = """{"error":{"message":"rate limited"}}""".toByteArray(StandardCharsets.UTF_8)
				ex.sendResponseHeaders(429, bytes.size.toLong())
				ex.responseBody.use { it.write(bytes) }
			}
			server.start()

			val epOpenAi = owner.obj(
				owner.call(
					"POST", "/api/gateway/endpoints",
					"""{"scope":"org","name":"Mock OpenAI","provider_kind":"openai","execution_path":"private_cidr_allowlisted","base_url":"http://127.0.0.1:$port","default_model":"gpt-mock-1","vault_item_id":"$vOpenAi","allowed_cidrs":["127.0.0.1/32"]}""",
				).second,
			)["id"] as String
			val epAnthropic = owner.obj(
				owner.call(
					"POST", "/api/gateway/endpoints",
					"""{"scope":"org","name":"Mock Anthropic","provider_kind":"anthropic","execution_path":"private_cidr_allowlisted","base_url":"http://127.0.0.1:$port","default_model":"claude-mock-1","vault_item_id":"$vAnthropic","allowed_cidrs":["127.0.0.1/32"]}""",
				).second,
			)["id"] as String
			val epRedirect = owner.obj(
				owner.call(
					"POST", "/api/gateway/endpoints",
					"""{"scope":"org","name":"Mock Redirect","provider_kind":"openai","execution_path":"private_cidr_allowlisted","base_url":"http://127.0.0.1:$port/redirect","default_model":"redir-1","allowed_cidrs":["127.0.0.1/32"]}""",
				).second,
			)["id"] as String
			val epFail = owner.obj(
				owner.call(
					"POST", "/api/gateway/endpoints",
					"""{"scope":"org","name":"Mock Fail429","provider_kind":"openai","execution_path":"private_cidr_allowlisted","base_url":"http://127.0.0.1:$port/fail","default_model":"fail-1","vault_item_id":"$vOpenAi","allowed_cidrs":["127.0.0.1/32"]}""",
				).second,
			)["id"] as String

			// `/v1/models` returns enabled endpoints.
			val (mStatus, mBody) = owner.call("GET", "/v1/models")
			assertEquals(200, mStatus, mBody)
			assertContains(mBody, "gpt-mock-1")
			assertContains(mBody, "claude-mock-1")

			// OpenAI chat completion succeeds with injected vault key and records usage.
			val (c1Status, c1Body) = owner.call("POST", "/v1/chat/completions", """{"endpoint_id":"$epOpenAi","model":"gpt-mock-1","messages":[{"role":"user","content":"ping"}]}""")
			assertEquals(200, c1Status, c1Body)
			assertContains(c1Body, "hello from openai")
			assertEquals("Bearer $openAiKey", seenOpenAiAuth.get())

			// Anthropic chat completion adapts format, injects x-api-key, and returns OpenAI-compatible response.
			val (c2Status, c2Body) = owner.call("POST", "/v1/chat/completions", """{"endpoint_id":"$epAnthropic","model":"claude-mock-1","messages":[{"role":"system","content":"be brief"},{"role":"user","content":"ping"}]}""")
			assertEquals(200, c2Status, c2Body)
			assertContains(c2Body, "hello from claude")
			assertEquals(anthropicKey, seenAnthropicKey.get())

			// 302 redirect to cloud metadata is blocked (403), never followed.
			val (rStatus, rBody) = owner.call("POST", "/v1/chat/completions", """{"endpoint_id":"$epRedirect","model":"redir-1","messages":[{"role":"user","content":"hi"}]}""")
			assertEquals(403, rStatus, rBody)
			assertContains(rBody, "리다이렉트")

			// Upstream 429 fails cleanly with 502 and never leaks the API key.
			val (fStatus, fBody) = owner.call("POST", "/v1/chat/completions", """{"endpoint_id":"$epFail","model":"fail-1","messages":[{"role":"user","content":"hi"}]}""")
			assertEquals(502, fStatus, fBody)
			assertFalse(fBody.contains(openAiKey), "error response must never leak API key")

			// Usage ledger recorded prompt/completion tokens for both successful calls.
			val (uStatus, uBody) = owner.call("GET", "/api/gateway/usage")
			assertEquals(200, uStatus, uBody)
			val usageObj = owner.obj(uBody)
			assertTrue((usageObj["total_prompt_tokens"] as Number).toLong() >= 27L)
			assertTrue((usageObj["total_completion_tokens"] as Number).toLong() >= 18L)
		}
	}

	@Test
	fun `enforces client_local refusal, search SSRF blocking, owner-only org rules, DEC-0076 and DEC-0077`() {
		val owner = ownerSession()
		val (_, operator) = signedInMember("GW Op", "operator")

		// Non-owner operator cannot create org endpoint or search provider (403).
		assertEquals(
			403,
			operator.call("POST", "/api/gateway/endpoints", """{"scope":"org","name":"Bad Org EP","provider_kind":"openai","execution_path":"server_egress","base_url":"https://api.openai.com"}""").first,
		)
		assertEquals(
			403,
			operator.call("POST", "/api/gateway/search-providers", """{"name":"Bad Search","provider_kind":"ddgs","base_url":"https://api.duckduckgo.com"}""").first,
		)
		// Personal scope cannot register private_cidr_allowlisted (400).
		assertEquals(
			400,
			operator.call("POST", "/api/gateway/endpoints", """{"scope":"personal","name":"Bad Local","provider_kind":"ollama","execution_path":"private_cidr_allowlisted","base_url":"http://10.0.0.5:11434","allowed_cidrs":["10.0.0.5/32"]}""").first,
		)

		// DEC-0076: setup-token string refused.
		assertEquals(
			400,
			owner.call("POST", "/api/gateway/endpoints", """{"scope":"org","name":"setup-token ep","provider_kind":"anthropic","execution_path":"server_egress","base_url":"https://api.anthropic.com"}""").first,
		)

		// Personal `client_local` endpoint registers, but direct invocation from central server is refused (400).
		val (locStatus, locBody) = operator.call(
			"POST", "/api/gateway/endpoints",
			"""{"scope":"personal","name":"My Ollama","provider_kind":"ollama","execution_path":"client_local","base_url":"http://127.0.0.1:11434","default_model":"qwen2.5"}""",
		)
		assertEquals(201, locStatus, locBody)
		val localEpId = operator.obj(locBody)["id"] as String
		val (invStatus, invBody) = operator.call("POST", "/v1/chat/completions", """{"endpoint_id":"$localEpId","model":"qwen2.5","messages":[{"role":"user","content":"hi"}]}""")
		assertEquals(400, invStatus, invBody)
		assertContains(invBody, "client_local")

		// Another user (even org owner) cannot invoke operator's personal endpoint (404).
		assertEquals(404, owner.call("POST", "/v1/chat/completions", """{"endpoint_id":"$localEpId","model":"qwen2.5","messages":[{"role":"user","content":"hi"}]}""").first)

		// DEC-0077: same-provider personal fallback is forbidden (400).
		val (fbStatus, fbBody) = operator.call(
			"POST", "/api/gateway/endpoints",
			"""{"scope":"personal","name":"My Ollama 2","provider_kind":"ollama","execution_path":"client_local","base_url":"http://127.0.0.1:11435","fallback_endpoint_id":"$localEpId"}""",
		)
		assertEquals(400, fbStatus, fbBody)
		assertContains(fbBody, "DEC-0077")

		// Search gateway unconditionally blocks loopback and cloud metadata SSRF targets (403).
		val sLoopId = owner.obj(
			owner.call("POST", "/api/gateway/search-providers", """{"name":"SSRF Loop ${UUID.randomUUID().toString().take(6)}","provider_kind":"tavily","base_url":"http://127.0.0.1:9999"}""").second,
		)["id"] as String
		val sMetaId = owner.obj(
			owner.call("POST", "/api/gateway/search-providers", """{"name":"SSRF Meta ${UUID.randomUUID().toString().take(6)}","provider_kind":"exa","base_url":"http://169.254.169.254/latest"}""").second,
		)["id"] as String
		assertEquals(403, owner.call("POST", "/api/gateway/search", """{"query":"spring boot","provider_id":"$sLoopId"}""").first)
		assertEquals(403, owner.call("POST", "/api/gateway/search", """{"query":"spring boot","provider_id":"$sMetaId"}""").first)

		// `server_egress` LLM endpoint pointing at 127.0.0.1 is also blocked by SSRF guard (403).
		val badEgressId = owner.obj(
			owner.call("POST", "/api/gateway/endpoints", """{"scope":"org","name":"Bad Egress","provider_kind":"openai","execution_path":"server_egress","base_url":"http://127.0.0.1:9999","default_model":"m1"}""").second,
		)["id"] as String
		assertEquals(403, owner.call("POST", "/v1/chat/completions", """{"endpoint_id":"$badEgressId","model":"m1","messages":[{"role":"user","content":"hi"}]}""").first)
	}
}
