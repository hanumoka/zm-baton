package io.github.hanumoka.zmbaton.server.gateway

import io.github.hanumoka.zmbaton.server.BadRequestException
import io.github.hanumoka.zmbaton.server.ForbiddenException
import org.springframework.stereotype.Component
import java.net.Inet4Address
import java.net.Inet6Address
import java.net.InetAddress
import java.net.URI
import java.net.UnknownHostException

/** Resolvable DNS lookup abstraction so tests can deterministically exercise SSRF and DNS rebinding cases. */
fun interface GatewayDnsResolver {
	fun resolveAll(host: String): List<InetAddress>
}

@Component
class SystemGatewayDnsResolver : GatewayDnsResolver {
	override fun resolveAll(host: String): List<InetAddress> =
		try {
			InetAddress.getAllByName(host).toList()
		} catch (e: UnknownHostException) {
			throw ForbiddenException("호스트 주소를 해석할 수 없어 외부 요청을 차단했다: $host")
		}
}

/** Parsed IPv4 or IPv6 CIDR block (e.g. `10.0.0.0/8`, `192.168.1.10/32`, `fd00::/8`). */
data class CidrBlock(val network: ByteArray, val prefixLength: Int) {
	fun contains(address: InetAddress): Boolean {
		val candidate = unwrapIpv4Mapped(address.address)
		val net = unwrapIpv4Mapped(network)
		if (candidate.size != net.size) return false
		val fullBytes = prefixLength / 8
		val remBits = prefixLength % 8
		for (i in 0 until fullBytes) {
			if (candidate[i] != net[i]) return false
		}
		if (remBits > 0) {
			val mask = (0xFF shl (8 - remBits)) and 0xFF
			if ((candidate[fullBytes].toInt() and mask) != (net[fullBytes].toInt() and mask)) return false
		}
		return true
	}

	/** Returns true if this CIDR and [other] share at least one IP address. */
	fun overlaps(other: CidrBlock): Boolean {
		val a = unwrapIpv4Mapped(network)
		val b = unwrapIpv4Mapped(other.network)
		if (a.size != b.size) return false
		val commonBits = minOf(prefixLength, other.prefixLength)
		val fullBytes = commonBits / 8
		val remBits = commonBits % 8
		for (i in 0 until fullBytes) if (a[i] != b[i]) return false
		if (remBits > 0) {
			val mask = (0xFF shl (8 - remBits)) and 0xFF
			if ((a[fullBytes].toInt() and mask) != (b[fullBytes].toInt() and mask)) return false
		}
		return true
	}

	companion object {
		fun parse(raw: String): CidrBlock {
			val s = raw.trim()
			val parts = s.split('/', limit = 2)
			if (parts.size != 2 || parts[0].isBlank() || parts[1].isBlank()) {
				throw BadRequestException("CIDR 형식이 올바르지 않다(예: 192.168.10.0/24): $raw")
			}
			val ipText = parts[0].trim()
			if (!isIpLiteral(ipText)) {
				throw BadRequestException("CIDR에는 도메인이 아니라 IP 주소만 적는다: $raw")
			}
			val addr = try {
				InetAddress.getByName(ipText)
			} catch (e: UnknownHostException) {
				throw BadRequestException("CIDR IP를 해석할 수 없다: $raw")
			}
			val bytes = unwrapIpv4Mapped(addr.address)
			val maxBits = bytes.size * 8
			val prefix = parts[1].trim().toIntOrNull()
				?: throw BadRequestException("CIDR 접두 길이는 숫자여야 한다: $raw")
			if (prefix !in 0..maxBits) {
				throw BadRequestException("CIDR 접두 길이는 0..$maxBits 범위여야 한다: $raw")
			}
			// Never allow a wildcard /0 CIDR that would open the entire internet/private space.
			if (prefix == 0) {
				throw BadRequestException("보안상 /0 전체 허용 CIDR은 등록할 수 없다: $raw")
			}
			return CidrBlock(bytes, prefix)
		}

		private fun isIpLiteral(s: String): Boolean {
			val v4 = Regex("^\\d{1,3}(\\.\\d{1,3}){3}$")
			if (v4.matches(s)) return s.split('.').all { it.toIntOrNull()?.let { n -> n in 0..255 } == true }
			return ':' in s && s.all { it in "0123456789abcdefABCDEF:." }
		}

		internal fun unwrapIpv4Mapped(bytes: ByteArray): ByteArray {
			if (bytes.size == 16 &&
				bytes.copyOfRange(0, 10).all { it == 0.toByte() } &&
				bytes[10] == 0xFF.toByte() && bytes[11] == 0xFF.toByte()
			) {
				return bytes.copyOfRange(12, 16)
			}
			return bytes
		}
	}
}

/** Validated egress target with its resolved IP list checked immediately before connecting. */
data class VerifiedEgressTarget(
	val uri: URI,
	val resolvedAddresses: List<InetAddress>,
)

/**
 * SSRF guard for LLM and lightweight web search egress (DEC-0247):
 * - Allows only `http`/`https` without userinfo.
 * - `server_egress` and ALL web search providers block loopback, private, link-local (including cloud
 *   metadata 169.254.169.254), CGNAT, unspecified, and multicast addresses across every resolved IP.
 * - `private_cidr_allowlisted` (owner-configured server/internal Ollama·vLLM only) requires every
 *   resolved IP to match an explicit allowlisted CIDR and still blocks link-local/cloud-metadata IPs.
 * - Automatic HTTP 301/302/307/308 redirect following is forbidden (`Redirect.NEVER` + explicit 3xx refusal).
 */
@Component
class SsrfGuard(private val dns: GatewayDnsResolver) {
	companion object {
		private val LINK_LOCAL_V4 = CidrBlock.parse("169.254.0.0/16")
		private val LINK_LOCAL_V6 = CidrBlock.parse("fe80::/10")
		private val BLOCKED_PUBLIC_EGRESS = listOf(
			CidrBlock.parse("0.0.0.0/8"),
			CidrBlock.parse("10.0.0.0/8"),
			CidrBlock.parse("100.64.0.0/10"),
			CidrBlock.parse("127.0.0.0/8"),
			CidrBlock.parse("169.254.0.0/16"),
			CidrBlock.parse("172.16.0.0/12"),
			CidrBlock.parse("192.0.0.0/24"),
			CidrBlock.parse("192.0.2.0/24"),
			CidrBlock.parse("192.168.0.0/16"),
			CidrBlock.parse("198.18.0.0/15"),
			CidrBlock.parse("198.51.100.0/24"),
			CidrBlock.parse("203.0.113.0/24"),
			CidrBlock.parse("224.0.0.0/4"),
			CidrBlock.parse("240.0.0.0/4"),
			CidrBlock.parse("::/128"),
			CidrBlock.parse("::1/128"),
			CidrBlock.parse("fc00::/7"),
			CidrBlock.parse("fe80::/10"),
			CidrBlock.parse("ff00::/8"),
		)

		fun isMetadataOrLinkLocal(addr: InetAddress): Boolean =
			LINK_LOCAL_V4.contains(addr) || LINK_LOCAL_V6.contains(addr) || addr.isLinkLocalAddress

		fun isBlockedForPublicEgress(addr: InetAddress): Boolean =
			addr.isAnyLocalAddress ||
				addr.isLoopbackAddress ||
				addr.isLinkLocalAddress ||
				addr.isSiteLocalAddress ||
				addr.isMulticastAddress ||
				BLOCKED_PUBLIC_EGRESS.any { it.contains(addr) }

		fun parseAndValidateAllowlistedCidrs(cidrs: List<String>): List<CidrBlock> {
			if (cidrs.isEmpty()) {
				throw BadRequestException("private_cidr_allowlisted 경로에는 허용 CIDR을 하나 이상 적는다")
			}
			val blocks = cidrs.map { CidrBlock.parse(it) }
			// Cloud metadata / link-local ranges can never be allowlisted even by the owner.
			for ((raw, block) in cidrs.zip(blocks)) {
				if (block.overlaps(LINK_LOCAL_V4) || block.overlaps(LINK_LOCAL_V6)) {
					throw BadRequestException("클라우드 메타데이터·링크로컬 대역(169.254.0.0/16, fe80::/10)은 허용 CIDR에 넣을 수 없다: $raw")
				}
			}
			return blocks
		}
	}

	/** Validates basic URL structure at registration time (scheme, host, no userinfo/fragment/query). */
	fun parseBaseUrl(raw: String, allowQuery: Boolean = false): URI {
		val trimmed = raw.trim()
		val uri = try {
			URI.create(trimmed)
		} catch (e: IllegalArgumentException) {
			throw BadRequestException("base_url 형식이 올바르지 않다")
		}
		val scheme = uri.scheme?.lowercase()
		if (scheme != "https" && scheme != "http") {
			throw BadRequestException("base_url은 http 또는 https 주소만 허용한다")
		}
		if (uri.userInfo != null) {
			throw BadRequestException("base_url에 사용자명·비밀번호를 포함할 수 없다. 금고 항목으로 연결한다")
		}
		if (uri.host.isNullOrBlank()) {
			throw BadRequestException("base_url에 호스트 이름이 필요하다")
		}
		if (!allowQuery && uri.rawQuery != null) {
			throw BadRequestException("base_url에 쿼리 문자열(?...)을 넣을 수 없다")
		}
		if (uri.fragment != null) {
			throw BadRequestException("base_url에 #fragment를 넣을 수 없다")
		}
		return uri
	}

	/** Public egress check (`server_egress` LLM and ALL web search providers). Blocks all private/loopback/metadata IPs. */
	fun verifyPublicEgress(uri: URI): VerifiedEgressTarget {
		val checked = parseBaseUrl(uri.toString(), allowQuery = true)
		val resolved = dns.resolveAll(checked.host)
		if (resolved.isEmpty()) throw ForbiddenException("호스트 주소가 해석되지 않아 외부 요청을 차단했다")
		for (addr in resolved) {
			if (isBlockedForPublicEgress(addr)) {
				throw ForbiddenException("SSRF 방어: 사설·루프백·링크로컬·메타데이터 대역(${addr.hostAddress})으로는 요청할 수 없다")
			}
		}
		return VerifiedEgressTarget(checked, resolved)
	}

	/** Private CIDR allowlisted egress check (org owner-only internal Ollama·vLLM). Still blocks link-local/metadata. */
	fun verifyPrivateAllowlistedEgress(uri: URI, allowedCidrs: List<String>): VerifiedEgressTarget {
		val checked = parseBaseUrl(uri.toString())
		val blocks = parseAndValidateAllowlistedCidrs(allowedCidrs)
		val resolved = dns.resolveAll(checked.host)
		if (resolved.isEmpty()) throw ForbiddenException("호스트 주소가 해석되지 않아 사내 로컬 LLM 요청을 차단했다")
		for (addr in resolved) {
			if (isMetadataOrLinkLocal(addr)) {
				throw ForbiddenException("SSRF 방어: 클라우드 메타데이터·링크로컬 대역(${addr.hostAddress})은 차단된다")
			}
			if (blocks.none { it.contains(addr) }) {
				throw ForbiddenException("SSRF 방어: 해석된 IP(${addr.hostAddress})가 허용 CIDR 목록에 없다")
			}
		}
		return VerifiedEgressTarget(checked, resolved)
	}

	/** Rejects HTTP 301/302/307/308 redirects so an upstream cannot bounce into internal/metadata IPs (DEC-0247). */
	fun rejectRedirectStatus(statusCode: Int, targetLabel: String) {
		if (statusCode in 300..399) {
			throw ForbiddenException("SSRF 방어: $targetLabel 응답의 자동 리다이렉트(HTTP $statusCode)는 추적하지 않고 차단한다")
		}
	}
}
