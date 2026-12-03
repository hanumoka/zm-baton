# PR #61 독립 검토 — 최초 설치 관리자 로그인

**판정은 병합 막음이다.** 설치자가 정한 유효한 비밀번호가 Spring 설정식으로 해석될 수 있고, 빈 설치를 검증하는 기존 브라우저 시험은 새 서버에서 첫 단언부터 실패한다.

## 검토 대상과 독립성

- 적용 기준은 `AGENTS.md`와 zm-baton 검토 기준 v0.5다. `work/first-install-default-admin`의 `d432c3acd120e26df1ba1fd4c43d88a485485bb6`를 공통 조상 `45d75d6fa88ff7b0713a88b8fc6834f45f3b16c3`부터 검토했다. `git diff origin/main...HEAD`의 변경 파일은 14개다.
- 검토자는 Codex CLI 0.173.0, GPT-6, 독립 읽기 전용 검토자다. 검토 세션 번호는 `01a23af1-9b08-7161-b4e1-f53e3a8ed345`로 실행 환경의 `CODEX_THREAD_ID`와 `CODEX_SESSION_ID`가 일치했다. 작성자는 요청에서 식별한 Claude Code이고 대상 커밋에도 Claude Opus 5.5 공동 작성 표시가 있다. 검토는 별도 Codex 실행 세션에서 했다. 작성자의 세션 번호는 제공되지 않아 번호 자체를 대조하지 못했다.
- DEC-0276의 수락 조건은 검토 요청에 적힌 소유자 결정에 따랐다. 기본 비밀번호 예외를 그대로 적용했고, 관리자 이전 정책 변경은 검토 범위 밖이다.

## 지적

아래에서 Kotlin 파일명은 각각 해당 이름의 서버 소스 파일을 가리킨다.

| 번호 | 위치 | 검토 항목 | 심각도 · 확신 | 병합 막음 | 근거와 필요한 변경 |
|---|---|---|---|---|---|
| 1 | `AuthStartup.kt:50`, `apps/server/src/main/resources/application.properties:16` | 1, 5 | 높음 · 높음 | 예 | 비밀번호를 생성자 `@Value`로 주입한다. Spring은 속성을 치환한 문자열에 다시 빈 표현식 평가를 적용한다. 비밀번호 규칙이 허용하는 문자열 안에도 표현식 구문이 들어갈 수 있어, 사용자가 입력한 원문과 다른 값을 해시하거나 빈 생성이 실패한다. 주입이 `run`보다 먼저여서 기존 계정이나 local 모드의 조기 반환도 이 실패를 막지 못한다. 설치 비밀번호를 표현식 평가 없이 원문으로 읽고, 특수문자가 들어간 유효한 합성 비밀번호로 실제 설정 경계부터 로그인까지 확인해야 한다. 근거는 로컬 Spring 7.0.9 바이트코드에서 확인한 `DefaultListableBeanFactory`의 `resolveEmbeddedValue` → `evaluateBeanDefinitionString` 호출과 `StandardBeanExpressionResolver`의 템플릿 파싱이다. |
| 2 | `docs/stage1/server-administration.md:68`, `tests/browser/server_admin.py:19`, `tests/browser/server_admin.py:53` | 1, 7, 12 | 중간 · 높음 | 예 | 문서의 빈 DB 검증은 여전히 최초 설정 토큰을 요구한다. 시험은 첫 요청에서 `setup_pending == true`를 단언하고 설정 코드 입력란을 찾는다. 새 서버는 시작 시 소유자 비밀번호를 만들어 이 값이 false다. 복구 토큰을 따로 발급해도 이 단언은 실패한다. 시험과 실행 절차를 설치 계정 로그인으로 바꾸고, 이후의 조직 초기화·권한 검증까지 이어지는지 확인해야 한다. |
| 3 | `AuthApi.kt:123`, `AuthApi.kt:124` | 1, 2 | 중간 · 높음 | 예 | 기존 `GET /api/auth/state`는 local 모드에서도 현재 사람이 관리자이고 조직 초기화 전이면 `server_setup_pending=true`를 반환했다. 새 코드는 `settings.required`를 기존 필드 계산에도 적용해 같은 설치에서 false를 반환한다. 웹은 이미 `AuthGate.tsx:66`에서 모드를 확인한다. 기존 필드 계산을 보존하고 새 `first_install`에만 필요한 조건을 적용한 뒤 local 응답을 검증해야 한다. |
| 4 | `AuthApi.kt:123`, `apps/web/src/auth/Login.tsx:78`, `AuthRequiredTests.kt:99` | 1, 7, 12 | 중간 · 높음 | 아니오 | 기존 소유자가 이미 비밀번호를 정했고 조직 초기화만 남은 설치에서도 익명 응답의 `first_install`이 true다. 서버는 기존 암호를 보존하는데 화면은 설치 설정값이나 기본값으로 로그인하라고 한다. 기존 설치에는 기존 아이디·비밀번호를 사용한다는 조건을 안내할 수 있다. 서버 시험도 현재는 키 존재만 보므로 초기화 전후의 값까지 확인하는 편이 좋다. |
| 5 | `docs/stage1/server-administration.md:14`, `apps/web/src/auth/AuthGate.tsx:66` | 12 | 낮음 · 높음 | 아니오 | 문서는 로그인 직후 2단계에서 「나」를 열어 비밀번호를 바꾸라고 한다. 실제로는 조직 초기화를 마쳐야 「나」가 열린다. `docs/stage1/auth.md:63`의 순서대로 3단계 뒤에 비밀번호 변경을 안내하면 된다. |

## 확인한 경로와 검증 결과

- `AuthStartup.kt:56`과 `Logins.kt:268`에서 local 조기 반환과 비밀번호가 없는 활성 소유자 조회를 확인했다. 설치자 지정값은 기존 `validate`를 거친다. 기본값도 로그인 이름 형식을 검사한다. 규칙 위반 예외는 시작 러너 밖으로 전파된다.
- `Logins.kt:243`에서 사람 행을 잠그고 `ON CONFLICT (user_id) DO NOTHING`으로 삽입한다. 삽입 성공 때만 같은 트랜잭션에서 종전 토큰을 폐기하고 감사를 남긴다. 토큰 사용과 발급도 같은 사람 행을 먼저 잠근다(`Logins.kt:145`, `Logins.kt:210`). 동시 시작으로 기존 암호 해시를 덮어쓰는 경로는 발견하지 못했다.
- `AuthStartup.kt:88`의 명시적 복구는 설치 처리가 끝난 뒤 새 토큰을 발급한다. 구성원용 발급·사용 경로는 유지된다. 새 정상 시작 로그에는 로그인 이름과 기본값 사용 여부가 나오며 설치자가 지정한 비밀번호 인수는 없다. 설치 감사에는 `install_default` 또는 `install_setting`만 추가된다. 명시적 복구 토큰은 설계대로 서버 로그에 나온다. 설정 주입 실패 시 로그는 실행 검증하지 않았다.
- Windows, Git 2.53.0.windows.2에서 `git merge-base origin/main HEAD`와 `git diff --check origin/main...HEAD`를 확인했다. 후자는 지적 없이 종료했다. 웹 변경은 기존 양식과 CSS 클래스를 재사용한다.
- Node.js v24.16.0, Vitest 5.0.3에서 `apps/web`의 `node node_modules/vitest/vitest.mjs run src/auth.test.tsx --no-cache`는 설정 로딩 중 `spawn EPERM`으로 종료했다. `--configLoader runner --pool threads`로 재시도했으나 `require is not defined`로 종료했다. 두 번 모두 테스트 본문 실행 전이다.

## 고도화 후보와 부채 후보

- **고도화 후보** · `AuthStartup.kt:15`의 `InstallLogin`은 비밀번호를 담는 Kotlin 데이터 클래스여서 자동 생성된 `toString()`에 원문이 포함된다. 현재 운영 호출부에서 객체 전체를 기록하는 곳은 발견하지 못했다. 이후 진단 로그 추가에 대비해 문자열 표현에서 비밀번호를 제외할 수 있다. 검토 항목 5, 심각도 낮음, 확신 높음, 병합 막음 없음.
- 별도 구조 부채 후보는 없다.

## 소유자 호출과 확인하지 않은 것

- **조건 1 해당**. 인증 경로에 `apps/server/src/main/kotlin/io/github/hanumoka/zmbaton/server/auth/` 아래의 `AuthApi.kt`, `AuthStartup.kt`, `Logins.kt`와 `apps/web/src/auth/Login.tsx`가 걸린다.
- **조건 2 해당**. 배포 설정 경로인 `apps/server/src/main/resources/application.properties`, `deploy/compose/.env.example`, `deploy/compose/compose.yaml`이 걸린다. DB 마이그레이션 변경은 없다. 조건 3은 해당하지 않으며, 조건 4·5에 해당하는 이견이나 면제 요청은 접수되지 않았다.
- PR 본문의 여덟 항목, 소유자 호출 칸·결정 댓글, 원격 최신 커밋과 CI는 **확인 못 함**. `gh pr view 61 -R hanumoka/zm-baton --json headRefOid,body,comments`가 네트워크 연결 거부로 종료했다.
- 서버 Gradle 시험, PostgreSQL 동시 기동, Docker Compose, 실제 브라우저 시험은 이 검토에서 실행하지 않았다. 기존 로컬 JUnit XML에는 `AuthRequiredTests` 8건 성공으로 기록돼 있으나 검토자가 대상 커밋에서 다시 실행한 결과로 세지 않았다. 비공개 DEC-0276 원문, 설치자의 실제 환경 파일, 운영 DB와 로그는 열지 않았다.

**최종 판정 — 병합 막음**


## 재검토 — 7999ca2

**판정은 병합 막음이다.** 이전 지적 1~5는 각각 해소됐다. 새 로그인에서 비밀번호 전송 대상, 터미널 판별과 에코 복원에 결함이 있고, 수정된 브라우저 시험이 기존 후속 시험에 넘기는 계정 자료도 깨졌다.

- 검토자 · Codex CLI 0.173.0 / GPT-6 / 독립 읽기 전용 검토자 / 세션 `01a23b04-bc56-7413-8dbc-e8900568b052`. 실행 환경의 `CODEX_THREAD_ID`와 `CODEX_SESSION_ID`가 일치한다. 두 구현 커밋에는 Claude Opus 5.5 공동 작성 표시가 있다. 이번 Codex 세션은 구현에 참여하지 않았으며 작성 세션 번호는 제공받지 못했다.
- 적용 기준 · `AGENTS.md`, zm-baton 검토 기준 v0.5. PR #61의 검토 커밋은 `7999ca2ed82f685bc314e34ae7a3bd2997f87e16`, 공통 조상은 `45d75d6fa88ff7b0713a88b8fc6834f45f3b16c3`이다. 이전 검토 뒤의 `git diff d432c3a..HEAD`를 읽었다. CLI 수락 조건은 요청에 명시한 2026-12-03 소유자 결정을 적용했다.

### 이전 지적의 처리

| 번호 | 결과 | 근거 |
|---|---|---|
| 1 | 해소 | `AuthStartup.kt:33`에서 속성 소스를 우선순위 순서로 직접 읽는다. 설치 비밀번호에 대한 설정식 평가 경로가 사라졌다. `InstallLoginTest.kt:21`은 특수문자 원문 보존을 검사한다. 해당 문자열로 실제 HTTP 로그인까지 이어지는 단일 통합 시험은 확인하지 못했다. |
| 2 | 해소 | `tests/browser/server_admin.py:56`에서 빈 설치 상태를 확인한 뒤 설치 계정으로 로그인하고 조직 초기화와 권한 검증까지 이어간다. `docs/stage1/server-administration.md:68`도 같은 절차다. 후속 시험의 계정 인계 문제는 아래 6번이다. |
| 3 | 해소 | `AuthApi.kt:123`에서 기존 관리자 초기화 상태 계산을 복원하고 `first_install`만 required 모드로 한정했다. `AuthLocalTests.kt:63`은 DB 상태와 local 응답을 대조한다. |
| 4 | 해소 | `apps/web/src/auth/Login.tsx:80`이 기존 계정에는 기존 아이디·비밀번호를 쓰라고 안내한다. `ServerAdministrationTests.kt:69`와 `ServerAdministrationTests.kt:78`은 조직 초기화 전후 익명 응답을 확인한다. |
| 5 | 해소 | `docs/stage1/server-administration.md:16`과 `apps/web/src/auth/Login.tsx:81`이 모두 조직 설정을 마친 뒤 「나」에서 비밀번호를 바꾸도록 안내한다. |

이전 고도화 후보도 해소됐다. `AuthStartup.kt:18`의 명시적 `toString()`은 비밀번호 필드를 출력하지 않는다.

### 새 지적

| 번호 | 위치 | 검토 항목 | 심각도 · 확신 | 병합 막음 | 근거와 수정 확인 기준 |
|---|---|---|---|---|---|
| 6 | `tests/browser/server_admin.py:93`, `tests/browser/server_admin.py:118`, `tests/browser/admin_recovery.py:27`, `tests/browser/admin_recovery.py:42` | 1, 5, 7 | 중간 · 높음 | 예 | 생산자가 설치 관리자 계정을 파일에 쓰는데 소비자는 `preview-owner`만 받는다. 기본 설치라면 첫 단언에서 멈춘다. 관리자 이름을 맞춰도 구성원에게 별도 난수 비밀번호를 설정해 놓고 소비자는 관리자 비밀번호로 구성원 로그인을 시도한다. 설치자가 준 비밀번호까지 증거 폴더에 평문 복사된다. 두 시험이 각 계정의 시험용 자격 정보를 일관되게 사용하고, 빈 설치에서 두 시험을 이어 실행할 수 있어야 한다. |
| 7 | `apps/agent/internal/session/client.go:44`, `client.go:158`, `client.go:175`, `apps/agent/internal/session/auth.go:68` | 1, 5 | 높음 · 높음 | 예 | 로그인 전용 클라이언트에 리디렉션 대상 제한이 없다. 307·308에서는 재전송 가능한 JSON 본문에 담긴 비밀번호가 다른 출처로 넘어갈 수 있다. 등록·로그아웃 시의 사용자 정의 CSRF 헤더도 리디렉션에 복사된다. 쿠키 저장소는 쿠키의 도메인·경로·보안 속성을 따르지만 같은 호스트의 포트를 구분하지 않는다. 사용자가 지정한 서버에서만 인증을 수행하도록 스킴·호스트·포트가 바뀌는 이동을 차단하고, 합성 자료로 목적지에 인증 정보가 도달하지 않음을 검사해야 한다. [Go HTTP 클라이언트의 리디렉션 처리](https://go.dev/src/net/http/client.go) |
| 8 | `apps/agent/cmd/zm-baton/terminal_other.go:13`, `login_password.go:42`, `login_password.go:56` | 1, 7 | 중간 · 높음 | 예 | Unix의 `/dev/null`도 문자 장치다. 표준 입력이 여기에 연결된 자동 실행은 코드 승인으로 전환되지 않고 아이디에서 EOF로 실패한다. `--user`를 주면 `stty`에서 실패한다. 실제 터미널 속성을 조회해 판별하고 파일·파이프·`/dev/null`에서 코드 흐름을 확인해야 한다. |
| 9 | `apps/agent/cmd/zm-baton/login_password.go:65`, `login_password.go:80`, `login_password.go:97`, `terminal_other.go:25`, `terminal_windows.go:28` | 1, 5, 7 | 중간 · 높음 | 예 | 프롬프트를 먼저 표시한 뒤 에코를 끈다. 빠른 입력은 그대로 표시될 수 있다. 두 OS 모두 에코를 끈 뒤에 Ctrl+C 처리를 등록하고, 정상 경로에서는 복원 전에 처리를 해제한다. 이 사이에 종료되면 셸에 에코가 꺼진 채 남는다. Unix는 원래 에코가 꺼져 있어도 무조건 켠다. Windows는 원래 모드를 저장한다. 입력을 요청하기 전에 보호를 설치하고, 원래 모드를 복원한 뒤 해제해야 한다. 양쪽 콘솔에서 정상 입력과 Ctrl+C 후 상태를 확인해야 한다. |

### 확인한 동작과 고도화 후보

- `login_password.go:20`과 `auth.go:198`에서 비밀번호 읽기는 required 모드 확인 뒤에 일어난다. `--web`은 코드 흐름을 선택하고, 파이프는 `--password-stdin`을 명시한 경우에만 비밀번호 첫 줄을 제공한다. 이 옵션에는 `--user`가 필요하며 `--web`과 함께 쓰면 오류다. 비밀번호의 앞뒤 공백은 보존한다. 비밀번호용 명령행 인수는 없으며 정상 성공 출력과 저장 설정에는 사람 비밀번호·로그인 쿠키·CSRF 값이 없다.
- `SessionApi.kt:138`의 기기 등록은 인증된 사람을 사용한다. `AuthApi.kt:151`의 재발급은 기기 권한도 확인한다. `auth.go:241`은 404·405에서만 새 기기를 등록한다. 403은 호출자에게 반환하고, `main.go:218`에서 기존 설정 저장 전에 종료한다. `auth.go:258`은 잘못된 비밀번호 등 로그인 4xx를 사람 로그인 오류로 보고해 기기 토큰 갱신 안내와 혼동하지 않는다.
- **고도화 후보 · 중간 · 확신 높음 · 병합 막음 없음.** `auth.go:269`는 로그인 성공 뒤 기기 등록·재발급이 실패해도 별도 5초 컨텍스트로 로그아웃을 시도한다. `auth.go:272`는 로그아웃 실패를 버려 서버에 세션이 남아도 사용자가 알 수 없다. 또한 쿠키 수신 뒤 로그인 응답 해석이나 CSRF 확인이 실패하면 이 정리가 등록되기 전이다. 발급된 기기 토큰은 보존하면서 정리 실패를 별도로 알리고, 등록 실패·재발급 403에서도 로그아웃을 시도하는지 시험할 수 있다.
- **고도화 후보 · 중간 · 확신 높음 · 병합 막음 없음.** `client.go:38`은 루프백 밖에서도 최초 서버 URL로 평문 HTTP를 받는다. 실제 원격 사용 전 비밀번호 로그인에는 루프백 예외와 HTTPS 요구를 적용할 수 있다. `login_password.go:30`에서는 스크립트용 `--password-stdin`을 실제 터미널에서 써도 그대로 읽어 에코가 켜진다. 터미널 입력이면 같은 숨김 처리를 적용하거나 파이프가 필요하다고 안내할 수 있다.
- `internal/session/auth_test.go:244`와 `cmd/zm-baton/auth_test.go:186`은 정상 등록·재발급, 쿠키와 CSRF를 요구하는 기기 요청, 잘못된 비밀번호, 출력과 파이프 입력을 다룬다. 기존 코드 승인·거절·만료 시험도 남아 있다. 로그아웃 모의 서버는 CSRF만 확인한다. 위 지적을 막는 실제 콘솔 시험, 리디렉션 범위 시험, 등록 실패 뒤 정리 시험은 찾지 못했다. 별도 구조 부채 후보는 없다.

### 검증 범위와 소유자 호출

- 검토자가 직접 확인한 것은 Windows, Git 2.53.0.windows.2에서의 커밋·공통 조상·변경 경로, `git diff --check d432c3a..HEAD` 통과와 위 코드·시험 대조다.
- 작성자가 보고한 결과는 서버 시험 4개 클래스 18건 통과, 웹 `auth.test.tsx` 11건 통과와 `tsc` 성공, Linux `golang:1.27`에서 `go vet ./...`·`go test ./...` 통과, Windows 교차 빌드 성공이다. 빈 required 서버의 `server_admin.py` 통과, Windows CLI의 표준 입력 로그인·상태 확인, 잘못된 비밀번호 종료 코드 1, 파이프의 코드 흐름 전환도 작성자의 실행 결과다.
- 이 세션에서 서버·웹·Go·브라우저 시험을 다시 실행하지 않았다. 로컬 PATH에 Go가 없고 Docker 엔진 접근은 거부됐다. Windows·Unix 실제 콘솔에서 비밀번호 입력과 Ctrl+C 복원, 두 브라우저 시험의 연속 실행도 미검증이다. 이전 지적의 해소와 새 지적의 근거는 정적 경로와 위에 구분한 작성자 결과다.
- **조건 1 해당.** PR 전체에서 서버 `auth/AuthApi.kt`, `auth/AuthStartup.kt`, `auth/Logins.kt`와 `apps/web/src/auth/Login.tsx`가 인증 경로에 걸린다. **조건 2 해당.** `apps/server/src/main/resources/application.properties`, `deploy/compose/.env.example`, `deploy/compose/compose.yaml`이 배포 설정 경로에 걸린다. DB 마이그레이션 변경은 없다. 조건 3은 해당하지 않으며 조건 4·5의 이견이나 면제 요청은 확인되지 않았다.
- 소유자 결정 댓글·PR 본문의 여덟 항목·원격 최신 커밋·CI는 확인하지 못했다. `gh pr view 61`은 네트워크 연결 거부로 끝났다. 요청에 적힌 CLI 기능 결정과 PR 병합 결정은 별개다. 기본 관리자 비밀번호 정책과 DEC-0276 7항의 관리자 이전 정책은 요청대로 판정 범위에서 제외했다.

**최종 판정 — 병합 막음**

## 3차 검토 — b75d88e

**판정은 병합 막음이다.** 새 설치에서 두 브라우저 시험이 계정을 주고받는 문제는 해소됐다. 다만 기존 미리보기의 복원 시험은 새 검사에서 중단된다. Unix에서는 터미널 속성 조회 실패와 에코 변경 도중의 중단을 구별하지 못하는 경로가 남았다.

- 검토자 · Codex CLI 0.173.0 / GPT-6 / 독립 검토자 / 세션 `01a23b0d-397c-7d93-a41c-3f04f8f03bb6`. 실행 환경의 `CODEX_THREAD_ID`와 `CODEX_SESSION_ID`가 일치한다. 구현 커밋에는 Claude Opus 5.5 공동 작성 표시가 있고 이번 Codex 세션은 구현에 참여하지 않았다. 작성 세션 번호는 제공받지 못했다.
- 적용 기준 · `AGENTS.md`, zm-baton 검토 기준 v0.5. PR #61의 검토 대상은 `b75d88e73fc0db4d22c2f5ee162aeff483afa3ec`, 공통 조상은 `45d75d6fa88ff7b0713a88b8fc6834f45f3b16c3`이다. 수정 범위는 `git diff 7999ca2..HEAD`로 확인했다. 아래 Go 파일에서 `auth.go`는 `apps/agent/internal/session/`, 터미널 관련 파일은 `apps/agent/cmd/zm-baton/` 아래에 있다.

### 이전 지적과 고도화 후보

| 번호 | 결과 | 근거 |
|---|---|---|
| 6 | 새 설치 경로 해소 | `tests/browser/server_admin.py:25`, `:85`, `:96`, `:122`에서 설치 암호를 난수로 바꾸고 구성원에게도 그 난수를 설정한다. 저장하는 필드는 `login`, `member_login`, `password`다. `tests/browser/admin_recovery.py:27`과 `:43`에서 두 계정을 각각 구성해 로그인한다. 작성자는 빈 required 서버에서 두 시험을 순서대로 통과했다. 기존 자료의 회귀는 아래 10번이다. |
| 7 | 해소 | `auth.go:62`가 첫 로그인 POST 전에 전용 HTTP 클라이언트에 `ErrUseLastResponse`를 설정한다. `auth.go:205`에서 로그인마다 새 클라이언트를 만든다. 기기 등록·재발급·로그아웃까지 같은 객체를 써서 같은 출처를 포함한 모든 리디렉션을 거절한다. 먼저 실행하는 모드 조회에는 사람 비밀번호·쿠키·CSRF가 없다. `apps/agent/internal/session/auth_test.go:305`는 307 응답 뒤 목적지 요청이 0건인지 검사한다. |
| 8 | 해소 | `terminal_other.go:15`가 파일·파이프를 제외하고 `:18`에서 문자 장치의 `stty -g` 성공까지 요구한다. 따라서 일반 로그인에서 `/dev/null`은 코드 승인으로 간다. `apps/agent/cmd/zm-baton/auth_test.go:219`가 null 장치를 직접 연다. Windows는 `terminal_windows.go:17`에서 콘솔 모드를 조회한다. |
| 9 | 부분 해소 | `login_password.go:102`에서 Ctrl+C 수신을 먼저 등록하고, 에코 차단과 복원 함수 대입을 같은 뮤텍스로 보호한 뒤 프롬프트를 쓴다. 정상 입력·읽기 오류 모두 원래 모드를 복원한 뒤 신호 처리를 해제한다. 신호 처리 고루틴은 같은 락을 얻어 복원한 뒤 종료 코드 130으로 끝난다. Windows는 `terminal_windows.go:24`와 `:30`에서 저장한 모드 전체를 되돌리고, Unix도 `terminal_other.go:25`에서 저장한 모드를 사용한다. Unix 자식 명령이 중단되는 경우는 아래 12번이다. |
| 후보 1 · 로그아웃 | 부분 해소 | `auth.go:281`의 지연 호출은 로그인 성공 뒤 등록 실패·재발급 403에도 별도 5초 컨텍스트로 정리한다. `auth.go:284`는 실패를 알리고 발급된 기기 토큰을 보존한다. `apps/agent/internal/session/auth_test.go:331`이 경고와 토큰을 검사한다. 쿠키 수신 뒤 로그인 응답 해석이 실패하거나 CSRF가 누락되면 `auth.go:73`, `:76`, `:270`에서 정리 등록 전에 반환한다. 서버 세션이 남을 가능성과 안내 누락은 고도화 후보로 남는다. 검토 항목 5·7, 심각도 중간, 확신 높음, 병합 막음 없음. |
| 후보 2 · 전송 주소와 표준 입력 | 부분 해소 | `client.go:38`이 스킴을 HTTP·HTTPS로 한정하고 `auth.go:263`이 비밀번호를 읽기 전에 HTTPS, 소문자 localhost 또는 루프백 IP인지 검사한다. 사설망의 평문 HTTP는 거절하며 IPv6 루프백도 허용한다. `auth.go:301`의 문자열 비교 때문에 대소문자가 섞인 localhost는 거절된다. `login_password.go:37`은 터미널로 판별하면 명시적인 `--password-stdin`에도 숨김 입력을 쓴다. 판별 실패 경로는 11번이다. |

### 남은 병합 막음 지적

| 번호 | 위치 | 검토 항목 | 심각도 · 확신 | 병합 막음 | 근거와 수정 확인 기준 |
|---|---|---|---|---|---|
| 10 | `tests/browser/admin_recovery.py:27` | 1, 7 | 중간 · 높음 | 예 | 공통 조상의 `server_admin.py:115`가 만든 파일에는 `login`과 `password`만 있다. 복원된 미리보기에서 이 파일을 쓰면 `--before`를 포함해 브라우저를 열기도 전에 단언이 실패한다. 두 커밋에서 생산자의 사전식과 소비자의 검사식을 직접 읽어 합성값으로 평가한 결과는 `accepted False`였다. 새 형식을 유지하면서 종전 합성 관리자 `preview-owner`의 구형 자료도 기존 구성원 `preview-member`로 읽는지 확인해야 한다. |
| 11 | `terminal_other.go:18`, `login_password.go:24`, `login_password.go:40` | 1, 5 | 중간 · 높음 | 예 | 실제 Unix 터미널이어도 PATH에서 `stty`를 찾지 못하면 판별 결과가 false다. 이때 `--password-stdin`은 에코를 끄지 않고 첫 줄을 읽는다. 터미널 속성을 조회할 수 없는 환경에서는 비밀번호 읽기 전에 오류를 내거나 터미널 여부를 독립적으로 판별해야 한다. 파일·파이프 입력과 `/dev/null`의 기존 동작도 함께 확인할 수 있다. |
| 12 | `terminal_other.go:29`, `terminal_other.go:32`, `login_password.go:119` | 1, 7 | 중간 · 중간 | 예 | Unix에서 전경 프로세스 그룹의 Ctrl+C는 별도 프로세스인 `stty -echo`에도 전달될 수 있다. 자식이 속성을 바꾼 직후 정상 종료 전에 중단되면 호출자는 오류와 nil을 반환하고, 이미 읽은 원래 모드를 버린다. 고루틴이 뮤텍스를 얻더라도 복원 함수는 아직 빈 함수다. 사용자의 셸에 에코가 꺼진 채 남을 수 있어 기존 설정 보존 기준에 해당한다. 원래 모드를 확보한 뒤에는 변경 명령의 실패 경로에서도 복원하고, 변경 후 오류를 반환하는 경우에 복원이 시도되는지 확인해야 한다. 이 타이밍은 실행으로 재현하지 않았다. |

### 검증 범위와 소유자 호출

- Windows, Git 2.53.0.windows.2에서 두 범위 `7999ca2..HEAD`, `origin/main...HEAD`의 `git diff --check`가 통과했다. Python AST로 두 브라우저 파일의 구문과 위 10번의 호환성 검사식을 확인했다. `docs/stage1/auth.md:96`~108의 전송 주소·입력·로그아웃 안내와 `docs/stage1/server-administration.md:69`의 설치 암호 변경 절차를 구현과 대조했다. 별도 구조 부채 후보는 없다.
- 작성자가 보고한 검증은 Linux `golang:1.27`의 `go vet ./...`·`go test ./...`, `GOOS=windows go vet ./cmd/...`와 Windows 빌드, 새 브라우저 자료로 두 시험 연속 통과, Windows CLI의 표준 입력 로그인과 상태 「정상」, `--web < /dev/null`의 코드 표시다. 마지막 명령은 명시적 웹 경로를 검사한다. 자동 전환은 null 장치 단위 시험이 다룬다.
- 검토 세션에는 PATH에 Go가 없고 Docker 엔진 접근이 거부됐다. Go·서버·웹·브라우저 통합 시험은 재실행하지 않았다. 실제 Windows·Unix 콘솔에서 정상 입력과 Ctrl+C의 복원은 작성자와 검토자 모두 미검증이다. 308 및 기기 등록·재발급·로그아웃 리디렉션은 같은 클라이언트 경로를 코드로 확인했다.
- **소유자 호출 조건 1·2 해당.** 조건 1은 서버 `auth/AuthApi.kt`, `auth/AuthStartup.kt`, `auth/Logins.kt`와 `apps/web/src/auth/Login.tsx`다. 조건 2는 `apps/server/src/main/resources/application.properties`, `deploy/compose/.env.example`, `deploy/compose/compose.yaml`이다. DB 마이그레이션 변경은 없다. 조건 3은 해당하지 않고 조건 4·5의 이견이나 면제 요청은 접수되지 않았다. 소유자 호출 근거는 **확인 못 함**이다. `gh pr view 61`은 네트워크 연결 거부로 실패해 원격 HEAD·PR 본문·결정 댓글·CI를 확인하지 못했다.

**최종 판정 — 병합 막음**

## 4차 검토 — 7843282

**판정은 병합 막음이다.** 지적 10~12는 해소됐다. 새 구현에서는 같은 서버에 다른 사람이 로그인해도 CLI와 훅이 이전 사람의 기기로 계속 작동한다. 같은 호스트의 서버 사이에 로그인 쿠키가 공유되는 문제와 서버 선택·종료·실패 복구 문제도 남았다.

- 검토자 · Codex CLI 0.173.0 / GPT-6 / 독립 검토자 / 세션 `01a23b14-1e2d-7a31-b8e8-86e1b9a0df88` (`CODEX_THREAD_ID`). 두 대상 커밋에 Claude Opus 5.5 공동 작성 표시가 있다. 이번 Codex 세션은 구현에 참여하지 않았다. 작성 세션 번호는 제공받지 못했다.
- 적용 기준 · `AGENTS.md`, zm-baton 검토 기준 v0.5. PR #61의 검토 대상은 `78432825f238e863d1db43c21366bff44f676b28`, 공통 조상은 `45d75d6fa88ff7b0713a88b8fc6834f45f3b16c3`이다. `b75d88e..7843282`를 검토하고 서버·CLI 계약과 소유자 호출 경로는 PR 전체 기준으로 대조했다. 작업 폴더에 있던 서버·웹·배포·문서의 미커밋 변경은 판정에서 제외했다.

### 이전 지적의 처리

- **10 해소.** `tests/browser/admin_recovery.py:28`에서 기존 생산자가 남긴 `preview-owner`에만 누락된 `member_login`을 채운다. 새 자료의 구성원 이름 검사는 그대로 거치고 두 계정은 생산자가 설정한 공통 시험 암호를 쓴다.
- **11·12 해소.** `git rev-parse`로 확인한 `apps/agent` 트리 객체는 `15be768`, `fcdd74a`, `7843282`에서 모두 같다. 터미널 비밀번호 입력·에코 제어·전용 로그인 세션과 그 고도화 후보는 제거됐다. `sessions.md`와 `server-worker.md`도 원복됐다. `auth.md`의 CLI 안내는 다음 커밋인 `7843282`에서 원복됐고, `15be768` 대비 데스크톱 안내 한 단락만 추가됐다. 새 오류 안내에 다시 등장한 옵션은 아래 17번이다.

### 병합을 막는 지적

| 번호 | 위치 | 검토 항목 | 심각도 · 확신 | 병합 막음 | 근거와 수정 확인 기준 |
|---|---|---|---|---|---|
| 13 | `apps/desktop/src/connect.ts:112`, `apps/desktop/src/main.ts:222`, `Devices.kt:30` | 1, 5, 7 | 높음 · 높음 | 예 | 기기 토큰만 보낸 self 요청의 200은 그 토큰의 유효성을 뜻한다. 응답의 `user_id`·`device_id`와 로그인 상태의 `person.id`·저장된 기기 번호를 대조하지 않고 `already`를 반환한다. 같은 앱에서 로그아웃 후 계정을 바꾸면 서버 주소만 기억한 완료 표시 때문에 확인 자체를 건너뛴다. 두 계정이 같은 서버를 차례로 쓸 때 재시작 전후 모두 현재 사람의 기기로 연결되고 이전 사람의 기기를 재발급하지 않는지 확인해야 한다. 기존 단위 시험 67행의 self 응답에는 소유자 필드가 없다. |
| 14 | `apps/desktop/src/main.ts:225`, `:265`, `:280`, `Logins.kt:277` | 1, 5 | 높음 · 높음 | 예 | 서버를 바꿔도 창과 주 프로세스가 하나의 기본 세션을 쓴다. 로그인 쿠키의 경로는 `/`이며 쿠키는 포트로 나뉘지 않는다. 같은 호스트·같은 스킴의 다른 포트를 선택하면 새 서버의 첫 페이지 요청과 상태 조회에 이전 서버의 쿠키가 실릴 수 있고, 새 로그인이 이전 로그인 쿠키를 대체할 수 있다. 새 서버로 이동하기 전에 출처별 세션을 선택하고 창과 주 프로세스가 같은 격리 범위를 쓰는지 확인해야 한다. [RFC 6265 §8.5](https://www.rfc-editor.org/rfc/rfc6265#section-8.5) |
| 15 | `apps/desktop/src/main.ts:154`, `:169`, `:254`, `:303`, `:325` | 1, 7 | 중간 · 높음 | 예 | 메뉴로 설정 창을 다시 열면 `settingUp`이 참이 되고 이를 되돌리는 코드는 최초 주 창 생성 때만 실행된다. 변경을 완료하거나 취소한 뒤 마지막 창을 닫으면 종료 처리가 생략된다. 또 설정 창은 모달이 아니며 메뉴에 재진입 방지가 없다. 두 번째 설정 창을 열면 같은 이름으로 IPC 핸들러를 중복 등록하고 두 번째 창의 정리 코드에 도달하지 못한다. 설정 창 하나만 열리고 성공·취소 모두 마지막 창을 닫아 앱을 종료할 수 있어야 한다. |
| 16 | `apps/desktop/src/main.ts:196`, `:208`, `:314`, `:318` | 1, 7 | 중간 · 높음 | 예 | 저장해 둔 서버가 중지되거나 주소가 바뀌면 시작 때 그 주소를 곧바로 읽고 첫 로드 실패로 앱이 종료된다. 같은 주소가 남으므로 다음 실행도 종료돼 사용자가 메뉴에서 새 서버를 고를 수 없다. 저장한 서버가 응답하지 않을 때 앱 안에서 다른 주소를 선택하거나 종료할 수 있어야 한다. |
| 17 | `apps/desktop/src/main.ts:246`, `docs/stage1/desktop-app.md:40`, `apps/agent/cmd/zm-baton/main.go:173` | 1, 7 | 중간 · 높음 | 예 | 실패 창과 사용 문서가 제시하는 `zm-baton login --web`은 원복한 CLI에 없는 옵션이다. 선택한 서버를 대상으로 실제 실행할 수 있는 명령을 안내해야 한다. 빈 설정에서는 `zm-baton login --server <주소>`가 required 서버의 웹 승인으로 간다. 기존 토큰이 있으면 CLI가 일찍 반환하며 `--force`는 새 기기를 만드는 별도 선택이다. |
| 18 | `apps/desktop/src/connect.ts:23`, `:108`, `:118`, `:126` | 1, 7 | 높음 · 높음 | 예 | 기존 파일 읽기·JSON 해석 오류가 모두 파일 없음과 같아져 로그인만으로 새 등록 후 기존 설정을 덮을 수 있다. 발급 응답도 타입 단언만 하므로 필수 값이 비어 있어도 기존 파일을 교체하고 성공을 알린다. 기존 CLI는 토큰을 주지 않는 이전 판도 구분한다. 파일이 없을 때만 신규 설정으로 취급하고, 설정을 읽을 수 없거나 응답에 유효한 기기 번호·토큰이 없으면 원본 바이트를 보존하고 오류를 알려야 한다. |
| 19 | `apps/desktop/src/connect.ts:101`, `:107`, `:112`, `:116` | 1, 7 | 중간 · 높음 | 예 | 상태 API의 JSON 오류 응답도 사람 필드가 없으면 미로그인으로 처리해 3초마다 조용히 반복한다. 반대로 self의 일시적인 HTTP 5xx도 토큰 무효로 취급해 아직 유효한 토큰을 회전시킨다. 재발급 서버는 이전 토큰 해시를 교체한다(`Devices.kt:306`). 인증 상태 조회 실패는 한 번 알리고, self의 서버 장애 때에는 재발급·등록·설정 교체가 없어야 한다. |

### 확인한 동작과 고도화 후보

- **창·IPC·CSP.** 설정 창만 로컬 파일과 preload를 사용한다. 브리지는 주소 제안과 연결 결과 두 가지뿐이다. 핸들러는 송신 WebContents를 검사하고, 단일 창에서는 성공·닫기 때 둘 다 제거한다. 설정 창은 새 창과 페이지 이동을 막는다. 정적 CSP는 기본 리소스와 폼 제출을 막고 스크립트·스타일은 파일만 허용한다. 서버 창에는 preload가 없고 sandbox·context isolation·web security를 켜고 Node를 끈다. 외부 이동·리디렉션·프레임·새 창을 제한한다. HTTP(S) 헤더 훅은 현재 서버 출처에만 CSP를 추가하고 기존 정책을 유지한다. 설정 창 중복 수명은 15번에 해당한다.
- **인증 정보.** 주 프로세스가 상태 조회에 쿠키, self에만 저장한 Bearer 토큰, 등록·재발급에는 쿠키와 해당 상태 응답의 CSRF를 보낸다. 모든 Node 요청은 리디렉션을 거절한다. 정상 발급 응답은 주 프로세스에서 파일로만 가며 IPC 반환값·페이지·로그·성공 알림에 토큰을 넣는 코드는 없다. 다른 서버의 저장된 기기 토큰은 전송하지 않는다. 로그인 쿠키의 서버 간 분리는 14번에 해당한다.
- **설정.** 일반 시작 순서는 환경 변수 → `desktop.json` → 설정 창이다. 사람이 입력한 주소는 경로 없는 HTTP(S) 출처로 정규화하고, 새 `config.json`에는 끝 슬래시 없는 출처와 Go의 세 JSON 키를 쓴다. `ZM_BATON_HOME` 우선, 기본 사용자 설정 폴더 아래 `zm-baton`, 새 디렉터리 0700·새 파일 0600, 같은 폴더의 임시 파일을 rename하는 방식은 `state.go:25`, `:32`, `:212`와 대조했다. Windows의 실제 ACL과 Unix 모드 비트는 측정하지 않았다. 다른 서버의 유효한 설정은 새 등록 성공 시 교체된다. 이는 사용 문서 31행에 명시된 동작이며 별도 서버의 CLI·훅 연결도 그때 바뀐다. 설정 창에서는 이 효과를 선택 전에 설명하지 않는다.
- **폴링과 확인 모드.** 일반 모드는 로드·페이지 내 이동·3초 타이머를 사용하고 진행 중인 요청의 중복을 막는다. 미로그인은 재시도하고, 성공 또는 예외 후에는 같은 서버에서 대화를 반복하지 않는다. 타이머는 주 창을 닫을 때 해제한다. 확인 모드는 서버 선택·메뉴·폴링 등록을 건너뛰며 연결 함수에도 별도 가드가 있어 기기 설정을 쓰지 않는다. 최초 설정을 취소하면 명시적으로 종료한다. local 모드는 사람 로그인 없이 연결하므로 사용 문서 14~16행의 로그인 단계는 required 모드에 해당한다.
- **고도화 후보 · 항목 5·7 · 중간 · 확신 중간 · 병합 막음 없음.** `connect.ts:34`의 임시 파일명은 PID에만 의존하고 쓰기 자체가 실패하면 정리가 실행되지 않는다. 고유 파일을 배타적으로 만들고 쓰기 실패도 정리하면 중단 후 남은 토큰 조각과 PID 재사용 문제를 줄일 수 있다. 별도 구조 부채 후보는 없다.

### 검증 범위와 소유자 호출

- 검토자 환경은 Windows, Git 2.53.0.windows.2, Node v24.16.0, TypeScript 7.0.2다. `git diff --check b75d88e..HEAD`와 `git diff --check origin/main...HEAD`, 데스크톱 `tsc -p . --noEmit` 통과. `node --test test/connect.test.mjs`는 하위 프로세스 생성 시 `spawn EPERM`으로 시작하지 못했다. 기존 빌드 산출물로 `node --test --test-isolation=none test/connect.test.mjs`를 실행해 9건 모두 통과했다. 이 시험은 Electron 창의 메뉴·종료나 같은 서버의 계정 전환을 다루지 않는다.
- 작성자 보고는 데스크톱 빌드, 단위 시험 9건, Electron 거부 시험, 실제 required 서버에서 로그인 전 대기 → 연결 → 기존 연결 및 self 200 확인, 설정 페이지 렌더링, Windows 패키징 성공이다. Go 시험은 동일한 Go 트리인 `15be768`에서 수행했다. 이번 검토에서 서버·Go·웹·브라우저 통합 시험, Electron 실행과 패키징은 재실행하지 않았다. 사람이 전체 설치·로그인·서버 변경을 클릭하는 시험은 양쪽 모두 미확인이다. DEC-0278의 방향은 검토 요청과 커밋 설명을 기준으로 삼았고 비공개 결정 원문은 확인하지 못했다.
- **소유자 호출 조건 1·2 해당.** 조건 1은 `apps/desktop/src/main.ts`, 서버 인증 경로의 `AuthApi.kt`·`AuthStartup.kt`·`Logins.kt`, `apps/web/src/auth/Login.tsx`다. 조건 2는 `apps/server/src/main/resources/application.properties`, `deploy/compose/.env.example`, `deploy/compose/compose.yaml`이다. DB 마이그레이션 변경은 없다. 조건 3은 해당하지 않고 조건 4·5의 이견이나 면제 요청은 접수되지 않았다. 소유자 호출 근거는 **확인 못 함**이다. `gh pr view 61`이 로컬 원격을 GitHub 호스트로 식별하지 못해 원격 HEAD·PR 본문·결정 댓글·CI는 확인하지 못했다.

**최종 판정 — 병합 막음**
