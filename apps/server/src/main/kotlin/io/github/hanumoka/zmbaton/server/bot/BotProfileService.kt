package io.github.hanumoka.zmbaton.server.bot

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
import org.springframework.jdbc.core.simple.JdbcClient
import org.springframework.stereotype.Service
import org.springframework.transaction.annotation.Transactional
import tools.jackson.core.type.TypeReference
import tools.jackson.databind.ObjectMapper
import java.time.OffsetDateTime

/**
 * Manages shared master bot profiles, layered guardrails (`org` -> `team` -> `personal`),
 * 1-channel `solo_bot` channels, and always-on session rollovers (`bot_sessions`, V19, DEC-0247).
 */
@Service
class BotProfileService(
	private val jdbc: JdbcClient,
	private val json: ObjectMapper,
	private val facts: PermissionFacts,
	private val permissions: Permissions,
	private val sessions: SessionService,
) {
	companion object {
		private val SCOPES = setOf("org", "team", "personal")
		private val ROLES = setOf("master", "wiki_sync", "explainer", "ops")
		private val DEFAULT_GUARDRAILS: Map<String, Any?> = linkedMapOf(
			"observation_policy" to "team_shared_only_DEC_0050",
			"human_approval_required_for_writes" to true,
			"max_turns_before_rollover" to 40,
			"max_tokens_before_rollover" to 24000,
		)
	}

	private val mapType = object : TypeReference<Map<String, Any?>>() {}

	fun listProfiles(actorId: String): BotProfileListView {
		val actor = facts.person(actorId)
		val orgId = requireOrg(actor)
		val isOwner = PermissionRules.check(actor, Act.BOT_ORG_MANAGE, orgTarget(orgId)).allowed
		val rows = jdbc.sql(
			"""
			$SELECT_PROFILE
			 where org_id = :org and (scope = 'org' or owner_user_id = :me or (scope = 'team' and team_id = any(cast(:teams as text[]))))
			 order by enabled desc, updated_at desc, id desc
			""".trimIndent(),
		).param("org", orgId).param("me", actorId).param("teams", toPgArray(actor.teams.toList()))
			.query { rs, _ -> mapProfile(rs, actorId, isOwner) }.list()
		return BotProfileListView(canManageOrgBot = isOwner, items = rows)
	}

	@Transactional(noRollbackFor = [ForbiddenException::class])
	fun createProfile(actorId: String, input: CreateBotProfileInput): BotProfileView {
		val actor = facts.person(actorId)
		val orgId = requireOrg(actor)
		val scope = input.scope.trim().lowercase()
		if (scope !in SCOPES) throw BadRequestException("scope는 org, team, personal 중 하나여야 한다")
		val roleKind = input.roleKind.trim().lowercase()
		if (roleKind !in ROLES) throw BadRequestException("지원하지 않는 role_kind다: $roleKind")
		val name = input.name.trim()
		if (name.length !in 1..120) throw BadRequestException("봇 이름은 1자 이상 120자 이하여야 한다")

		val teamId = input.teamId?.trim()?.ifEmpty { null }
		val ownerUserId: String? = when (scope) {
			"org" -> {
				permissions.require(actor, Act.BOT_ORG_MANAGE, orgTarget(orgId))
				if (teamId != null) throw BadRequestException("org 봇에는 team_id를 지정할 수 없다")
				null
			}
			"team" -> {
				permissions.require(actor, Act.BOT_ORG_MANAGE, orgTarget(orgId))
				if (teamId == null) throw BadRequestException("team 봇에는 team_id가 필요하다")
				val exists = jdbc.sql("select count(*) from teams where id = :id and org_id = :org")
					.param("id", teamId).param("org", orgId).query(Long::class.java).single()
				if (exists == 0L) throw NotFoundException("no team $teamId")
				null
			}
			else -> {
				if (teamId != null) throw BadRequestException("personal 봇에는 team_id를 지정할 수 없다")
				actorId
			}
		}

		val endpointId = input.llmEndpointId?.trim()?.ifEmpty { null }
		if (endpointId != null) {
			validateEndpointBinding(actor, orgId, endpointId)
		}

		val id = Ids.botProfile()
		jdbc.sql(
			"""
			insert into bot_profiles (
				id, org_id, scope, team_id, owner_user_id, name, role_kind, llm_endpoint_id, guardrails_json, revision, enabled, created_by_user_id
			) values (
				:id, :org, :scope, :team, :owner, :name, :role, :ep, cast(:gr as jsonb), 1, true, :actor
			)
			""".trimIndent(),
		)
			.param("id", id).param("org", orgId).param("scope", scope).param("team", teamId)
			.param("owner", ownerUserId).param("name", name).param("role", roleKind)
			.param("ep", endpointId).param("gr", json.writeValueAsString(input.guardrails)).param("actor", actorId).update()

		sessions.audit(
			"person", actorId, "bot.profile.created", "bot", id,
			mapOf("scope" to scope, "role_kind" to roleKind, "llm_endpoint_id" to endpointId),
		)
		val isOwner = PermissionRules.check(actor, Act.BOT_ORG_MANAGE, orgTarget(orgId)).allowed
		return loadProfile(id, actorId, isOwner) ?: throw NotFoundException("no bot profile $id")
	}

	/** Returns the org's enabled default master bot, bootstrapping one automatically if absent. */
	@Transactional
	fun getOrCreateDefaultMasterBot(orgId: String, actorId: String): BotProfileView {
		val actor = facts.person(actorId)
		val isOwner = PermissionRules.check(actor, Act.BOT_ORG_MANAGE, orgTarget(orgId)).allowed
		val existing = jdbc.sql(
			"""
			$SELECT_PROFILE
			 where org_id = :org and scope = 'org' and role_kind = 'master' and enabled = true
			 order by created_at asc, id asc limit 1
			""".trimIndent(),
		).param("org", orgId).query { rs, _ -> mapProfile(rs, actorId, isOwner) }.optional().orElse(null)
		if (existing != null) return existing

		val ownerId = facts.ownerOf(orgId)
		val id = Ids.botProfile()
		jdbc.sql(
			"""
			insert into bot_profiles (
				id, org_id, scope, team_id, owner_user_id, name, role_kind, llm_endpoint_id, guardrails_json, revision, enabled, created_by_user_id
			) values (
				:id, :org, 'org', null, null, '공용 마스터 봇', 'master', null, cast(:gr as jsonb), 1, true, :owner
			)
			""".trimIndent(),
		).param("id", id).param("org", orgId).param("gr", json.writeValueAsString(DEFAULT_GUARDRAILS)).param("owner", ownerId).update()
		return loadProfile(id, actorId, isOwner) ?: throw NotFoundException("no bot profile $id")
	}

	/** Layers `org` -> `team` -> `personal` guardrails so higher-level invariants stay intact. */
	fun resolveEffectiveGuardrails(orgId: String, actor: Actor, teamId: String?): Map<String, Any?> {
		val merged = linkedMapOf<String, Any?>()
		merged.putAll(DEFAULT_GUARDRAILS)
		val rows = jdbc.sql(
			"""
			select scope, guardrails_json::text
			  from bot_profiles
			 where org_id = :org and enabled = true and role_kind = 'master'
			   and (scope = 'org' or (scope = 'team' and team_id = :team) or (scope = 'personal' and owner_user_id = :me))
			 order by case scope when 'org' then 0 when 'team' then 1 else 2 end, revision asc, id asc
			""".trimIndent(),
		).param("org", orgId).param("team", teamId).param("me", actor.id)
			.query { rs, _ -> rs.getString(1) to rs.getString(2) }.list()
		for ((_, raw) in rows) {
			val parsed = runCatching { json.readValue(raw, mapType) }.getOrDefault(emptyMap())
			merged.putAll(parsed)
		}
		// Security invariants are never weakened by lower layers (DEC-0050, DEC-0247).
		merged["observation_policy"] = "team_shared_only_DEC_0050"
		merged["human_approval_required_for_writes"] = true
		return merged
	}

	/** Returns the caller's personal 1-channel `solo_bot` channel (creating it and its active session if absent). */
	@Transactional
	fun getOrCreateSoloChannel(actorId: String): ChatChannelView {
		val actor = facts.person(actorId)
		val orgId = requireOrg(actor)
		val bot = getOrCreateDefaultMasterBot(orgId, actorId)
		val existingId = jdbc.sql(
			"select id from chat_channels where org_id = :org and channel_kind = 'solo_bot' and owner_user_id = :me",
		).param("org", orgId).param("me", actorId).query(String::class.java).optional().orElse(null)
		val channelId = if (existingId != null) {
			existingId
		} else {
			val newId = Ids.chatChannel()
			jdbc.sql(
				"""
				insert into chat_channels (id, org_id, channel_kind, owner_user_id, name, created_by_user_id)
				values (:id, :org, 'solo_bot', :me, '공용 마스터 봇', :me)
				on conflict (org_id, owner_user_id) where channel_kind = 'solo_bot' do nothing
				""".trimIndent(),
			).param("id", newId).param("org", orgId).param("me", actorId).update()
			jdbc.sql(
				"select id from chat_channels where org_id = :org and channel_kind = 'solo_bot' and owner_user_id = :me",
			).param("org", orgId).param("me", actorId).query(String::class.java).single()
		}
		val session = getOrCreateActiveSession(orgId, bot.id, channelId)
		return loadChannelView(channelId, session, bot) ?: throw NotFoundException("no chat channel $channelId")
	}

	fun listChannels(actorId: String): List<ChatChannelView> {
		val actor = facts.person(actorId)
		val orgId = requireOrg(actor)
		val bot = getOrCreateDefaultMasterBot(orgId, actorId)
		val ids = jdbc.sql(
			"select id from chat_channels where org_id = :org order by updated_at desc, id desc",
		).param("org", orgId).query(String::class.java).list().filterNotNull()
		return ids.mapNotNull { id ->
			val target = facts.chatChannel(id) ?: return@mapNotNull null
			if (!PermissionRules.canSee(actor, target)) return@mapNotNull null
			val active = findActiveSession(bot.id, id)
			loadChannelView(id, active, bot)
		}
	}

	@Transactional
	fun getOrCreateActiveSession(orgId: String, botProfileId: String, channelId: String): BotSessionView {
		findActiveSession(botProfileId, channelId)?.let { return it }
		val id = Ids.botSession()
		jdbc.sql(
			"""
			insert into bot_sessions (id, org_id, bot_profile_id, channel_id, state, turn_count, token_estimate)
			values (:id, :org, :bot, :chn, 'active', 0, 0)
			on conflict (bot_profile_id, channel_id) where state = 'active' do nothing
			""".trimIndent(),
		).param("id", id).param("org", orgId).param("bot", botProfileId).param("chn", channelId).update()
		return findActiveSession(botProfileId, channelId) ?: throw ConflictException("활성 봇 세션을 열지 못했다")
	}

	/** Rolls over the active bot session without server restart, preserving lineage via `parent_session_id`. */
	@Transactional
	fun rolloverSession(actorId: String, channelId: String, reasonSummary: String? = null): BotSessionView {
		val actor = facts.person(actorId)
		val orgId = requireOrg(actor)
		val target = permissions.chatChannel(channelId)
		permissions.see(actor, target)
		val bot = getOrCreateDefaultMasterBot(orgId, actorId)
		val current = getOrCreateActiveSession(orgId, bot.id, channelId)
		val summary = reasonSummary?.trim()?.take(1000)?.ifEmpty { null }
			?: "세션 ${current.id} (${current.turnCount}턴, 약 ${current.tokenEstimate}토큰) 자동 이월"
		jdbc.sql(
			"""
			update bot_sessions
			   set state = 'rolled_over', rollover_summary = :summary, rolled_over_at = now(), updated_at = now()
			 where id = :id and state = 'active'
			""".trimIndent(),
		).param("summary", summary).param("id", current.id).update()
		val nextId = Ids.botSession()
		jdbc.sql(
			"""
			insert into bot_sessions (id, org_id, bot_profile_id, channel_id, parent_session_id, state, turn_count, token_estimate, rollover_summary)
			values (:id, :org, :bot, :chn, :parent, 'active', 0, 0, :summary)
			""".trimIndent(),
		)
			.param("id", nextId).param("org", orgId).param("bot", bot.id).param("chn", channelId)
			.param("parent", current.id).param("summary", summary).update()
		sessions.audit(
			"person", actorId, "bot.session.rolled_over", "bsn", nextId,
			mapOf("channel_id" to channelId, "parent_session_id" to current.id),
		)
		return loadSession(nextId) ?: throw NotFoundException("no bot session $nextId")
	}

	fun findActiveSession(botProfileId: String, channelId: String): BotSessionView? =
		jdbc.sql("$SELECT_SESSION where bot_profile_id = :bot and channel_id = :chn and state = 'active'")
			.param("bot", botProfileId).param("chn", channelId).query(::mapSession).optional().orElse(null)

	fun loadSession(id: String): BotSessionView? =
		jdbc.sql("$SELECT_SESSION where id = :id").param("id", id).query(::mapSession).optional().orElse(null)

	private fun validateEndpointBinding(actor: Actor, orgId: String, endpointId: String) {
		val epTarget = permissions.llmEndpoint(endpointId)
		permissions.see(actor, epTarget)
		val path = jdbc.sql("select execution_path from llm_endpoints where id = :id and org_id = :org")
			.param("id", endpointId).param("org", orgId).query(String::class.java).optional().orElse(null)
			?: throw NotFoundException("no LLM endpoint $endpointId")
		if (path == "client_local") {
			throw BadRequestException("서버 공용 봇에는 개인 PC 로컬 LLM(client_local) 엔드포인트를 연결할 수 없다(DEC-0247)")
		}
	}

	private fun loadChannelView(id: String, active: BotSessionView?, bot: BotProfileView?): ChatChannelView? =
		jdbc.sql(
			"""
			select id, org_id, channel_kind, project_id, team_id, owner_user_id, name, created_at, updated_at
			  from chat_channels where id = :id
			""".trimIndent(),
		).param("id", id).query { rs, _ ->
			ChatChannelView(
				id = rs.getString(1), orgId = rs.getString(2), channelKind = rs.getString(3),
				projectId = rs.getString(4), teamId = rs.getString(5), ownerUserId = rs.getString(6),
				name = rs.getString(7), activeSession = active, botProfile = bot,
				createdAt = rs.getObject(8, OffsetDateTime::class.java), updatedAt = rs.getObject(9, OffsetDateTime::class.java),
			)
		}.optional().orElse(null)

	private fun loadProfile(id: String, actorId: String, isOwner: Boolean): BotProfileView? =
		jdbc.sql("$SELECT_PROFILE where id = :id").param("id", id)
			.query { rs, _ -> mapProfile(rs, actorId, isOwner) }.optional().orElse(null)

	private fun mapProfile(rs: java.sql.ResultSet, actorId: String, isOwner: Boolean): BotProfileView {
		val scope = rs.getString(3)
		val ownerUserId = rs.getString(5)
		val guardrails = runCatching { json.readValue(rs.getString(9), mapType) }.getOrDefault(emptyMap())
		return BotProfileView(
			id = rs.getString(1), orgId = rs.getString(2), scope = scope, teamId = rs.getString(4),
			ownerUserId = ownerUserId, name = rs.getString(6), roleKind = rs.getString(7),
			llmEndpointId = rs.getString(8), guardrails = guardrails, revision = rs.getInt(10),
			enabled = rs.getBoolean(11), createdByUserId = rs.getString(12),
			createdAt = rs.getObject(13, OffsetDateTime::class.java), updatedAt = rs.getObject(14, OffsetDateTime::class.java),
			canManage = if (scope == "personal") ownerUserId == actorId else isOwner,
		)
	}

	private fun mapSession(rs: java.sql.ResultSet, @Suppress("UNUSED_PARAMETER") rowNum: Int) = BotSessionView(
		id = rs.getString(1), botProfileId = rs.getString(2), channelId = rs.getString(3),
		parentSessionId = rs.getString(4), state = rs.getString(5), turnCount = rs.getInt(6),
		tokenEstimate = rs.getInt(7), rolloverSummary = rs.getString(8),
		createdAt = rs.getObject(9, OffsetDateTime::class.java), rolledOverAt = rs.getObject(10, OffsetDateTime::class.java),
	)

	private fun requireOrg(actor: Actor): String {
		if (!actor.member || actor.orgId == null) throw ForbiddenException(PermissionRules.NOT_MEMBER)
		return actor.orgId
	}

	private fun orgTarget(orgId: String): Target = Target("org", orgId, orgId, owner = facts.ownerOf(orgId))

	private fun toPgArray(items: List<String>): String =
		"{" + items.joinToString(",") { "\"" + it.replace("\\", "\\\\").replace("\"", "\\\"") + "\"" } + "}"
}

private const val SELECT_PROFILE = """
select id, org_id, scope, team_id, owner_user_id, name, role_kind, llm_endpoint_id, guardrails_json::text,
       revision, enabled, created_by_user_id, created_at, updated_at
  from bot_profiles
"""

private const val SELECT_SESSION = """
select id, bot_profile_id, channel_id, parent_session_id, state, turn_count, token_estimate, rollover_summary,
       created_at, rolled_over_at
  from bot_sessions
"""
