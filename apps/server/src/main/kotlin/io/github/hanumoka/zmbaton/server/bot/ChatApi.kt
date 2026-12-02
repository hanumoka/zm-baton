package io.github.hanumoka.zmbaton.server.bot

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
import org.springframework.web.bind.annotation.RequestMapping
import org.springframework.web.bind.annotation.RequestParam
import org.springframework.web.bind.annotation.ResponseStatus
import org.springframework.web.bind.annotation.RestController

data class CreateBotProfileRequest(
	val scope: String = "org",
	@JsonProperty("team_id") val teamId: String? = null,
	val name: String = "",
	@JsonProperty("role_kind") val roleKind: String = "master",
	@JsonProperty("llm_endpoint_id") val llmEndpointId: String? = null,
	val guardrails: Map<String, Any?> = emptyMap(),
)

data class RolloverRequest(val summary: String? = null)

data class BotDecisionRequest(val decision: String = "", val note: String? = null)

/**
 * REST endpoints for the always-on shared master bot, 1-channel chat MVP (`solo_bot`),
 * and PostgreSQL durable execution approvals (V19, DEC-0247).
 */
@RestController
@RequestMapping("/api")
class ChatBotController(
	private val profiles: BotProfileService,
	private val orchestrator: BotTurnOrchestrator,
	private val durable: DurableExecutionService,
	private val permissions: Permissions,
) {
	@GetMapping("/bot/profiles")
	@Access(AccessKind.PERSON)
	fun listProfiles(@RequestHeader(HttpHeaders.AUTHORIZATION, required = false) authorization: String?): BotProfileListView {
		val actor = permissions.person(authorization, "봇 프로필 목록 보기")
		return profiles.listProfiles(actor.id)
	}

	@PostMapping("/bot/profiles")
	@ResponseStatus(HttpStatus.CREATED)
	@Access(AccessKind.PERSON)
	fun createProfile(
		@RequestHeader(HttpHeaders.AUTHORIZATION, required = false) authorization: String?,
		@RequestBody body: CreateBotProfileRequest,
	): BotProfileView {
		val actor = permissions.person(authorization, "봇 프로필 생성")
		return profiles.createProfile(
			actor.id,
			CreateBotProfileInput(
				scope = body.scope,
				teamId = body.teamId,
				name = body.name,
				roleKind = body.roleKind,
				llmEndpointId = body.llmEndpointId,
				guardrails = body.guardrails,
			),
		)
	}

	@GetMapping("/chat/channels")
	@Access(AccessKind.PERSON)
	fun listChannels(@RequestHeader(HttpHeaders.AUTHORIZATION, required = false) authorization: String?): List<ChatChannelView> {
		val actor = permissions.person(authorization, "대화 채널 목록 보기")
		return profiles.listChannels(actor.id)
	}

	@PostMapping("/chat/channels/solo")
	@Access(AccessKind.PERSON)
	fun ensureSoloChannel(@RequestHeader(HttpHeaders.AUTHORIZATION, required = false) authorization: String?): ChatChannelView {
		val actor = permissions.person(authorization, "1인 공용 봇 채널 열기")
		return profiles.getOrCreateSoloChannel(actor.id)
	}

	@GetMapping("/chat/channels/{id}/messages")
	@Access(AccessKind.PERSON)
	fun listMessages(
		@RequestHeader(HttpHeaders.AUTHORIZATION, required = false) authorization: String?,
		@PathVariable id: String,
		@RequestParam(defaultValue = "50") limit: Int,
	): List<ChatMessageView> {
		val actor = permissions.person(authorization, "대화 메시지 보기")
		return orchestrator.listMessages(actor.id, id, limit)
	}

	@PostMapping("/chat/channels/{id}/turns")
	@Access(AccessKind.PERSON)
	fun runTurn(
		@RequestHeader(HttpHeaders.AUTHORIZATION, required = false) authorization: String?,
		@PathVariable id: String,
		@RequestBody body: BotTurnInput,
	): BotTurnResponse {
		val actor = permissions.person(authorization, "공용 봇 대화 턴 실행")
		return orchestrator.runTurn(actor.id, id, body)
	}

	@PostMapping("/chat/channels/{id}/rollover")
	@Access(AccessKind.PERSON)
	fun rollover(
		@RequestHeader(HttpHeaders.AUTHORIZATION, required = false) authorization: String?,
		@PathVariable id: String,
		@RequestBody(required = false) body: RolloverRequest?,
	): BotSessionView {
		val actor = permissions.person(authorization, "봇 세션 이월")
		return profiles.rolloverSession(actor.id, id, body?.summary)
	}

	@GetMapping("/bot/executions")
	@Access(AccessKind.PERSON)
	fun listExecutions(
		@RequestHeader(HttpHeaders.AUTHORIZATION, required = false) authorization: String?,
		@RequestParam(defaultValue = "30") limit: Int,
	): List<DurableExecutionView> {
		val actor = permissions.person(authorization, "봇 내구성 실행 목록 보기")
		return durable.listExecutions(actor.id, limit)
	}

	@PostMapping("/bot/executions/{id}/decide")
	@Access(AccessKind.PERSON)
	fun decideExecution(
		@RequestHeader(HttpHeaders.AUTHORIZATION, required = false) authorization: String?,
		@PathVariable id: String,
		@RequestBody body: BotDecisionRequest,
	): BotApprovalDecisionResponse {
		val actor = permissions.person(authorization, "봇 승인 제안 판정")
		return orchestrator.decideApproval(actor.id, id, body.decision, body.note)
	}
}
