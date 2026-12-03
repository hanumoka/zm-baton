package io.github.hanumoka.zmbaton.server

import io.github.hanumoka.zmbaton.server.auth.InstallLogin
import org.junit.jupiter.api.Test
import org.springframework.core.env.MapPropertySource
import org.springframework.core.env.StandardEnvironment
import kotlin.test.assertEquals
import kotlin.test.assertFalse

/** The first account's settings (DEC-0276): each empty one falls back to admin, apart from the other. */
class InstallLoginTest {
	@Test
	fun `empty settings give admin-admin, and each setting is taken on its own`() {
		assertEquals(InstallLogin("admin", "admin", defaultPassword = true), InstallLogin.from(null, null))
		assertEquals(InstallLogin("admin", "admin", defaultPassword = true), InstallLogin.from("  ", ""))
		assertEquals(InstallLogin("hanu", "admin", defaultPassword = true), InstallLogin.from(" hanu ", ""))
		assertEquals(InstallLogin("admin", "my own long password", defaultPassword = false), InstallLogin.from("", "my own long password"))
	}

	@Test
	fun `a password is read as written, with placeholders and expressions left alone, and never printed`() {
		val written = "#{1+1} \${user.home} \${nothing} pass"
		val environment = StandardEnvironment()
		environment.propertySources.addFirst(MapPropertySource("install", mapOf("ZM_BATON_ADMIN_PASSWORD" to written)))
		val install = InstallLogin.fromSettings(environment)
		assertEquals(InstallLogin("admin", written, defaultPassword = false), install)
		assertFalse(install.toString().contains("pass"))
		val first = StandardEnvironment()
		first.propertySources.addFirst(MapPropertySource("late", mapOf("ZM_BATON_ADMIN_USERNAME" to "later")))
		first.propertySources.addFirst(MapPropertySource("early", mapOf("ZM_BATON_ADMIN_USERNAME" to "earlier")))
		assertEquals("earlier", InstallLogin.fromSettings(first).login)
	}
}
