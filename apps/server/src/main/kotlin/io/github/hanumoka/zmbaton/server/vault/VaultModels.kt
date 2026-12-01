package io.github.hanumoka.zmbaton.server.vault

import com.fasterxml.jackson.annotation.JsonProperty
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

internal data class VaultItemRow(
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
