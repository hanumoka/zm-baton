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
