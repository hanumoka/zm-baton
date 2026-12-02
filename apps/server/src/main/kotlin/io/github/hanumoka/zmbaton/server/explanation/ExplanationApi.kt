package io.github.hanumoka.zmbaton.server.explanation

import io.github.hanumoka.zmbaton.server.MeView
import io.github.hanumoka.zmbaton.server.NotFoundException
import io.github.hanumoka.zmbaton.server.RelayService
import io.github.hanumoka.zmbaton.server.permission.Act
import io.github.hanumoka.zmbaton.server.permission.Permissions
import org.springframework.http.HttpHeaders
import org.springframework.http.HttpStatus
import org.springframework.web.bind.annotation.GetMapping
import org.springframework.web.bind.annotation.PathVariable
import org.springframework.web.bind.annotation.PostMapping
import org.springframework.web.bind.annotation.PutMapping
import org.springframework.web.bind.annotation.RequestBody
import org.springframework.web.bind.annotation.RequestHeader
import org.springframework.web.bind.annotation.RequestParam
import org.springframework.web.bind.annotation.ResponseStatus
import org.springframework.web.bind.annotation.RestController

/**
 * REST endpoints for ExplanationCard, 2-tier understanding checks, unified debt ledger,
 * and per-user home view preference (V20, DEC-0246, DEC-0248).
 *
 * Strictly enforces DEC-0092 §4: no admin/manager endpoint exists to read another user's
 * `understanding_checks`; only `/api/v1/me/understanding-checks` returns the caller's own history.
 */
@RestController
class ExplanationApi(
	private val explanations: ExplanationService,
	private val debtLedger: DebtLedgerService,
	private val relays: RelayService,
	private val permissions: Permissions,
) {
	@PostMapping("/api/v1/explanations")
	@ResponseStatus(HttpStatus.CREATED)
	fun create(
		@RequestHeader(HttpHeaders.AUTHORIZATION, required = false) authorization: String?,
		@RequestBody body: CreateExplanationIn,
	): ExplanationCardView {
		val me = permissions.person(authorization, "create an explanation card")
		when {
			body.reviewItemId != null -> permissions.require(me, Act.REVIEW_DECIDE, permissions.review(body.reviewItemId.trim()))
			body.workItemId != null -> permissions.require(me, Act.WORK_CHANGE, permissions.workItem(body.workItemId.trim()))
			else -> permissions.require(me, Act.WORK_CREATE)
		}
		return explanations.createOrRefresh(body, me)
	}

	@GetMapping("/api/v1/explanations/{id}")
	fun get(
		@PathVariable id: String,
		@RequestHeader(HttpHeaders.AUTHORIZATION, required = false) authorization: String?,
	): ExplanationCardView {
		val me = permissions.person(authorization, "read an explanation card", Act.READ)
		return explanations.get(id, me)
	}

	@GetMapping("/api/v1/explanations/by-review/{reviewId}")
	fun byReview(
		@PathVariable reviewId: String,
		@RequestHeader(HttpHeaders.AUTHORIZATION, required = false) authorization: String?,
	): ExplanationCardView {
		val me = permissions.person(authorization, "read an explanation card for a review", Act.READ)
		return explanations.latestForReview(reviewId, me)
			?: throw NotFoundException("no explanation card for review $reviewId")
	}

	@GetMapping("/api/v1/explanations/by-work/{workId}")
	fun byWork(
		@PathVariable workId: String,
		@RequestHeader(HttpHeaders.AUTHORIZATION, required = false) authorization: String?,
	): List<ExplanationCardView> {
		val me = permissions.person(authorization, "list explanation cards for a work item", Act.READ)
		return explanations.listForWork(workId, me)
	}

	@PostMapping("/api/v1/explanations/{id}/confirm")
	fun confirm(
		@PathVariable id: String,
		@RequestHeader(HttpHeaders.AUTHORIZATION, required = false) authorization: String?,
		@RequestBody(required = false) body: ConfirmUnderstandingIn?,
	): ConfirmUnderstandingOut {
		val me = permissions.person(authorization, "confirm understanding of an explanation card", Act.READ)
		return explanations.confirmUnderstanding(id, body ?: ConfirmUnderstandingIn(), me)
	}

	/** Owner-only personal understanding history; never exposes another person's checks (DEC-0092 §4). */
	@GetMapping("/api/v1/me/understanding-checks")
	fun myChecks(
		@RequestHeader(HttpHeaders.AUTHORIZATION, required = false) authorization: String?,
		@RequestParam(defaultValue = "50") limit: Int,
	): List<UnderstandingCheckView> {
		val me = permissions.person(authorization, "read my understanding checks", Act.READ)
		return explanations.myUnderstandingChecks(me, limit)
	}

	@GetMapping("/api/v1/debt")
	fun listDebt(
		@RequestHeader(HttpHeaders.AUTHORIZATION, required = false) authorization: String?,
		@RequestParam(required = false) status: String?,
		@RequestParam(name = "debt_kind", required = false) debtKind: String?,
		@RequestParam(name = "project_id", required = false) projectId: String?,
		@RequestParam(defaultValue = "100") limit: Int,
	): List<DebtLedgerItemView> {
		val me = permissions.person(authorization, "list debt ledger items", Act.READ)
		return debtLedger.list(me, status, debtKind, projectId, limit)
	}

	@GetMapping("/api/v1/debt/summary")
	fun debtSummary(
		@RequestHeader(HttpHeaders.AUTHORIZATION, required = false) authorization: String?,
		@RequestParam(name = "project_id", required = false) projectId: String?,
	): DebtSummaryView {
		val me = permissions.person(authorization, "read debt ledger summary", Act.READ)
		return debtLedger.summary(me, projectId)
	}

	@PostMapping("/api/v1/debt")
	@ResponseStatus(HttpStatus.CREATED)
	fun createDebt(
		@RequestHeader(HttpHeaders.AUTHORIZATION, required = false) authorization: String?,
		@RequestBody body: CreateDebtIn,
	): DebtLedgerItemView {
		val me = permissions.person(authorization, "record a debt item", Act.WORK_CREATE)
		return debtLedger.create(body, me)
	}

	@PostMapping("/api/v1/debt/{id}/status")
	fun updateDebtStatus(
		@PathVariable id: String,
		@RequestHeader(HttpHeaders.AUTHORIZATION, required = false) authorization: String?,
		@RequestBody body: DebtStatusIn,
	): DebtLedgerItemView {
		val me = permissions.person(authorization, "update a debt item status", Act.REVIEW_DECIDE)
		return debtLedger.updateStatus(id, body, me)
	}

	/** Option D start-screen preference (DEC-0246 §4): also aliased at /api/v1/users/me/preferences. */
	@PutMapping("/api/me/home-view", "/api/v1/users/me/preferences")
	fun setHomeView(
		@RequestHeader(HttpHeaders.AUTHORIZATION, required = false) authorization: String?,
		@RequestBody body: HomeViewPrefIn,
	): MeView {
		val me = permissions.person(authorization, "update my start screen preference", Act.READ)
		explanations.setHomeViewPref(me.person!!, body.homeViewPref)
		return relays.me(me.person)
	}
}
