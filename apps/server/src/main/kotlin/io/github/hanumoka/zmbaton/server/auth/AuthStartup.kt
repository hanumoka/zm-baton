package io.github.hanumoka.zmbaton.server.auth

import org.slf4j.LoggerFactory
import org.springframework.beans.factory.annotation.Value
import org.springframework.boot.ApplicationArguments
import org.springframework.boot.ApplicationRunner
import org.springframework.core.env.ConfigurableEnvironment
import org.springframework.jdbc.core.simple.JdbcClient
import org.springframework.scheduling.annotation.Scheduled
import org.springframework.stereotype.Component

/**
 * The first account's name and password from the install settings (zm-docs DEC-0276). An empty setting
 * means the default: `admin` for either. The two are chosen apart, so an installer may set only one.
 */
data class InstallLogin(val login: String, val password: String, val defaultPassword: Boolean) {
	/** Never the password: a log line or an error that prints this object must not carry it. */
	override fun toString(): String = "InstallLogin(login=$login, defaultPassword=$defaultPassword)"

	companion object {
		const val DEFAULT_LOGIN = "admin"
		const val DEFAULT_PASSWORD = "admin"
		const val USERNAME_SETTING = "ZM_BATON_ADMIN_USERNAME"
		const val PASSWORD_SETTING = "ZM_BATON_ADMIN_PASSWORD"

		/**
		 * The two settings as written. `@Value` and `Environment.getProperty` would read `${...}` and
		 * `#{...}` inside the value, and a password may hold either: the account would get another password
		 * than the installer wrote, or the server would not start. So this reads each property source's own
		 * value, in Spring's order (command line, Java system properties, the environment, then files).
		 */
		fun fromSettings(environment: ConfigurableEnvironment): InstallLogin {
			fun raw(name: String): String? = environment.propertySources.firstNotNullOfOrNull { it.getProperty(name)?.toString() }
			return from(raw(USERNAME_SETTING), raw(PASSWORD_SETTING))
		}

		fun from(login: String?, password: String?): InstallLogin {
			val name = login?.trim().orEmpty().ifEmpty { DEFAULT_LOGIN }
			val secret = password.orEmpty()
			return if (secret.isEmpty()) InstallLogin(name, DEFAULT_PASSWORD, true) else InstallLogin(name, secret, false)
		}
	}
}

/**
 * At start in `required` mode:
 *
 * 1. The organisation owner, who is the server administrator, gets a sign-in if they have none yet:
 *    ZM_BATON_ADMIN_USERNAME / ZM_BATON_ADMIN_PASSWORD, or `admin`/`admin` (zm-docs DEC-0276). The
 *    installer signs in at once; no setup token is needed for the first password any more. A password
 *    already set is never touched, so changing the settings later does nothing.
 * 2. The person ZM_BATON_AUTH_SETUP names gets a one-time setup token in the server's own log (a
 *    forgotten password, or another person's first one). Only its hash is stored, it works once and for
 *    24 hours, and the next start replaces it. This is the one place a secret reaches a log, on purpose
 *    (docs/stage1/auth.md).
 *
 * An installer's own password that breaks the password rules stops the start: a server that comes up
 * without the sign-in its installer asked for would only be found out at the login screen.
 */
@Component
class AuthStartup(
	private val settings: AuthSettings,
	private val logins: LoginService,
	private val jdbc: JdbcClient,
	private val environment: ConfigurableEnvironment,
	@Value("\${zm-baton.auth.setup-for:}") private val setupFor: String,
) : ApplicationRunner {
	private val log = LoggerFactory.getLogger(AuthStartup::class.java)

	override fun run(args: ApplicationArguments) {
		val named = setupFor.trim().ifEmpty { null }
		if (!settings.required) {
			if (named != null) log.warn("ZM_BATON_AUTH_SETUP is ignored: this server is in local mode, where nobody signs in")
			return
		}
		val install = InstallLogin.fromSettings(environment)
		for ((person, _) in logins.ownersWithoutPassword()) {
			val made = try {
				logins.createInstallLogin(person, install.login, install.password, install.defaultPassword)
			} catch (e: RuntimeException) {
				throw IllegalStateException(
					"ZM_BATON_ADMIN_USERNAME / ZM_BATON_ADMIN_PASSWORD cannot make the first account: ${e.message}. " +
						"Fix them in deploy/compose/.env (or leave both empty for admin/admin) and start again", e,
				)
			}
			if (!made) continue
			if (install.defaultPassword) {
				log.warn(
					"zm-baton made the first account: sign in as {} with the default password admin. Anyone who knows the default " +
						"can sign in as the server administrator: change it in 「나」 → 「비밀번호 바꾸기」, and before opening this " +
						"server beyond this PC. ZM_BATON_ADMIN_PASSWORD sets your own at the first start instead.",
					install.login,
				)
			} else {
				log.info("zm-baton made the first account {} with the password from ZM_BATON_ADMIN_PASSWORD", install.login)
			}
		}
		if (named != null) {
			val name = jdbc.sql("select display_name from users where id = :id and status = 'active'").param("id", named)
				.query(String::class.java).optional().orElse(null)
			if (name == null) {
				log.warn("ZM_BATON_AUTH_SETUP names {}, which is not an active person; no setup token was made", named)
			} else {
				issue(named, name)
				log.warn("Remove ZM_BATON_AUTH_SETUP once the password is set: while it stays, every start makes a new setup token for {}", named)
			}
		}
	}

	private fun issue(person: String, name: String) {
		val (token, expires) = logins.issueSetupToken(person, "reset")
		log.warn(
			"zm-baton setup token for a new password of {} ({}), valid until {} or its first use; the next start replaces it: {}  " +
				"Open the Web screen and choose 「설정 코드로 비밀번호 정하기」.",
			person, name, expires, token,
		)
	}
}

/**
 * Drops what sign-in leaves behind, once an hour: logins ended or expired 30 days ago, and setup tokens
 * and device logins a day past their end.
 */
@Component
class AuthSweeper(private val jdbc: JdbcClient) {
	@Scheduled(fixedDelayString = "\${zm-baton.auth-sweep-ms:3600000}", initialDelayString = "\${zm-baton.auth-sweep-first-ms:300000}")
	fun sweep() {
		jdbc.sql("delete from web_logins where coalesce(ended_at, expires_at) < now() - interval '30 days'").update()
		jdbc.sql("delete from setup_tokens where expires_at < now() - interval '1 day'").update()
		jdbc.sql("delete from device_logins where expires_at < now() - interval '1 day'").update()
	}
}
