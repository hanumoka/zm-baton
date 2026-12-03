package io.github.hanumoka.zmbaton.server

import io.github.hanumoka.zmbaton.server.auth.InstallLogin
import org.junit.jupiter.api.Test
import kotlin.test.assertEquals

/** The first account's settings (DEC-0276): each empty one falls back to admin, apart from the other. */
class InstallLoginTest {
	@Test
	fun `empty settings give admin-admin, and each setting is taken on its own`() {
		assertEquals(InstallLogin("admin", "admin", defaultPassword = true), InstallLogin.from(null, null))
		assertEquals(InstallLogin("admin", "admin", defaultPassword = true), InstallLogin.from("  ", ""))
		assertEquals(InstallLogin("hanu", "admin", defaultPassword = true), InstallLogin.from(" hanu ", ""))
		assertEquals(InstallLogin("admin", "my own long password", defaultPassword = false), InstallLogin.from("", "my own long password"))
	}
}
