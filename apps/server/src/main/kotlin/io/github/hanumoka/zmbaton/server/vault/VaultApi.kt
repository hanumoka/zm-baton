package io.github.hanumoka.zmbaton.server.vault

import com.fasterxml.jackson.annotation.JsonProperty
import io.github.hanumoka.zmbaton.server.auth.Access
import io.github.hanumoka.zmbaton.server.auth.AccessKind
import io.github.hanumoka.zmbaton.server.permission.Permissions
import org.springframework.http.CacheControl
import org.springframework.http.HttpHeaders
import org.springframework.http.HttpStatus
import org.springframework.http.ResponseEntity
import org.springframework.web.bind.annotation.DeleteMapping
import org.springframework.web.bind.annotation.GetMapping
import org.springframework.web.bind.annotation.PathVariable
import org.springframework.web.bind.annotation.PostMapping
import org.springframework.web.bind.annotation.RequestBody
import org.springframework.web.bind.annotation.RequestHeader
import org.springframework.web.bind.annotation.RequestMapping
import org.springframework.web.bind.annotation.ResponseStatus
import org.springframework.web.bind.annotation.RestController

data class CreateVaultItemRequest(
	val scope: String = "personal",
	@JsonProperty("team_id") val teamId: String? = null,
	@JsonProperty("item_kind") val itemKind: String = "secret",
	val name: String = "",
	@JsonProperty("secret_ref") val secretRef: String = "",
	val description: String = "",
	@JsonProperty("secret_value") val secretValue: String = "",
)

data class RotateVaultItemRequest(
	@JsonProperty("secret_value") val secretValue: String = "",
)

data class VaultReasonRequest(
	val reason: String = "",
)

data class GrantSecurityStaffRequest(
	@JsonProperty("user_id") val userId: String = "",
)

/**
 * Person-only REST endpoints for the built-in AES-256-GCM vault (DEC-0247).
 * Every endpoint requires a signed-in person (`AccessKind.PERSON`, CSRF protected in required mode).
 */
@RestController
@RequestMapping("/api/vault")
class VaultController(
	private val vault: VaultService,
	private val permissions: Permissions,
) {
	@GetMapping("/items")
	@Access(AccessKind.PERSON)
	fun list(@RequestHeader(HttpHeaders.AUTHORIZATION, required = false) authorization: String?): VaultListView {
		val actor = permissions.person(authorization, "금고 목록 보기")
		return vault.list(actor.id)
	}

	@PostMapping("/items")
	@ResponseStatus(HttpStatus.CREATED)
	@Access(AccessKind.PERSON)
	fun create(
		@RequestHeader(HttpHeaders.AUTHORIZATION, required = false) authorization: String?,
		@RequestBody body: CreateVaultItemRequest,
	): VaultItemView {
		val actor = permissions.person(authorization, "금고 항목 등록")
		return vault.create(
			actor.id,
			CreateVaultItemInput(
				scope = body.scope,
				teamId = body.teamId,
				itemKind = body.itemKind,
				name = body.name,
				secretRef = body.secretRef,
				description = body.description,
				secretValue = body.secretValue,
			),
		)
	}

	@GetMapping("/items/{id}")
	@Access(AccessKind.PERSON)
	fun detail(
		@RequestHeader(HttpHeaders.AUTHORIZATION, required = false) authorization: String?,
		@PathVariable id: String,
	): VaultItemDetailView {
		val actor = permissions.person(authorization, "금고 항목 보기")
		return vault.detail(actor.id, id)
	}

	@PostMapping("/items/{id}/rotate")
	@Access(AccessKind.PERSON)
	fun rotate(
		@RequestHeader(HttpHeaders.AUTHORIZATION, required = false) authorization: String?,
		@PathVariable id: String,
		@RequestBody body: RotateVaultItemRequest,
	): VaultItemView {
		val actor = permissions.person(authorization, "금고 키 회전")
		return vault.rotate(actor.id, id, body.secretValue)
	}

	@PostMapping("/items/{id}/retire")
	@Access(AccessKind.PERSON)
	fun retire(
		@RequestHeader(HttpHeaders.AUTHORIZATION, required = false) authorization: String?,
		@PathVariable id: String,
	): VaultItemView {
		val actor = permissions.person(authorization, "금고 항목 폐기")
		return vault.retire(actor.id, id)
	}

	@PostMapping("/items/{id}/revoke")
	@Access(AccessKind.PERSON)
	fun revoke(
		@RequestHeader(HttpHeaders.AUTHORIZATION, required = false) authorization: String?,
		@PathVariable id: String,
		@RequestBody body: VaultReasonRequest,
	): VaultItemView {
		val actor = permissions.person(authorization, "금고 항목 긴급 철회")
		return vault.revoke(actor.id, id, body.reason)
	}

	@PostMapping("/items/{id}/reveal")
	@Access(AccessKind.PERSON)
	fun reveal(
		@RequestHeader(HttpHeaders.AUTHORIZATION, required = false) authorization: String?,
		@PathVariable id: String,
		@RequestBody body: VaultReasonRequest,
	): ResponseEntity<VaultRevealView> {
		val actor = permissions.person(authorization, "금고 원문 열람")
		val revealed = vault.reveal(actor.id, id, body.reason)
		return ResponseEntity.ok()
			.cacheControl(CacheControl.noStore().mustRevalidate())
			.header(HttpHeaders.PRAGMA, "no-cache")
			.body(revealed)
	}

	@PostMapping("/items/{id}/security-staff")
	@ResponseStatus(HttpStatus.CREATED)
	@Access(AccessKind.PERSON)
	fun grantSecurityStaff(
		@RequestHeader(HttpHeaders.AUTHORIZATION, required = false) authorization: String?,
		@PathVariable id: String,
		@RequestBody body: GrantSecurityStaffRequest,
	): VaultSecurityStaffView {
		val actor = permissions.person(authorization, "금고 긴급 철회 담당자 지정")
		return vault.grantSecurityStaff(actor.id, id, body.userId)
	}

	@DeleteMapping("/items/{id}/security-staff/{userId}")
	@ResponseStatus(HttpStatus.NO_CONTENT)
	@Access(AccessKind.PERSON)
	fun revokeSecurityStaff(
		@RequestHeader(HttpHeaders.AUTHORIZATION, required = false) authorization: String?,
		@PathVariable id: String,
		@PathVariable userId: String,
	) {
		val actor = permissions.person(authorization, "금고 긴급 철회 담당자 해제")
		vault.revokeSecurityStaff(actor.id, id, userId)
	}
}
