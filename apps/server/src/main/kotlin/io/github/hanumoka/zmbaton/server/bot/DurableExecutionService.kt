package io.github.hanumoka.zmbaton.server.bot

import io.github.hanumoka.zmbaton.server.BadRequestException
import io.github.hanumoka.zmbaton.server.ConflictException
import io.github.hanumoka.zmbaton.server.ForbiddenException
import io.github.hanumoka.zmbaton.server.Ids
import io.github.hanumoka.zmbaton.server.NotFoundException
import io.github.hanumoka.zmbaton.server.SessionService
import io.github.hanumoka.zmbaton.server.permission.Actor
import io.github.hanumoka.zmbaton.server.permission.PermissionFacts
import io.github.hanumoka.zmbaton.server.permission.PermissionRules
import org.springframework.jdbc.core.simple.JdbcClient
import org.springframework.scheduling.annotation.Scheduled
import org.springframework.stereotype.Component
import org.springframework.stereotype.Service
import org.springframework.transaction.annotation.Transactional
import tools.jackson.core.type.TypeReference
import tools.jackson.databind.ObjectMapper
import java.time.OffsetDateTime

/**
 * Lightweight PostgreSQL durable state machine & transactional outbox strictly for server bot
 * turns and outbox dispatches (V19, DEC-0247).
 *
 * Invariant (DEC-0185 §3): local ADE executions stay in `runs` and are NEVER claimed or retried here.
 */
@Service
class DurableExecutionService(
	private val jdbc: JdbcClient,
	private val json: ObjectMapper,
	private val facts: PermissionFacts,
	private val sessions: SessionService,
) {
	companion object {
		private val KINDS = setOf("bot_turn", "outbox_dispatch", "rollover")
		const val DEFAULT_LEASE_SECONDS = 60L
	}

	private val mapType = object : TypeReference<Map<String, Any?>>() {}

	data class EnqueueOutcome(val execution: DurableExecutionView, val deduplicated: Boolean)

	/** Idempotently enqueues a server-bot execution. Re-sending the same `idempotencyKey` returns the existing row. */
	@Transactional
	fun enqueue(
		orgId: String,
		requestedByUserId: String,
		executionKind: String,
		idempotencyKey: String,
		channelId: String?,
		botSessionId: String?,
		payload: Map<String, Any?>,
		maxAttempts: Int = 3,
	): EnqueueOutcome {
		val kind = executionKind.trim().lowercase()
		if (kind !in KINDS) throw BadRequestException("지원하지 않는 execution_kind다: $kind")
		val key = idempotencyKey.trim()
		if (key.length !in 1..200) throw BadRequestException("idempotency_key는 1자 이상 200자 이하여야 한다")
		val attempts = maxAttempts.coerceIn(1, 10)
		val newId = Ids.durableExecution()
		val inserted = jdbc.sql(
			"""
			insert into durable_executions (
				id, org_id, execution_kind, idempotency_key, requested_by_user_id, channel_id, bot_session_id,
				state, payload_json, checkpoint_json, attempt_count, max_attempts
			) values (
				:id, :org, :kind, :key, :user, :chn, :bsn,
				'queued', cast(:payload as jsonb), '{}'::jsonb, 0, :max
			)
			on conflict (org_id, idempotency_key) do nothing
			""".trimIndent(),
		)
			.param("id", newId).param("org", orgId).param("kind", kind).param("key", key)
			.param("user", requestedByUserId).param("chn", channelId).param("bsn", botSessionId)
			.param("payload", json.writeValueAsString(payload)).param("max", attempts).update()
		val row = jdbc.sql("$SELECT_EXEC where org_id = :org and idempotency_key = :key")
			.param("org", orgId).param("key", key).query(::mapExecution).single()
		return EnqueueOutcome(row, deduplicated = inserted == 0)
	}

	/** Atomically claims the next queued execution or expired running lease using `FOR UPDATE SKIP LOCKED`. */
	@Transactional
	fun claimNext(workerId: String, leaseSeconds: Long = DEFAULT_LEASE_SECONDS): DurableExecutionView? {
		val lease = leaseSeconds.coerceIn(5L, 600L)
		val candidateId = jdbc.sql(
			"""
			select id from durable_executions
			 where (state = 'queued' or (state = 'running' and lease_until < now()))
			   and attempt_count < max_attempts
			 order by created_at asc, id asc
			 limit 1
			 for update skip locked
			""".trimIndent(),
		).query(String::class.java).optional().orElse(null) ?: return null
		return claimLocked(candidateId, workerId, lease)
	}

	/** Claims a specific queued or lease-expired execution by ID (used by synchronous turn orchestration). */
	@Transactional
	fun claimById(executionId: String, workerId: String, leaseSeconds: Long = DEFAULT_LEASE_SECONDS): DurableExecutionView {
		val lease = leaseSeconds.coerceIn(5L, 600L)
		val locked = jdbc.sql("select state, attempt_count, max_attempts, lease_until from durable_executions where id = :id for update")
			.param("id", executionId)
			.query { rs, _ ->
				listOf(rs.getString(1), rs.getInt(2), rs.getInt(3), rs.getObject(4, OffsetDateTime::class.java))
			}.optional().orElse(null) ?: throw NotFoundException("no durable execution $executionId")
		val state = locked[0] as String
		val attempts = locked[1] as Int
		val max = locked[2] as Int
		val leaseUntil = locked[3] as OffsetDateTime?
		val expiredRunning = state == "running" && (leaseUntil == null || leaseUntil.isBefore(OffsetDateTime.now()))
		if (state != "queued" && !expiredRunning) {
			throw ConflictException("실행 $executionId 은(는) 현재 '$state' 상태여서 청구할 수 없다")
		}
		if (attempts >= max) throw ConflictException("실행 $executionId 이(가) 최대 재시도 횟수($max)에 도달했다")
		return claimLocked(executionId, workerId, lease)
	}

	private fun claimLocked(executionId: String, workerId: String, leaseSeconds: Long): DurableExecutionView {
		jdbc.sql(
			"""
			update durable_executions
			   set state = 'running',
			       attempt_count = attempt_count + 1,
			       lease_owner = :worker,
			       lease_until = now() + make_interval(secs => :lease),
			       updated_at = now()
			 where id = :id
			""".trimIndent(),
		).param("worker", workerId).param("lease", leaseSeconds.toInt()).param("id", executionId).update()
		return loadById(executionId) ?: throw NotFoundException("no durable execution $executionId")
	}

	@Transactional
	fun checkpoint(executionId: String, workerId: String, checkpoint: Map<String, Any?>, leaseSeconds: Long = DEFAULT_LEASE_SECONDS): DurableExecutionView {
		val updated = jdbc.sql(
			"""
			update durable_executions
			   set checkpoint_json = cast(:cp as jsonb),
			       lease_until = now() + make_interval(secs => :lease),
			       updated_at = now()
			 where id = :id and state = 'running' and lease_owner = :worker
			""".trimIndent(),
		)
			.param("cp", json.writeValueAsString(checkpoint)).param("lease", leaseSeconds.coerceIn(5L, 600L).toInt())
			.param("id", executionId).param("worker", workerId).update()
		if (updated == 0) throw ConflictException("실행 $executionId 의 체크포인트를 갱신할 수 없다(리스 소유자 불일치 또는 종료됨)")
		return loadById(executionId) ?: throw NotFoundException("no durable execution $executionId")
	}

	@Transactional
	fun complete(executionId: String, workerId: String, result: Map<String, Any?>): DurableExecutionView {
		val current = loadById(executionId) ?: throw NotFoundException("no durable execution $executionId")
		val updated = jdbc.sql(
			"""
			update durable_executions
			   set state = 'succeeded', result_json = cast(:res as jsonb),
			       lease_owner = null, lease_until = null, completed_at = now(), updated_at = now()
			 where id = :id and state = 'running' and lease_owner = :worker
			""".trimIndent(),
		).param("res", json.writeValueAsString(result)).param("id", executionId).param("worker", workerId).update()
		if (updated == 0) throw ConflictException("실행 $executionId 을(를) 완료할 수 없다")
		writeOutbox(current.orgId, executionId, "bot.execution.succeeded", result)
		return loadById(executionId) ?: throw NotFoundException("no durable execution $executionId")
	}

	@Transactional
	fun markWaitingApproval(executionId: String, workerId: String, result: Map<String, Any?>): DurableExecutionView {
		val current = loadById(executionId) ?: throw NotFoundException("no durable execution $executionId")
		val updated = jdbc.sql(
			"""
			update durable_executions
			   set state = 'waiting_approval', result_json = cast(:res as jsonb),
			       lease_owner = null, lease_until = null, updated_at = now()
			 where id = :id and state = 'running' and lease_owner = :worker
			""".trimIndent(),
		).param("res", json.writeValueAsString(result)).param("id", executionId).param("worker", workerId).update()
		if (updated == 0) throw ConflictException("실행 $executionId 을(를) 승인 대기 상태로 옮길 수 없다")
		writeOutbox(current.orgId, executionId, "bot.approval.requested", result)
		return loadById(executionId) ?: throw NotFoundException("no durable execution $executionId")
	}

	/**
	 * Handles a failed attempt: retries by re-queuing while below `max_attempts`, or terminates
	 * cleanly as `failed` and raises a `bot_failure` item in `inbox_items` to prevent infinite retries.
	 */
	@Transactional
	fun failOrRetry(executionId: String, errorMessage: String): DurableExecutionView {
		val current = jdbc.sql("$SELECT_EXEC where id = :id for update")
			.param("id", executionId).query(::mapExecution).optional().orElse(null)
			?: throw NotFoundException("no durable execution $executionId")
		val cleanErr = errorMessage.trim().take(500).ifEmpty { "unknown error" }
		val exhausted = current.attemptCount >= current.maxAttempts
		if (exhausted) {
			jdbc.sql(
				"""
				update durable_executions
				   set state = 'failed', last_error = :err,
				       lease_owner = null, lease_until = null, completed_at = now(), updated_at = now()
				 where id = :id
				""".trimIndent(),
			).param("err", cleanErr).param("id", executionId).update()
			writeOutbox(current.orgId, executionId, "bot.execution.failed", mapOf("error" to cleanErr, "attempts" to current.attemptCount))
			raiseFailureInboxItem(current, cleanErr)
			sessions.audit(
				"system", "bot_state_machine", "bot.execution.failed", "dex", executionId,
				mapOf("attempts" to current.attemptCount, "max_attempts" to current.maxAttempts, "error" to cleanErr),
			)
		} else {
			jdbc.sql(
				"""
				update durable_executions
				   set state = 'queued', last_error = :err,
				       lease_owner = null, lease_until = null, updated_at = now()
				 where id = :id
				""".trimIndent(),
			).param("err", cleanErr).param("id", executionId).update()
		}
		return loadById(executionId) ?: throw NotFoundException("no durable execution $executionId")
	}

	/** Sweeps expired `running` leases after a crash/restart: re-queues retryable ones and fails exhausted ones. */
	@Transactional
	fun recoverExpiredLeases(): Int {
		val expiredIds = jdbc.sql(
			"""
			select id from durable_executions
			 where state = 'running' and lease_until is not null and lease_until < now()
			 order by lease_until asc
			 limit 50
			 for update skip locked
			""".trimIndent(),
		).query(String::class.java).list().filterNotNull()
		for (id in expiredIds) {
			failOrRetry(id, "실행 리스가 만료되어 복구 처리됐다")
		}
		return expiredIds.size
	}

	fun writeOutbox(orgId: String, executionId: String?, eventKind: String, payload: Map<String, Any?>): String {
		val id = Ids.outboxEvent()
		jdbc.sql(
			"""
			insert into outbox_events (id, org_id, execution_id, event_kind, payload_json, state)
			values (:id, :org, :exec, :kind, cast(:payload as jsonb), 'pending')
			""".trimIndent(),
		)
			.param("id", id).param("org", orgId).param("exec", executionId)
			.param("kind", eventKind).param("payload", json.writeValueAsString(payload)).update()
		return id
	}

	fun listExecutions(actorId: String, limit: Int = 30): List<DurableExecutionView> {
		val actor = facts.person(actorId)
		val orgId = requireOrg(actor)
		val rows = jdbc.sql("$SELECT_EXEC where org_id = :org order by created_at desc, id desc limit :lim")
			.param("org", orgId).param("lim", limit.coerceIn(1, 100)).query(::mapExecution).list()
		return rows.filter { row -> facts.durableExecution(row.id)?.let { PermissionRules.canSee(actor, it) } == true }
	}

	fun loadById(id: String): DurableExecutionView? =
		jdbc.sql("$SELECT_EXEC where id = :id").param("id", id).query(::mapExecution).optional().orElse(null)

	private fun raiseFailureInboxItem(exec: DurableExecutionView, error: String) {
		val summary = "공용 봇 실행 실패(${exec.attemptCount}/${exec.maxAttempts}회): ${error.take(120)}"
		val detail = linkedMapOf<String, Any?>(
			"execution_id" to exec.id,
			"execution_kind" to exec.executionKind,
			"channel_id" to exec.channelId,
			"attempts" to exec.attemptCount,
			"max_attempts" to exec.maxAttempts,
			"error" to error,
		)
		jdbc.sql(
			"""
			insert into inbox_items (id, user_id, bucket, kind, source_kind, source_id, summary, detail, notify, state)
			values (:id, :user, 2, 'bot_failure', 'dex', :src, :summary, cast(:detail as jsonb), 'immediate', 'open')
			""".trimIndent(),
		)
			.param("id", Ids.inbox()).param("user", exec.requestedByUserId).param("src", exec.id)
			.param("summary", summary).param("detail", json.writeValueAsString(detail)).update()
	}

	private fun mapExecution(rs: java.sql.ResultSet, @Suppress("UNUSED_PARAMETER") rowNum: Int) = DurableExecutionView(
		id = rs.getString(1), orgId = rs.getString(2), executionKind = rs.getString(3),
		idempotencyKey = rs.getString(4), requestedByUserId = rs.getString(5),
		channelId = rs.getString(6), botSessionId = rs.getString(7), state = rs.getString(8),
		payload = runCatching { json.readValue(rs.getString(9), mapType) }.getOrDefault(emptyMap()),
		checkpoint = runCatching { json.readValue(rs.getString(10), mapType) }.getOrDefault(emptyMap()),
		result = rs.getString(11)?.let { runCatching { json.readValue(it, mapType) }.getOrNull() },
		attemptCount = rs.getInt(12), maxAttempts = rs.getInt(13),
		leaseOwner = rs.getString(14), leaseUntil = rs.getObject(15, OffsetDateTime::class.java),
		lastError = rs.getString(16), createdAt = rs.getObject(17, OffsetDateTime::class.java),
		updatedAt = rs.getObject(18, OffsetDateTime::class.java), completedAt = rs.getObject(19, OffsetDateTime::class.java),
	)

	private fun requireOrg(actor: Actor): String {
		if (!actor.member || actor.orgId == null) throw ForbiddenException(PermissionRules.NOT_MEMBER)
		return actor.orgId
	}
}

@Component
class DurableExecutionSweeper(private val durable: DurableExecutionService) {
	@Scheduled(fixedDelayString = "\${zm-baton.durable-sweep-ms:30000}", initialDelayString = "\${zm-baton.durable-sweep-ms:30000}")
	fun sweep() {
		durable.recoverExpiredLeases()
	}
}

private const val SELECT_EXEC = """
select id, org_id, execution_kind, idempotency_key, requested_by_user_id, channel_id, bot_session_id,
       state, payload_json::text, checkpoint_json::text, result_json::text,
       attempt_count, max_attempts, lease_owner, lease_until, last_error, created_at, updated_at, completed_at
  from durable_executions
"""
