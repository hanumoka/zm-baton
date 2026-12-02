package io.github.hanumoka.zmbaton.server.bot

import io.github.hanumoka.zmbaton.server.ApprovalPolicy
import io.github.hanumoka.zmbaton.server.ApprovalService
import io.github.hanumoka.zmbaton.server.BadRequestException
import io.github.hanumoka.zmbaton.server.ConflictException
import io.github.hanumoka.zmbaton.server.CreateWorkItem
import io.github.hanumoka.zmbaton.server.ForbiddenException
import io.github.hanumoka.zmbaton.server.Ids
import io.github.hanumoka.zmbaton.server.NotFoundException
import io.github.hanumoka.zmbaton.server.SessionService
import io.github.hanumoka.zmbaton.server.WorkItemService
import io.github.hanumoka.zmbaton.server.gateway.ChatCompletionInput
import io.github.hanumoka.zmbaton.server.gateway.ChatMessage
import io.github.hanumoka.zmbaton.server.gateway.LlmGatewayService
import io.github.hanumoka.zmbaton.server.permission.Act
import io.github.hanumoka.zmbaton.server.permission.Actor
import io.github.hanumoka.zmbaton.server.permission.PermissionFacts
import io.github.hanumoka.zmbaton.server.permission.PermissionRules
import io.github.hanumoka.zmbaton.server.permission.Permissions
import io.github.hanumoka.zmbaton.server.permission.ScopeColumns
import io.github.hanumoka.zmbaton.server.permission.Target
import org.springframework.jdbc.core.simple.JdbcClient
import org.springframework.stereotype.Service
import org.springframework.transaction.annotation.Transactional
import tools.jackson.core.type.TypeReference
import tools.jackson.databind.ObjectMapper
import java.nio.charset.StandardCharsets
import java.security.MessageDigest
import java.time.OffsetDateTime

/**
 * Stateless-per-Turn shared master bot orchestrator (V19, DEC-0247, DEC-0050):
 * - Rebuilds turn context from PostgreSQL truth on every turn (no hidden in-memory state).
 * - Enforces `DEC-0050`: queries only shared (`visibility <> 'personal'`) work items, decisions
 *   and documents visible to the requesting person; private `manager_notes`, personal visibility
 *   records, and unshared local session summaries are never observed.
 * - Compacts oversized tool outputs into pointer references (`tool_pointers_json`).
 * - Backed by `DurableExecutionService` (`idempotency_key`, checkpointing, terminal failure to `#inbox`, outbox).
 */
@Service
class BotTurnOrchestrator(
	private val jdbc: JdbcClient,
	private val json: ObjectMapper,
	private val profiles: BotProfileService,
	private val durable: DurableExecutionService,
	private val llm: LlmGatewayService,
	private val workItems: WorkItemService,
	private val approvals: ApprovalService,
	private val facts: PermissionFacts,
	private val permissions: Permissions,
	private val sessions: SessionService,
) {
	companion object {
		private val MODES = setOf("chat", "draft_work", "propose_approval")
		private const val TOOL_POINTER_THRESHOLD = 240
		private const val MAX_CONTEXT_ITEMS = 8
		private const val RECENT_MESSAGES_LIMIT = 12
		private const val DEFAULT_ROLLOVER_TURNS = 40
		private const val DEFAULT_ROLLOVER_TOKENS = 24000
	}

	private val pointerListType = object : TypeReference<List<ToolPointerView>>() {}

	/** Snapshot of shared org/team DB records visible to the requester for one stateless turn. */
	data class TurnContextSnapshot(
		val guardrails: Map<String, Any?>,
		val sharedWorkTitles: List<String>,
		val sharedDecisionTitles: List<String>,
		val sharedDocumentTitles: List<String>,
		val recentHistory: List<ChatMessageView>,
	) {
		fun counts(): Map<String, Int> = mapOf(
			"work_items" to sharedWorkTitles.size,
			"decisions" to sharedDecisionTitles.size,
			"documents" to sharedDocumentTitles.size,
			"recent_messages" to recentHistory.size,
		)
	}

	fun listMessages(actorId: String, channelId: String, limit: Int = 50): List<ChatMessageView> {
		val actor = facts.person(actorId)
		val target = permissions.chatChannel(channelId)
		permissions.see(actor, target)
		return loadRecentMessages(channelId, limit.coerceIn(1, 200))
	}

	/**
	 * Assembles a fresh `Stateless-per-Turn` context from PostgreSQL truth strictly enforcing
	 * `DEC-0050`: only requester-visible shared (`visibility <> 'personal'`) records are included;
	 * `manager_notes` and unshared personal session summaries are never queried.
	 */
	fun assembleStatelessContext(actor: Actor, orgId: String, channelId: String): TurnContextSnapshot {
		val teamId = jdbc.sql("select team_id from chat_channels where id = :id").param("id", channelId)
			.query(String::class.java).optional().orElse(null)
		val guardrails = profiles.resolveEffectiveGuardrails(orgId, actor, teamId)

		val wFilter = PermissionRules.filter(actor, ScopeColumns.WORK_ITEMS)
		val wStmt = jdbc.sql(
			"""
			select w.title from work_items w
			 where (${wFilter.sql}) is true and w.visibility <> 'personal'
			 order by w.updated_at desc, w.id desc limit :lim
			""".trimIndent(),
		).param("lim", MAX_CONTEXT_ITEMS)
		wFilter.params.forEach { (k, v) -> wStmt.param(k, v) }
		val workTitles = wStmt.query(String::class.java).list().filterNotNull()

		val dFilter = PermissionRules.filter(actor, ScopeColumns.DECISIONS)
		val dStmt = jdbc.sql(
			"""
			select d.question from decisions d
			 where (${dFilter.sql}) is true and d.visibility <> 'personal'
			 order by d.updated_at desc, d.id desc limit :lim
			""".trimIndent(),
		).param("lim", MAX_CONTEXT_ITEMS)
		dFilter.params.forEach { (k, v) -> dStmt.param(k, v) }
		val decisionTitles = dStmt.query(String::class.java).list().filterNotNull()

		val docFilter = PermissionRules.filter(actor, ScopeColumns.DOCUMENTS)
		val docStmt = jdbc.sql(
			"""
			select d.title from documents d
			 where (${docFilter.sql}) is true and d.visibility <> 'personal'
			 order by d.updated_at desc, d.id desc limit :lim
			""".trimIndent(),
		).param("lim", MAX_CONTEXT_ITEMS)
		docFilter.params.forEach { (k, v) -> docStmt.param(k, v) }
		val docTitles = docStmt.query(String::class.java).list().filterNotNull()

		val history = loadRecentMessages(channelId, RECENT_MESSAGES_LIMIT)
		return TurnContextSnapshot(guardrails, workTitles, decisionTitles, docTitles, history)
	}

	/** Executes one idempotent, durable `Stateless-per-Turn` master bot turn in [channelId]. */
	fun runTurn(actorId: String, channelId: String, input: BotTurnInput): BotTurnResponse {
		val actor = facts.person(actorId)
		val orgId = requireOrg(actor)
		val channelTarget = permissions.chatChannel(channelId)
		permissions.see(actor, channelTarget)

		val body = input.body.trim()
		if (body.length !in 1..4000) throw BadRequestException("메시지는 1자 이상 4000자 이하여야 한다")
		val mode = input.mode.trim().lowercase().ifEmpty { "chat" }
		if (mode !in MODES) throw BadRequestException("지원하지 않는 턴 모드다: $mode")

		val bot = profiles.getOrCreateDefaultMasterBot(orgId, actorId)
		var session = profiles.getOrCreateActiveSession(orgId, bot.id, channelId)
		val idempKey = input.idempotencyKey?.trim()?.ifEmpty { null } ?: "turn:${Ids.uuidV7()}"

		// Synchronous HTTP bot turns run once without an async retry loop; maxAttempts=1 ensures any
		// turn failure transitions immediately to terminal `failed` + `#inbox` `bot_failure` (never stuck `queued`).
		val enqueued = durable.enqueue(
			orgId = orgId,
			requestedByUserId = actorId,
			executionKind = "bot_turn",
			idempotencyKey = idempKey,
			channelId = channelId,
			botSessionId = session.id,
			payload = mapOf("mode" to mode, "body_preview" to body.take(160)),
			maxAttempts = 1,
		)
		if (enqueued.deduplicated) {
			if (enqueued.execution.requestedByUserId != actorId || enqueued.execution.channelId != channelId) {
				throw ConflictException("다른 요청자 또는 채널에서 이미 사용 중인 idempotency_key다")
			}
			val prevUserMsgId = enqueued.execution.result?.get("user_message_id") as? String
			val prevBotMsgId = enqueued.execution.result?.get("bot_message_id") as? String
			return BotTurnResponse(
				deduplicated = true,
				execution = enqueued.execution,
				session = profiles.loadSession(enqueued.execution.botSessionId ?: session.id) ?: session,
				userMessage = prevUserMsgId?.let(::loadMessageById),
				botMessage = prevBotMsgId?.let(::loadMessageById),
				visibleContextCounts = emptyMap(),
			)
		}

		// Automatic rollover when the active session passes configured turn/token ceilings.
		val maxTurns = (bot.guardrails["max_turns_before_rollover"] as? Number)?.toInt() ?: DEFAULT_ROLLOVER_TURNS
		val maxTokens = (bot.guardrails["max_tokens_before_rollover"] as? Number)?.toInt() ?: DEFAULT_ROLLOVER_TOKENS
		if (session.turnCount >= maxTurns || session.tokenEstimate >= maxTokens) {
			session = profiles.rolloverSession(actorId, channelId, "임계치 도달 자동 이월(${session.turnCount}턴, ${session.tokenEstimate}토큰)")
		}

		val workerId = "bot-orchestrator:${Thread.currentThread().threadId()}"
		val claimed = durable.claimById(enqueued.execution.id, workerId)
		return try {
			val pointers = pointerizeToolOutput(input.toolOutput)
			val userMsgId = insertMessage(
				orgId = orgId, channelId = channelId, senderKind = "person", senderId = actorId,
				body = body, toolPointers = pointers, botSessionId = session.id,
			)
			val ctx = assembleStatelessContext(actor, orgId, channelId)
			durable.checkpoint(claimed.id, workerId, mapOf("stage" to "context_assembled", "counts" to ctx.counts()))

			val (replyBody, linkedWorkId, waitingApproval) = executeMode(actor, orgId, bot, claimed.id, mode, body, input.draftTitle, pointers, ctx)

			val botMsgId = insertMessage(
				orgId = orgId, channelId = channelId, senderKind = "bot", senderId = bot.id,
				body = replyBody, toolPointers = pointers, linkedWorkItemId = linkedWorkId,
				linkedExecutionId = if (waitingApproval) claimed.id else null, botSessionId = session.id,
			)
			val tokenDelta = ((body.length + replyBody.length) / 3).coerceAtLeast(10)
			jdbc.sql(
				"""
				update bot_sessions
				   set turn_count = turn_count + 1, token_estimate = token_estimate + :tok, updated_at = now()
				 where id = :id
				""".trimIndent(),
			).param("tok", tokenDelta).param("id", session.id).update()
			jdbc.sql("update chat_channels set updated_at = now() where id = :id").param("id", channelId).update()

			val resultPayload = linkedMapOf<String, Any?>(
				"mode" to mode,
				"user_message_id" to userMsgId,
				"bot_message_id" to botMsgId,
				"linked_work_item_id" to linkedWorkId,
			)
			val finalExec = if (waitingApproval) {
				createProposalInboxItem(orgId, claimed.id, channelId, actorId, body)
				durable.markWaitingApproval(claimed.id, workerId, resultPayload)
			} else {
				durable.complete(claimed.id, workerId, resultPayload)
			}
			BotTurnResponse(
				deduplicated = false,
				execution = finalExec,
				session = profiles.loadSession(session.id) ?: session,
				userMessage = loadMessageById(userMsgId),
				botMessage = loadMessageById(botMsgId),
				visibleContextCounts = ctx.counts(),
			)
		} catch (e: RuntimeException) {
			durable.failOrRetry(claimed.id, e.message ?: e.javaClass.simpleName)
			throw e
		}
	}

	/** Human approval or rejection of a `waiting_approval` bot proposal; records `approvals` and closes `#inbox`. */
	@Transactional(noRollbackFor = [ForbiddenException::class])
	fun decideApproval(actorId: String, executionId: String, decisionRaw: String, noteRaw: String?): BotApprovalDecisionResponse {
		val actor = facts.person(actorId)
		val target = permissions.durableExecution(executionId)
		permissions.require(actor, Act.BOT_APPROVAL_DECIDE, target)

		val decision = decisionRaw.trim().lowercase()
		if (decision !in setOf("approved", "rejected")) {
			throw BadRequestException("decision은 approved 또는 rejected여야 한다")
		}
		val note = noteRaw?.trim()?.take(500)?.ifEmpty { null }
		if (decision == "rejected" && note == null) {
			throw BadRequestException("거절(rejected)할 때는 사유(note)를 적는다")
		}

		// Lock row after permission verification.
		val row = jdbc.sql("select org_id, state, channel_id, bot_session_id from durable_executions where id = :id for update")
			.param("id", executionId)
			.query { rs, _ -> listOf(rs.getString(1), rs.getString(2), rs.getString(3), rs.getString(4)) }
			.optional().orElse(null) ?: throw NotFoundException("no durable execution $executionId")
		val orgId = row[0]!!
		val state = row[1]!!
		val channelId = row[2]
		val botSessionId = row[3]
		if (state != "waiting_approval") {
			throw ConflictException("승인 대기 상태(waiting_approval)인 실행만 판정할 수 있다(현재: $state)")
		}

		val approvalId = approvals.record(
			targetKind = "durable_execution",
			targetId = executionId,
			targetVersion = 1L,
			approverId = actorId,
			decision = decision,
			note = note,
			targetRef = "bot_proposal:$executionId",
		)
		val nextState = if (decision == "approved") "succeeded" else "failed"
		jdbc.sql(
			"""
			update durable_executions
			   set state = :st,
			       last_error = case when :dec = 'rejected' then :note else last_error end,
			       completed_at = now(),
			       updated_at = now()
			 where id = :id
			""".trimIndent(),
		).param("st", nextState).param("dec", decision).param("note", note).param("id", executionId).update()

		jdbc.sql(
			"""
			update inbox_items set state = 'closed', closed_at = now()
			 where source_kind = 'dex' and source_id = :src and state = 'open'
			""".trimIndent(),
		).param("src", executionId).update()

		durable.writeOutbox(
			orgId, executionId, "bot.approval.$decision",
			mapOf("approval_id" to approvalId, "decision" to decision, "approver_id" to actorId, "note" to note),
		)
		sessions.audit(
			"person", actorId, "bot.proposal.$decision", "dex", executionId,
			mapOf("approval_id" to approvalId, "note" to note),
		)

		val confirmationMsgId = channelId?.let { chId ->
			val label = if (decision == "approved") "승인" else "거절"
			val msgText = "사람 승인 판정 완료: $label ($approvalId)" + (note?.let { " — $it" } ?: "")
			insertMessage(
				orgId = orgId, channelId = chId, senderKind = "bot", senderId = "bot_approval",
				body = msgText, toolPointers = emptyList(), linkedApprovalId = approvalId,
				linkedExecutionId = executionId, botSessionId = botSessionId,
			)
		}
		val updatedExec = durable.loadById(executionId) ?: throw NotFoundException("no durable execution $executionId")
		return BotApprovalDecisionResponse(
			approvalId = approvalId,
			decision = decision,
			execution = updatedExec,
			confirmationMessage = confirmationMsgId?.let(::loadMessageById),
		)
	}

	private fun executeMode(
		actor: Actor,
		orgId: String,
		bot: BotProfileView,
		executionId: String,
		mode: String,
		body: String,
		draftTitle: String?,
		pointers: List<ToolPointerView>,
		ctx: TurnContextSnapshot,
	): Triple<String, String?, Boolean> {
		if (mode == "draft_work") {
			permissions.require(actor, Act.WORK_CREATE, Target("org", orgId, orgId, owner = facts.ownerOf(orgId)))
			val title = draftTitle?.trim()?.take(120)?.ifEmpty { null } ?: body.take(80)
			val created = workItems.create(
				CreateWorkItem(
					title = title,
					responsibleUserId = actor.id,
					nextAction = "공용 봇 대화 초안 확인 및 준비 전환",
					initialStage = "draft",
					visibility = "org",
				),
				actor.id,
			)
			val reply = "작업 초안을 만들었다: 「$title」 (${created.id}, 단계: ${created.stage}). 공유 컨텍스트 기준 작업 ${ctx.sharedWorkTitles.size}건·결정 ${ctx.sharedDecisionTitles.size}건·문서 ${ctx.sharedDocumentTitles.size}건을 확인했다."
			return Triple(reply, created.id, false)
		}
		if (mode == "propose_approval") {
			val summary = draftTitle?.trim()?.take(120)?.ifEmpty { null } ?: body.take(100)
			val reply = "승인 제안 카드를 올렸다(${executionId}): 「$summary」. 대기함(나를 기다리는 것)과 이 대화에서 사람이 직접 승인하거나 거절할 수 있다."
			return Triple(reply, null, true)
		}
		val llmReply = tryInvokeBoundEndpoint(actor.id, bot, body, pointers, ctx)
		val finalReply = llmReply ?: buildGroundedFallbackReply(body, pointers, ctx)
		return Triple(finalReply, null, false)
	}

	private fun tryInvokeBoundEndpoint(
		actorId: String,
		bot: BotProfileView,
		userBody: String,
		pointers: List<ToolPointerView>,
		ctx: TurnContextSnapshot,
	): String? {
		val epId = bot.llmEndpointId ?: return null
		val sysPrompt = buildString {
			append("당신은 zm-baton 공용 마스터 봇이다. 조직 공유 자료만 근거로 답하며 비공개 개인 메모는 참조하지 않는다(DEC-0050).\n")
			append("공유 작업(${ctx.sharedWorkTitles.size}): ${ctx.sharedWorkTitles.joinToString(", ")}\n")
			append("공유 결정(${ctx.sharedDecisionTitles.size}): ${ctx.sharedDecisionTitles.joinToString(", ")}\n")
			append("공유 문서(${ctx.sharedDocumentTitles.size}): ${ctx.sharedDocumentTitles.joinToString(", ")}")
		}
		val pointerNote = if (pointers.isEmpty()) "" else "\n첨부 도구 포인터: " + pointers.joinToString(", ") { "${it.ref}(${it.summary})" }
		val messages = mutableListOf(ChatMessage("system", sysPrompt))
		ctx.recentHistory.takeLast(6).forEach { m ->
			messages += ChatMessage(if (m.senderKind == "bot") "assistant" else "user", m.body.take(600))
		}
		messages += ChatMessage("user", userBody + pointerNote)
		val response = llm.chatCompletions(actorId, "bot", ChatCompletionInput(endpointId = epId, model = "", messages = messages))
		return response.choices.firstOrNull()?.message?.content?.trim()?.ifEmpty { null }
	}

	private fun buildGroundedFallbackReply(body: String, pointers: List<ToolPointerView>, ctx: TurnContextSnapshot): String = buildString {
		append("[공용 마스터 봇 · 공유 원장 기반 요약] ")
		append("요청 「${body.take(80)}」을(를) 받았다. ")
		append("현재 확인 가능한 공유 자료는 작업 ${ctx.sharedWorkTitles.size}건")
		if (ctx.sharedWorkTitles.isNotEmpty()) append("(${ctx.sharedWorkTitles.take(3).joinToString(", ")})")
		append(", 결정 ${ctx.sharedDecisionTitles.size}건")
		if (ctx.sharedDecisionTitles.isNotEmpty()) append("(${ctx.sharedDecisionTitles.take(3).joinToString(", ")})")
		append(", 문서 ${ctx.sharedDocumentTitles.size}건")
		if (ctx.sharedDocumentTitles.isNotEmpty()) append("(${ctx.sharedDocumentTitles.take(3).joinToString(", ")})")
		append("이다.")
		if (pointers.isNotEmpty()) {
			append(" 긴 도구 출력은 포인터 ${pointers.joinToString(", ") { "${it.ref}(${it.byteLength}B)" }}로 축약해 보관했다.")
		}
	}

	private fun createProposalInboxItem(orgId: String, executionId: String, channelId: String, requesterId: String, body: String) {
		val channelKind = jdbc.sql("select channel_kind from chat_channels where id = :id").param("id", channelId)
			.query(String::class.java).optional().orElse("solo_bot")
		val ownerId = facts.ownerOf(orgId)
		val recipientId = if (channelKind == "solo_bot") requesterId else ApprovalPolicy.approverFor(orgId, "durable_execution", ownerId)
		val summary = "공용 봇 승인 요청: ${body.take(100)}"
		val detail = mapOf("execution_id" to executionId, "channel_id" to channelId, "requested_by" to requesterId)
		jdbc.sql(
			"""
			insert into inbox_items (id, user_id, bucket, kind, source_kind, source_id, summary, detail, notify, state)
			values (:id, :user, 2, 'bot_proposal', 'dex', :src, :summary, cast(:detail as jsonb), 'immediate', 'open')
			""".trimIndent(),
		)
			.param("id", Ids.inbox()).param("user", recipientId).param("src", executionId)
			.param("summary", summary).param("detail", json.writeValueAsString(detail)).update()
	}

	private fun pointerizeToolOutput(raw: String?): List<ToolPointerView> {
		val text = raw?.trim()?.ifEmpty { null } ?: return emptyList()
		val bytes = text.toByteArray(StandardCharsets.UTF_8)
		if (text.length <= TOOL_POINTER_THRESHOLD) return emptyList()
		val digest = MessageDigest.getInstance("SHA-256").digest(bytes).joinToString("") { "%02x".format(it) }.take(12)
		return listOf(ToolPointerView("ptr_$digest", "tool_output", text.take(120) + "...", bytes.size))
	}

	private fun insertMessage(
		orgId: String,
		channelId: String,
		senderKind: String,
		senderId: String,
		body: String,
		toolPointers: List<ToolPointerView>,
		linkedWorkItemId: String? = null,
		linkedApprovalId: String? = null,
		linkedExecutionId: String? = null,
		botSessionId: String? = null,
	): String {
		val id = Ids.chatMessage()
		jdbc.sql(
			"""
			insert into chat_messages (
				id, org_id, channel_id, sender_kind, sender_id, body, tool_pointers_json,
				linked_work_item_id, linked_approval_id, linked_execution_id, bot_session_id
			) values (
				:id, :org, :chn, :sk, :sid, :body, cast(:ptrs as jsonb), :wrk, :apv, :dex, :bsn
			)
			""".trimIndent(),
		)
			.param("id", id).param("org", orgId).param("chn", channelId).param("sk", senderKind).param("sid", senderId)
			.param("body", body).param("ptrs", json.writeValueAsString(toolPointers))
			.param("wrk", linkedWorkItemId).param("apv", linkedApprovalId).param("dex", linkedExecutionId)
			.param("bsn", botSessionId).update()
		return id
	}

	private fun loadRecentMessages(channelId: String, limit: Int): List<ChatMessageView> =
		jdbc.sql(
			"""
			select * from (
				$SELECT_MESSAGE
				 where m.channel_id = :chn
				 order by m.created_at desc, m.id desc limit :lim
			) sub order by sub.created_at asc, sub.id asc
			""".trimIndent(),
		).param("chn", channelId).param("lim", limit).query(::mapMessage).list()

	private fun loadMessageById(id: String): ChatMessageView? =
		jdbc.sql("$SELECT_MESSAGE where m.id = :id").param("id", id).query(::mapMessage).optional().orElse(null)

	private fun mapMessage(rs: java.sql.ResultSet, @Suppress("UNUSED_PARAMETER") rowNum: Int) = ChatMessageView(
		id = rs.getString(1), channelId = rs.getString(2), threadRootId = rs.getString(3),
		senderKind = rs.getString(4), senderId = rs.getString(5), body = rs.getString(6),
		toolPointers = runCatching { json.readValue(rs.getString(7), pointerListType) }.getOrDefault(emptyList()),
		linkedWorkItemId = rs.getString(8), linkedApprovalId = rs.getString(9),
		linkedExecutionId = rs.getString(10), linkedExecutionState = rs.getString(11),
		botSessionId = rs.getString(12), createdAt = rs.getObject(13, OffsetDateTime::class.java),
	)

	private fun requireOrg(actor: Actor): String {
		if (!actor.member || actor.orgId == null) throw ForbiddenException(PermissionRules.NOT_MEMBER)
		return actor.orgId
	}
}

private const val SELECT_MESSAGE = """
select m.id, m.channel_id, m.thread_root_id, m.sender_kind, m.sender_id, m.body,
       m.tool_pointers_json::text, m.linked_work_item_id, m.linked_approval_id,
       m.linked_execution_id, d.state as linked_execution_state, m.bot_session_id, m.created_at
  from chat_messages m
  left join durable_executions d on d.id = m.linked_execution_id
"""
