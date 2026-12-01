package io.github.hanumoka.zmbaton.server.vault

import com.fasterxml.jackson.annotation.JsonProperty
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
import org.springframework.dao.DuplicateKeyException
import org.springframework.jdbc.core.simple.JdbcClient
import org.springframework.stereotype.Service
import org.springframework.transaction.annotation.Transactional
import java.time.OffsetDateTime

/** Metadata view of one vault item. Never contains plaintext, ciphertext or wrapped DEK. */
data class VaultItemView(
	val id: String,
	@JsonProperty("org_id") val orgId: String,
	val scope: String,
	@JsonProperty("team_id") val teamId: String?,
	@JsonProperty("owner_user_id") val ownerUserId: String?,
	@JsonProperty("item_kind") val itemKind: String,
	val name: String,
	@JsonProperty("secret_ref") val secretRef: String,
	val status: String,
	val description: String,
	@JsonProperty("current_version_no") val currentVersionNo: Int,
	@JsonProperty("kek_key_id") val kekKeyId: String,
	@JsonProperty("created_by_user_id") val createdByUserId: String,
	@JsonProperty("created_at") val createdAt: OffsetDateTime,
	@JsonProperty("updated_at") val updatedAt: OffsetDateTime,
	@JsonProperty("retired_at") val retiredAt: OffsetDateTime?,
	@JsonProperty("revoked_at") val revokedAt: OffsetDateTime?,
	@JsonProperty("can_manage") val canManage: Boolean,
	@JsonProperty("can_revoke") val canRevoke: Boolean,
)

data class VaultVersionMetaView(
	val id: String,
	@JsonProperty("version_no") val versionNo: Int,
	@JsonProperty("kek_key_id") val kekKeyId: String,
	@JsonProperty("created_by_user_id") val createdByUserId: String,
	@JsonProperty("created_at") val createdAt: OffsetDateTime,
	@JsonProperty("verified_at") val verifiedAt: OffsetDateTime?,
)

data class VaultSecurityStaffView(
	val id: String,
	@JsonProperty("user_id") val userId: String,
	@JsonProperty("display_name") val displayName: String,
	@JsonProperty("granted_by_owner_id") val grantedByOwnerId: String,
	@JsonProperty("granted_at") val grantedAt: OffsetDateTime,
)

data class VaultAccessRequestView(
	val id: String,
	@JsonProperty("requester_user_id") val requesterUserId: String,
	val action: String,
	val reason: String,
	@JsonProperty("approved_by_user_id") val approvedByUserId: String?,
	@JsonProperty("created_at") val createdAt: OffsetDateTime,
)

data class VaultListView(
	@JsonProperty("can_manage_org_vault") val canManageOrgVault: Boolean,
	@JsonProperty("active_kek_id") val activeKekId: String,
	val items: List<VaultItemView>,
)

data class VaultItemDetailView(
	val item: VaultItemView,
	val versions: List<VaultVersionMetaView>,
	@JsonProperty("security_staff") val securityStaff: List<VaultSecurityStaffView>,
	@JsonProperty("access_requests") val accessRequests: List<VaultAccessRequestView>,
)

/** Returned only by the audited `POST /api/vault/items/{id}/reveal` endpoint with `Cache-Control: no-store`. */
data class VaultRevealView(
	val id: String,
	@JsonProperty("secret_ref") val secretRef: String,
	@JsonProperty("version_no") val versionNo: Int,
	val plaintext: String,
)

data class CreateVaultItemInput(
	val scope: String,
	val teamId: String? = null,
	val itemKind: String = "secret",
	val name: String,
	val secretRef: String,
	val description: String = "",
	val secretValue: String,
)

/**
 * Built-in AES-256-GCM vault service (DEC-0247, DEC-0219, DEC-0228, DEC-0230):
 * - Org/team vault management (create, rotate, retire, reveal, security-staff scopes) is `ACT-OWN` only.
 * - Personal vault items belong strictly to their own user (`owner_user_id`).
 * - Emergency revocation (`revoked`) is allowed for `ACT-OWN` or designated `ACT-SEC` explicitly listed
 *   in `vault_security_staff_scopes` for that item (or self for personal items).
 * - Plaintext secrets are never written to audit_log, vault_access_requests or error messages.
 */
@Service
class VaultService(
	private val jdbc: JdbcClient,
	private val crypto: VaultCrypto,
	private val facts: PermissionFacts,
	private val permissions: Permissions,
	private val sessions: SessionService,
) {
	companion object {
		private val SCOPES = setOf("org", "team", "personal")
		private val KINDS = setOf("secret", "file", "account_pair")
		private val SECRET_REF = Regex("^[a-z0-9][a-z0-9._:-]{1,99}$")
		private val FORBIDDEN_SETUP_TOKEN = Regex("(?i)(^sk-ant-oat01-|setup[_-]?token)")
		private const val MAX_SECRET_CHARS = 65536
	}

	private data class ItemRow(
		val id: String,
		val orgId: String,
		val scope: String,
		val teamId: String?,
		val ownerUserId: String?,
		val itemKind: String,
		val name: String,
		val secretRef: String,
		val status: String,
		val description: String,
		val currentVersionNo: Int,
		val kekKeyId: String,
		val createdByUserId: String,
		val createdAt: OffsetDateTime,
		val updatedAt: OffsetDateTime,
		val retiredAt: OffsetDateTime?,
		val revokedAt: OffsetDateTime?,
	)

	fun list(actorId: String): VaultListView {
		val actor = facts.person(actorId)
		val orgId = requireOrg(actor)
		val orgTarget = orgTarget(orgId)
		val isOwner = PermissionRules.check(actor, Act.VAULT_ORG_MANAGE, orgTarget).allowed
		val rows = if (isOwner) {
			jdbc.sql(
				"""
				${SELECT_ITEM}
				 where v.org_id = :org and (v.scope in ('org', 'team') or v.owner_user_id = :me)
				 order by v.updated_at desc, v.id desc
				""".trimIndent(),
			).param("org", orgId).param("me", actorId).query(::mapItem).list()
		} else {
			jdbc.sql(
				"""
				${SELECT_ITEM}
				 where v.org_id = :org and (
				   v.owner_user_id = :me
				   or (v.scope in ('org', 'team') and exists (
				     select 1 from vault_security_staff_scopes s where s.vault_item_id = v.id and s.user_id = :me
				   ))
				 )
				 order by v.updated_at desc, v.id desc
				""".trimIndent(),
			).param("org", orgId).param("me", actorId).query(::mapItem).list()
		}
		val scopedIds = if (isOwner) emptySet() else jdbc.sql(
			"select vault_item_id from vault_security_staff_scopes where org_id = :org and user_id = :me",
		).param("org", orgId).param("me", actorId).query(String::class.java).list().toSet()
		return VaultListView(
			canManageOrgVault = isOwner,
			activeKekId = crypto.activeKekId,
			items = rows.map { toView(it, actorId, isOwner, it.id in scopedIds) },
		)
	}

	fun detail(actorId: String, id: String): VaultItemDetailView {
		val actor = facts.person(actorId)
		val target = permissions.vaultItem(id)
		// Personal items fail with 404 when hidden; org/team items allow owner or scoped ACT-SEC only.
		if (target.visibility == io.github.hanumoka.zmbaton.server.permission.Visibility.PERSONAL) {
			permissions.see(actor, target)
		} else {
			permissions.require(actor, Act.VAULT_REVOKE, target)
		}
		val row = loadItem(id) ?: throw NotFoundException("no vault item $id")
		val isOwner = PermissionRules.check(actor, Act.VAULT_ORG_MANAGE, orgTarget(row.orgId)).allowed
		val canManage = if (row.scope == "personal") row.ownerUserId == actorId else isOwner
		val canRevoke = canManage || actorId in target.people
		val versions = jdbc.sql(
			"""
			select id, version_no, kek_key_id, created_by_user_id, created_at, verified_at
			  from vault_item_versions where vault_item_id = :id order by version_no desc
			""".trimIndent(),
		).param("id", id).query { rs, _ ->
			VaultVersionMetaView(
				rs.getString(1), rs.getInt(2), rs.getString(3), rs.getString(4),
				rs.getObject(5, OffsetDateTime::class.java), rs.getObject(6, OffsetDateTime::class.java),
			)
		}.list()
		val staff = if (canManage && row.scope != "personal") {
			jdbc.sql(
				"""
				select s.id, s.user_id, u.display_name, s.granted_by_owner_id, s.granted_at
				  from vault_security_staff_scopes s join users u on u.id = s.user_id
				 where s.vault_item_id = :id order by s.granted_at, s.id
				""".trimIndent(),
			).param("id", id).query { rs, _ ->
				VaultSecurityStaffView(
					rs.getString(1), rs.getString(2), rs.getString(3), rs.getString(4),
					rs.getObject(5, OffsetDateTime::class.java),
				)
			}.list()
		} else {
			emptyList()
		}
		val requests = jdbc.sql(
			"""
			select id, requester_user_id, action, reason, approved_by_user_id, created_at
			  from vault_access_requests where vault_item_id = :id order by created_at desc, id desc limit 50
			""".trimIndent(),
		).param("id", id).query { rs, _ ->
			VaultAccessRequestView(
				rs.getString(1), rs.getString(2), rs.getString(3), rs.getString(4),
				rs.getString(5), rs.getObject(6, OffsetDateTime::class.java),
			)
		}.list()
		return VaultItemDetailView(
			item = toView(row, actorId, isOwner, actorId in target.people),
			versions = versions,
			securityStaff = staff,
			accessRequests = requests,
		)
	}

	/** Creates a vault item and seals version 1 with AES-256-GCM. All permission checks run before any DB write. */
	@Transactional(noRollbackFor = [ForbiddenException::class])
	fun create(actorId: String, input: CreateVaultItemInput): VaultItemView {
		val actor = facts.person(actorId)
		val orgId = requireOrg(actor)
		val scope = input.scope.trim().lowercase()
		if (scope !in SCOPES) throw BadRequestException("scope must be one of org, team, personal")
		val kind = input.itemKind.trim().lowercase().ifEmpty { "secret" }
		if (kind !in KINDS) throw BadRequestException("item_kind must be one of secret, file, account_pair")
		val name = input.name.trim()
		if (name.length !in 1..120) throw BadRequestException("name must be 1 to 120 characters")
		val secretRef = input.secretRef.trim().lowercase()
		if (!SECRET_REF.matches(secretRef)) {
			throw BadRequestException("secret_ref must be 2 to 100 chars matching [a-z0-9][a-z0-9._:-]")
		}
		val description = input.description.trim()
		if (description.length > 500) throw BadRequestException("description must be at most 500 characters")
		validateSecretMaterial(secretRef, input.secretValue)

		val teamId = input.teamId?.trim()?.ifEmpty { null }
		val ownerUserId: String? = when (scope) {
			"org" -> {
				if (teamId != null) throw BadRequestException("org vault item must not set team_id")
				permissions.require(actor, Act.VAULT_ORG_MANAGE, orgTarget(orgId))
				null
			}
			"team" -> {
				if (teamId == null) throw BadRequestException("team vault item requires team_id")
				permissions.require(actor, Act.VAULT_ORG_MANAGE, orgTarget(orgId))
				val exists = jdbc.sql("select count(*) from teams where id = :id and org_id = :org and archived_at is null")
					.param("id", teamId).param("org", orgId).query(Long::class.javaObjectType).single()
				if (exists == 0L) throw NotFoundException("no active team $teamId")
				null
			}
			else -> {
				if (teamId != null) throw BadRequestException("personal vault item must not set team_id")
				if (!actor.member) throw ForbiddenException(PermissionRules.NOT_MEMBER)
				actorId
			}
		}

		val itemId = Ids.vaultItem()
		val versionId = Ids.vaultVersion()
		val sealed = crypto.seal(itemId, 1, input.secretValue)
		try {
			jdbc.sql(
				"""
				insert into vault_items (id, org_id, scope, team_id, owner_user_id, item_kind, name, secret_ref, status, description, created_by_user_id)
				values (:id, :org, :scope, :team, :owner, :kind, :name, :ref, 'active', :desc, :actor)
				""".trimIndent(),
			)
				.param("id", itemId).param("org", orgId).param("scope", scope).param("team", teamId)
				.param("owner", ownerUserId).param("kind", kind).param("name", name).param("ref", secretRef)
				.param("desc", description).param("actor", actorId).update()
		} catch (e: DuplicateKeyException) {
			throw ConflictException("secret_ref '$secretRef' is already registered in this organisation")
		}
		jdbc.sql(
			"""
			insert into vault_item_versions (id, vault_item_id, version_no, encrypted_dek, ciphertext_or_blob_ref, kek_key_id, created_by_user_id, verified_at)
			values (:id, :item, 1, :dek, :cipher, :kek, :actor, now())
			""".trimIndent(),
		)
			.param("id", versionId).param("item", itemId).param("dek", sealed.encryptedDek)
			.param("cipher", sealed.ciphertext).param("kek", sealed.kekKeyId).param("actor", actorId).update()

		sessions.audit(
			"person", actorId, "vault.created", "vlt", itemId,
			mapOf("secret_ref" to secretRef, "scope" to scope, "item_kind" to kind, "version_no" to 1, "kek_key_id" to sealed.kekKeyId),
		)
		val created = loadItem(itemId) ?: throw NotFoundException("no vault item $itemId")
		val isOwner = PermissionRules.check(actor, Act.VAULT_ORG_MANAGE, orgTarget(orgId)).allowed
		return toView(created, actorId, isOwner, false)
	}

	/** Adds an immutable next version with a fresh DEK. Refuses retired or revoked items. */
	@Transactional(noRollbackFor = [ForbiddenException::class])
	fun rotate(actorId: String, id: String, secretValue: String): VaultItemView {
		val actor = facts.person(actorId)
		val locked = lockForWrite(id)
		val target = permissions.vaultItem(id)
		requireManage(actor, locked.scope, target)
		validateSecretMaterial(locked.secretRef, secretValue)
		if (locked.status != "active") {
			throw ConflictException("상태가 '${locked.status}'인 금고 항목은 회전할 수 없다. 새 항목으로 등록한다")
		}
		val nextVersion = jdbc.sql("select coalesce(max(version_no), 0) + 1 from vault_item_versions where vault_item_id = :id")
			.param("id", id).query(Int::class.javaObjectType).single()
		val sealed = crypto.seal(id, nextVersion, secretValue)
		jdbc.sql(
			"""
			insert into vault_item_versions (id, vault_item_id, version_no, encrypted_dek, ciphertext_or_blob_ref, kek_key_id, created_by_user_id, verified_at)
			values (:id, :item, :ver, :dek, :cipher, :kek, :actor, now())
			""".trimIndent(),
		)
			.param("id", Ids.vaultVersion()).param("item", id).param("ver", nextVersion)
			.param("dek", sealed.encryptedDek).param("cipher", sealed.ciphertext).param("kek", sealed.kekKeyId)
			.param("actor", actorId).update()
		jdbc.sql("update vault_items set updated_at = now() where id = :id").param("id", id).update()
		sessions.audit(
			"person", actorId, "vault.rotated", "vlt", id,
			mapOf("secret_ref" to locked.secretRef, "version_no" to nextVersion, "kek_key_id" to sealed.kekKeyId),
		)
		val updated = loadItem(id) ?: throw NotFoundException("no vault item $id")
		val isOwner = PermissionRules.check(actor, Act.VAULT_ORG_MANAGE, orgTarget(updated.orgId)).allowed
		return toView(updated, actorId, isOwner, actorId in target.people)
	}

	/** Normal retirement (DEC-0224): `active` -> `retired`. Owner only for org/team, self for personal. */
	@Transactional(noRollbackFor = [ForbiddenException::class])
	fun retire(actorId: String, id: String): VaultItemView {
		val actor = facts.person(actorId)
		val locked = lockForWrite(id)
		val target = permissions.vaultItem(id)
		requireManage(actor, locked.scope, target)
		if (locked.status == "revoked") throw ConflictException("긴급 철회된 금고 항목은 일반 폐기로 바꿀 수 없다")
		if (locked.status == "retired") throw ConflictException("이미 폐기된 금고 항목이다")
		jdbc.sql("update vault_items set status = 'retired', retired_at = now(), updated_at = now() where id = :id")
			.param("id", id).update()
		sessions.audit("person", actorId, "vault.retired", "vlt", id, mapOf("secret_ref" to locked.secretRef))
		val updated = loadItem(id) ?: throw NotFoundException("no vault item $id")
		val isOwner = PermissionRules.check(actor, Act.VAULT_ORG_MANAGE, orgTarget(updated.orgId)).allowed
		return toView(updated, actorId, isOwner, actorId in target.people)
	}

	/** Emergency revocation (DEC-0226, DEC-0228, DEC-0230): owner or scoped `ACT-SEC` only. */
	@Transactional(noRollbackFor = [ForbiddenException::class])
	fun revoke(actorId: String, id: String, reason: String): VaultItemView {
		val actor = facts.person(actorId)
		val locked = lockForWrite(id)
		val target = permissions.vaultItem(id)
		permissions.require(actor, Act.VAULT_REVOKE, target)
		val cleanReason = validateReason(reason)
		if (locked.status == "revoked") throw ConflictException("이미 긴급 철회된 금고 항목이다")
		val reqId = Ids.vaultAccessRequest()
		jdbc.sql("update vault_items set status = 'revoked', revoked_at = now(), updated_at = now() where id = :id")
			.param("id", id).update()
		jdbc.sql(
			"""
			insert into vault_access_requests (id, org_id, vault_item_id, requester_user_id, action, reason, approved_by_user_id)
			values (:id, :org, :item, :actor, 'revoke', :reason, :actor)
			""".trimIndent(),
		)
			.param("id", reqId).param("org", locked.orgId).param("item", id)
			.param("actor", actorId).param("reason", cleanReason).update()
		sessions.audit(
			"person", actorId, "vault.revoked", "vlt", id,
			mapOf("secret_ref" to locked.secretRef, "reason" to cleanReason, "request_id" to reqId),
		)
		val updated = loadItem(id) ?: throw NotFoundException("no vault item $id")
		val isOwner = PermissionRules.check(actor, Act.VAULT_ORG_MANAGE, orgTarget(updated.orgId)).allowed
		return toView(updated, actorId, isOwner, actorId in target.people)
	}

	/** Exceptional audited plaintext reveal: owner only for org/team (never ACT-SEC), self for personal. */
	@Transactional(noRollbackFor = [ForbiddenException::class])
	fun reveal(actorId: String, id: String, reason: String): VaultRevealView {
		val actor = facts.person(actorId)
		val locked = lockForWrite(id)
		val target = permissions.vaultItem(id)
		requireManage(actor, locked.scope, target)
		val cleanReason = validateReason(reason)
		if (locked.status == "revoked") {
			throw ConflictException("긴급 철회된 금고 항목의 원문은 열람할 수 없다")
		}
		val latest = loadLatestVersion(id) ?: throw NotFoundException("no vault version for $id")
		val plaintext = crypto.open(id, latest.versionNo, latest.encryptedDek, latest.ciphertext, latest.kekKeyId)
		val reqId = Ids.vaultAccessRequest()
		jdbc.sql(
			"""
			insert into vault_access_requests (id, org_id, vault_item_id, requester_user_id, action, reason, approved_by_user_id)
			values (:id, :org, :item, :actor, 'reveal', :reason, :actor)
			""".trimIndent(),
		)
			.param("id", reqId).param("org", locked.orgId).param("item", id)
			.param("actor", actorId).param("reason", cleanReason).update()
		sessions.audit(
			"person", actorId, "vault.revealed", "vlt", id,
			mapOf("secret_ref" to locked.secretRef, "version_no" to latest.versionNo, "reason" to cleanReason, "request_id" to reqId),
		)
		return VaultRevealView(id = id, secretRef = locked.secretRef, versionNo = latest.versionNo, plaintext = plaintext)
	}

	/** Grants one active member emergency revocation scope on a specific org/team vault item (`ACT-OWN` only). */
	@Transactional(noRollbackFor = [ForbiddenException::class])
	fun grantSecurityStaff(actorId: String, vaultItemId: String, userId: String): VaultSecurityStaffView {
		val actor = facts.person(actorId)
		val locked = lockForWrite(vaultItemId)
		val target = permissions.vaultItem(vaultItemId)
		if (locked.scope == "personal") {
			permissions.see(actor, target)
			throw BadRequestException("개인 금고에는 보안 담당자 철회 범위를 지정할 수 없다")
		}
		permissions.require(actor, Act.VAULT_ORG_MANAGE, target)
		val targetUser = userId.trim()
		if (!facts.isActiveMember(locked.orgId, targetUser)) {
			throw NotFoundException("no active member $targetUser")
		}
		val id = Ids.vaultSecurityScope()
		try {
			jdbc.sql(
				"""
				insert into vault_security_staff_scopes (id, org_id, user_id, vault_item_id, granted_by_owner_id)
				values (:id, :org, :user, :item, :owner)
				""".trimIndent(),
			)
				.param("id", id).param("org", locked.orgId).param("user", targetUser)
				.param("item", vaultItemId).param("owner", actorId).update()
		} catch (e: DuplicateKeyException) {
			throw ConflictException("이미 이 금고 항목의 긴급 철회 담당자로 지정되어 있다")
		}
		sessions.audit(
			"person", actorId, "vault.security_staff.granted", "vlt", vaultItemId,
			mapOf("secret_ref" to locked.secretRef, "user_id" to targetUser, "scope_id" to id),
		)
		return jdbc.sql(
			"""
			select s.id, s.user_id, u.display_name, s.granted_by_owner_id, s.granted_at
			  from vault_security_staff_scopes s join users u on u.id = s.user_id
			 where s.id = :id
			""".trimIndent(),
		).param("id", id).query { rs, _ ->
			VaultSecurityStaffView(
				rs.getString(1), rs.getString(2), rs.getString(3), rs.getString(4),
				rs.getObject(5, OffsetDateTime::class.java),
			)
		}.single()
	}

	/** Removes a member's emergency revocation scope from a vault item (`ACT-OWN` only). */
	@Transactional(noRollbackFor = [ForbiddenException::class])
	fun revokeSecurityStaff(actorId: String, vaultItemId: String, userId: String) {
		val actor = facts.person(actorId)
		val locked = lockForWrite(vaultItemId)
		val target = permissions.vaultItem(vaultItemId)
		if (locked.scope == "personal") {
			permissions.see(actor, target)
			throw BadRequestException("개인 금고에는 보안 담당자 철회 범위가 없다")
		}
		permissions.require(actor, Act.VAULT_ORG_MANAGE, target)
		val targetUser = userId.trim()
		val deleted = jdbc.sql("delete from vault_security_staff_scopes where vault_item_id = :item and user_id = :user")
			.param("item", vaultItemId).param("user", targetUser).update()
		if (deleted == 0) throw NotFoundException("no security staff scope for $targetUser on $vaultItemId")
		sessions.audit(
			"person", actorId, "vault.security_staff.revoked", "vlt", vaultItemId,
			mapOf("secret_ref" to locked.secretRef, "user_id" to targetUser),
		)
	}

	/**
	 * Internal decryption port for server modules (e.g. Slice 2 LLM/search gateway).
	 * Refuses non-active (`retired`, `revoked`) items so revoked credentials stop working immediately.
	 */
	fun resolveActiveSecret(orgId: String, vaultItemId: String): String {
		val status = jdbc.sql("select status from vault_items where id = :id and org_id = :org")
			.param("id", vaultItemId).param("org", orgId).query(String::class.java).optional().orElse(null)
			?: throw NotFoundException("no vault item $vaultItemId")
		if (status != "active") {
			throw ConflictException("vault item $vaultItemId is '$status' and cannot be used")
		}
		val latest = loadLatestVersion(vaultItemId) ?: throw NotFoundException("no vault version for $vaultItemId")
		return crypto.open(vaultItemId, latest.versionNo, latest.encryptedDek, latest.ciphertext, latest.kekKeyId)
	}

	// ---------------------------------------------------------------- helpers

	private data class LockedItem(val id: String, val orgId: String, val scope: String, val secretRef: String, val status: String)
	private data class VersionSecret(val versionNo: Int, val encryptedDek: String, val ciphertext: String, val kekKeyId: String)

	private fun lockForWrite(id: String): LockedItem =
		jdbc.sql("select id, org_id, scope, secret_ref, status from vault_items where id = :id for update")
			.param("id", id).query { rs, _ ->
				LockedItem(rs.getString(1), rs.getString(2), rs.getString(3), rs.getString(4), rs.getString(5))
			}.optional().orElse(null) ?: throw NotFoundException("no vault item $id")

	private fun loadLatestVersion(vaultItemId: String): VersionSecret? =
		jdbc.sql(
			"""
			select version_no, encrypted_dek, ciphertext_or_blob_ref, kek_key_id
			  from vault_item_versions where vault_item_id = :id order by version_no desc limit 1
			""".trimIndent(),
		).param("id", vaultItemId).query { rs, _ ->
			VersionSecret(rs.getInt(1), rs.getString(2), rs.getString(3), rs.getString(4))
		}.optional().orElse(null)

	private fun requireManage(actor: Actor, scope: String, target: Target) {
		val act = if (scope == "personal") Act.VAULT_PERSONAL_MANAGE else Act.VAULT_ORG_MANAGE
		permissions.require(actor, act, target)
	}

	private fun requireOrg(actor: Actor): String {
		if (!actor.member || actor.orgId == null) throw ForbiddenException(PermissionRules.NOT_MEMBER)
		return actor.orgId
	}

	private fun orgTarget(orgId: String): Target = Target("org", orgId, orgId, owner = facts.ownerOf(orgId))

	private fun validateSecretMaterial(secretRef: String, secretValue: String) {
		if (secretValue.isEmpty() || secretValue.length > MAX_SECRET_CHARS) {
			throw BadRequestException("secret_value must be 1 to $MAX_SECRET_CHARS characters")
		}
		if (secretValue.isBlank()) throw BadRequestException("secret_value must not be blank")
		// DEC-0076: personal subscription setup-tokens must never be stored in the central server vault.
		if (FORBIDDEN_SETUP_TOKEN.containsMatchIn(secretRef) || FORBIDDEN_SETUP_TOKEN.containsMatchIn(secretValue.trim())) {
			throw BadRequestException("개인 구독 setup-token은 중앙 서버 금고에 저장할 수 없다(DEC-0076)")
		}
	}

	private fun validateReason(reason: String): String {
		val clean = reason.trim()
		if (clean.length !in 3..500) throw BadRequestException("사유는 3자 이상 500자 이하로 적는다")
		return clean
	}

	private fun loadItem(id: String): ItemRow? =
		jdbc.sql("$SELECT_ITEM where v.id = :id").param("id", id).query(::mapItem).optional().orElse(null)

	private fun mapItem(rs: java.sql.ResultSet, @Suppress("UNUSED_PARAMETER") rowNum: Int) = ItemRow(
		id = rs.getString(1), orgId = rs.getString(2), scope = rs.getString(3), teamId = rs.getString(4),
		ownerUserId = rs.getString(5), itemKind = rs.getString(6), name = rs.getString(7),
		secretRef = rs.getString(8), status = rs.getString(9), description = rs.getString(10),
		currentVersionNo = rs.getInt(11), kekKeyId = rs.getString(12), createdByUserId = rs.getString(13),
		createdAt = rs.getObject(14, OffsetDateTime::class.java), updatedAt = rs.getObject(15, OffsetDateTime::class.java),
		retiredAt = rs.getObject(16, OffsetDateTime::class.java), revokedAt = rs.getObject(17, OffsetDateTime::class.java),
	)

	private fun toView(row: ItemRow, actorId: String, isOwner: Boolean, isScopedSecurityStaff: Boolean): VaultItemView {
		val canManage = if (row.scope == "personal") row.ownerUserId == actorId else isOwner
		val canRevoke = canManage || isScopedSecurityStaff
		return VaultItemView(
			id = row.id, orgId = row.orgId, scope = row.scope, teamId = row.teamId, ownerUserId = row.ownerUserId,
			itemKind = row.itemKind, name = row.name, secretRef = row.secretRef, status = row.status,
			description = row.description, currentVersionNo = row.currentVersionNo, kekKeyId = row.kekKeyId,
			createdByUserId = row.createdByUserId, createdAt = row.createdAt, updatedAt = row.updatedAt,
			retiredAt = row.retiredAt, revokedAt = row.revokedAt, canManage = canManage, canRevoke = canRevoke,
		)
	}
}

private const val SELECT_ITEM = """
select v.id, v.org_id, v.scope, v.team_id, v.owner_user_id, v.item_kind, v.name, v.secret_ref, v.status, v.description,
       coalesce(lv.version_no, 0), coalesce(lv.kek_key_id, ''), v.created_by_user_id, v.created_at, v.updated_at, v.retired_at, v.revoked_at
  from vault_items v
  left join lateral (
    select version_no, kek_key_id from vault_item_versions where vault_item_id = v.id order by version_no desc limit 1
  ) lv on true
"""
