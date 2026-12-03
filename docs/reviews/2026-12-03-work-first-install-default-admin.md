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
