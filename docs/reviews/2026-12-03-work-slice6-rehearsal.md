# PR #60 Slice 6 업그레이드·금고 키 복구 리허설 독립 검토

## AI 검토 결과

- 적용한 기준: zm-baton 검토 기준 v0.5, `AGENTS.md`
- 검토자: Codex CLI `0.173.0` / `gpt-6.2-sol` / `01a23a10-ef9f-7df0-98d8-9274ef4babb8` / 읽기 전용 독립 검토자
- 작성자: Claude Code / `claude-opus-5-5` / `696620ec-2afd-422a-8847-274f669d3c84`. 작성 실행기는 의뢰 정보와 커밋의 공동 작성 표시, 세션 번호는 호출 환경의 `CLAUDE_CODE_SESSION_ID`를 확인했다. 검토 실행기와 세션 번호가 모두 다르다.
- 검토한 커밋: `23190477d271800fdb6d089bbe1984e598a3ec1d` (`work/slice6-rehearsal`). `git diff fce9cc9..2319047`의 두 파일을 검토했다. 로컬 `origin/main`과 작업 브랜치의 원격 추적 참조는 각각 `fce9cc9`, `2319047`이었다.
- 판정: **병합 막음**. ADE의 토큰 거부 시험 근거와 V16→V20 데이터 보존 검증의 범위를 정정해야 한다.
- 소유자 호출 조건: 변경 파일 두 개는 조건 1·2 경로에 해당하지 않는다. 이 검토의 판정은 조건 3에 해당하지 않는다. 작성자가 막음 지적에 이의를 제기하거나 조건 면제를 요청했는지는 확인 못 함(조건 4·5).
- 소유자 호출 근거: 확인 못 함. `gh pr view 60` 및 JSON 재조회가 `error connecting to api.github.com`으로 실패했다. GitHub 웹과 API의 PR 페이지도 열리지 않았다.

| 번호 | 위치 | 검토 항목 | 근거 | 확신 | 병합 막음 |
|---|---|---|---|---|---|
| 1 | `docs/stage1/v20-upgrade-rehearsal.md:11`, `:26` | 3, 6, 7, 12. 결론 7 | 토큰 없는 요청의 `403`만으로는 토큰 거부 분기를 검증할 수 없다. `apps/agent/internal/ade/local_server.go:130-149`는 누락되거나 거부된 `Origin`에서 먼저 `403`을 반환한다. 허용된 `Origin`의 일반 요청에 토큰이 없거나 일치하지 않으면 `401`이다. `apps/agent/internal/ade/ade_test.go:82-111`도 두 검사를 구분한다. 실제로 보낸 `Origin`과 응답을 적고, 허용된 `Origin`에서 토큰을 빼는 시험을 하지 않았다면 미확인으로 표시한다. | 높음 | 예 |
| 2 | `docs/stage1/v20-upgrade-rehearsal.md:12`, `:43-56` | 6, 7, 12 | 기존 행의 전체 내용이 같다는 요약에 비해 제시한 증거는 표 건수와 여섯 표의 일부 열이다. 예를 들어 `audit_log`는 ID만 비교해 `action`이나 `details`의 변경을 잡지 못한다(`V2__sessions_inbox_notices.sql:121-130`). `document_versions.body_markdown`은 `NULL`이 가능하다(`V6__documents.sql:31-49`). 54행에서 본문이 `NULL`이면 연결식 전체가 `NULL`이고 `string_agg`에서 그 행의 문서 ID와 판 번호도 빠진다. 요약을 실제 비교 범위로 좁히고 질의에서 본문이 없는 판도 집계하거나 그 한계를 명시한다. | 높음 | 예 |
| 3 | `docs/stage1/v20-upgrade-rehearsal.md:61-63` | 12 | 키 ID는 생성 응답 필드다(`VaultApi.kt:21-29`, `:60-79`, `VaultModels.kt:7-19`). 재현에 필요한 열람 경로와 `reason`은 런북 3절에 있다. 평문 확인용 덤프와 `pg_restore`에 넣은 아카이브의 명령·형식을 구분해 적으면 같은 절차를 따라갈 수 있다. 문서만으로는 두 파일을 만들었는지 확인되지 않는다. | 높음 | 아니오 |

### 확인한 것

- 커밋 제목과 변경 내용은 TSK-034의 Slice 6 리허설 기록과 같은 리허설에서 나온 H-114에 연결된다. 두 일반 문서에 87줄이 추가됐고, 파일은 각각 79줄과 202줄이다. 코드·계약·의존성·설정 변경이나 핵심 모듈의 첫 병합에 해당하는 변경은 없다. `git diff --check fce9cc9..2319047`은 종료 코드 0으로 끝났다.
- 변경에 실제 키·비밀번호·토큰·로그인 정보·소유자 PC의 절대 경로나 개인을 식별할 정보를 발견하지 못했다. `kek-v1`은 기본 키 식별자다(`application.properties:63`). 비공개 허브 관련 기록은 가져온 자료의 종류와 건수이며 개별 제목·식별자·본문을 싣지 않았다.
- 리허설 문서에 대상 커밋, macOS/Apple Silicon, PostgreSQL 이미지 주 버전, JDK·Gradle·Go·Node.js 버전 및 서버 모드를 적었다. Electron 창과 소유자 4단계는 미확인으로 명시했다. 일부 명령은 문서에 있지만 기동·복원·HTTP 요청 전체와 실행기 버전의 PR 기재 여부는 확인 못 함.
- `522f5f9`에 V1~V16, `fce9cc9`에 V1~V20이 있다. V17~V20의 `CREATE TABLE`은 각각 4·3·6·3개로 16개다. 비교 SQL의 테이블·열 이름은 V1·V2·V3·V6에 있고 V20 적용 뒤에도 유효하다. 작업과 결정 조회 경로 및 `limit=500`은 `WorkItemApi.kt:25-37`, `Decisions.kt:293-305`와 일치한다.
- 금고 생성은 `POST /api/vault/items`, 열람은 `POST /api/vault/items/{id}/reveal`이다. `secret_value`는 생성 요청, `kek_key_id`는 생성 응답, `plaintext`는 열람 응답 필드다(`VaultApi.kt:21-36`, `:48-79`, `:124-136`, `VaultModels.kt:7-19`, `:68-74`). `VaultService.kt:208-209`, `:296-321`에서 생성 감사와 복호화 성공 후 열람 기록을 확인했다. `VaultCrypto.kt:130-149`에서 키 ID의 암호화 결합과 불일치 검사를 확인했다. `run-locally.md`는 Windows 기동 절차이며 `vault-kek-runbook.md` 3·4절에는 복원·열람과 키 ID/키 값 실패 대응이 있다. 두 상대 링크가 가리키는 파일은 검토 커밋에 있다.
- 검토 환경은 macOS `227.2`(`sw_vers -productVersion` 출력), `arm64`, Git `2.54.0`, GitHub CLI `2.106.0`, Codex CLI `0.173.0`이었다.

### 고도화 후보

- `docs/hardening-backlog.md:194-200` (11번, 확신 높음, 병합 막음 아니오). H-114는 H-113 다음에 한 번만 나오며 기존 7열 형식에 맞는다. 사용자 영향, 변경 방향, 리허설 출처, 검토 시점, 상태가 모두 있다. `VaultCrypto.kt:147-149`의 예외는 `ApiErrors.kt:17-30`의 처리 대상에서 빠져 있으므로 복구 실패 안내를 고도화 후보로 두는 것이 맞다. 안내를 구현할 때는 런북 4절처럼 잘못된 KEK 값과 저장 행 변조 가능성을 함께 고려한다. `failed to unwrap vault DEK`만으로 키 불일치를 단정할 수 없다.

### 부채 후보

- 별도 후보 없음.

### 확인하지 않은 것

- PR 본문과 댓글, GitHub의 현재 HEAD·초안 여부·CI 결과를 확인하지 못했다. PR 양식 여덟 항목, 본문의 비밀값·개인정보 노출 여부, 실제 검증 명령과 실패 원문, 소유자 호출 표기와 결정 댓글도 확인하지 못했다.
- 서버·웹·Electron·ADE·연결 프로그램을 띄우거나 DB 업그레이드·백업·복구·SQL을 재실행하지 않았다. 작성자의 원본 로그, 덤프, 키, 비공개 허브 자료와 설계 정본을 열지 않았다. 기동·HTTP·건수·해시·감사 로그 결과는 작성자의 기록이다. Windows 및 소유자 개인 프로젝트 4단계는 실행하지 않았다.

## 2차 검토

### AI 검토 결과

- 적용한 기준: zm-baton 검토 기준 v0.5, `AGENTS.md`
- 검토자: Codex CLI `0.173.0` / `gpt-6.2-sol` / `01a23a14-e1b3-7813-8e53-059b89335aa4` / 읽기 전용 독립 검토자
- 작성자: Claude Code / `claude-opus-5-5` / `696620ec-2afd-422a-8847-274f669d3c84`. 의뢰 정보와 커밋의 공동 작성 표시를 대조했다. 호출 환경의 `CLAUDE_CODE_SESSION_ID`와 검토 실행기의 `CODEX_THREAD_ID`로 실행기와 세션이 각각 다름을 확인했다.
- 검토한 커밋: `e7b60ee157bb8be1373e8d12496f3e08a1630c61` (`work/slice6-rehearsal`). `git diff 2319047..e7b60ee`와 현재 리허설 문서 전체를 읽었다. 로컬 `HEAD`와 `origin/work/slice6-rehearsal`이 이 커밋을 가리켰다.
- 판정: **병합 가능**. 1차 지적 1~3과 H-114 문구가 모두 해결됐다. 이 판정은 로컬에서 확인한 커밋에 적용된다.
- 소유자 호출 조건: 공통 조상 `fce9cc9`에서 검토 커밋까지 조건 1·2의 경로 일치가 없고, 조건 3에도 해당하지 않는다. 로컬 변경에서 1차 지적에 대한 이견이나 면제 시도는 발견하지 못했다. PR 본문과 댓글에 따른 추가 해당 여부(변경 종류 표기 및 조건 4·5)는 확인 못 함.
- 소유자 호출 근거: 확인 못 함. `gh pr view 60`과 `--json body,headRefOid,isDraft,url` 조회가 모두 `error connecting to api.github.com`으로 실패했다.

| 번호 | 위치 | 검토 항목 | 근거 | 확신 | 병합 막음 |
|---|---|---|---|---|---|
| 1 | `docs/stage1/v20-upgrade-rehearsal.md:26-34` | 3, 6, 7, 12. 결론 7 | 해결. `GET /api/ade/repos`의 다섯 조합을 기록했다. `apps/agent/internal/ade/local_server.go:130-169`는 누락되거나 허용 밖인 `Origin`을 먼저 403으로 거절한다. 허용된 `Origin`의 GET은 Bearer 토큰이 없거나 틀리면 401이며, 유효한 토큰과 정상적인 저장소 조회에서는 200이다(`:173-179`, `:198-216`, `token.go:44-49`). `127.0.0.1:18082` 기본값과 루프백 강제도 코드와 일치한다(`local_server.go:48-57`, `:100-111`, `apps/agent/cmd/zm-baton/ade.go:22-28`). | 높음 | 아니오 |
| 2 | `docs/stage1/v20-upgrade-rehearsal.md:48-72` | 6, 7, 12 | 해결. V16에서만 생성한 비교 질의를 양쪽 DB에 똑같이 실행한다. `public`의 V16 표마다 열을 `ordinal_position` 순으로 고정하므로 V20에서 `document_versions`와 `users`에 추가된 열은 비교에서 빠진다. `ROW(...)::text`는 NULL 필드를 빈 자리로, 빈 문자열을 큰따옴표로 직렬화하므로 NULL 필드가 있는 행도 해시된다. `count(*)`는 모든 행을 세고 `string_agg(... ORDER BY h)`는 중복을 유지하며 읽기 순서와 무관하게 행 해시를 집계한다. 생성 질의의 표 순서도 `ORDER BY c.table_name`으로 고정한다. 빈 표는 `0`과 `empty`로 표시한다. 작성자는 44개 표 966행의 건수·해시 일치와 `audit_log.details` 변경 및 원복 감지 결과를 남겼다. | 높음(질의의 정적 검토) | 아니오 |
| 3 | `docs/stage1/v20-upgrade-rehearsal.md:76-82` | 12 | 해결. 생성 응답의 `kek_key_id`와 열람 경로·필수 `reason`·응답의 `plaintext`가 구현과 일치한다(`VaultApi.kt:21-36`, `:60-79`, `:124-136`, `VaultModels.kt:7-19`, `:68-74`, `VaultService.kt:297-303`, `:458-462`). `pg_restore`에 쓰는 `pg_dump -Fc` 아카이브와 `grep`에 바로 넘긴 평문 SQL 검사를 구분했고, 복구 때 키 ID도 같아야 한다고 적었다. | 높음 | 아니오 |
| H-114 | `docs/hardening-backlog.md:197` | 11, 12 | 해결. 안내 문구에 KEK 값 불일치와 저장 행 변경 가능성을 모두 남겼다. `VaultCrypto.kt:130-149`의 예외 경로와 `docs/stage1/vault-kek-runbook.md:59-60`의 구분에 맞는다. | 높음 | 아니오 |

#### 확인한 것

- `git diff --check 2319047..e7b60ee`와 `git diff --check origin/main...e7b60ee`가 모두 종료 코드 0이었다. 공통 조상 기준 변경은 리허설 문서, 고도화 목록, 1차 검토 기록 세 파일이다. 조건 1·2의 경로 패턴을 나눠 적용한 `git diff --no-renames --name-only`는 두 번 모두 출력이 없었다. 변경 문서에서 실제 키·토큰·로그인 정보, 개인 정보, 소유자 PC의 절대 경로를 발견하지 못했다.
- `522f5f9`의 V1~V16 마이그레이션에서 `CREATE TABLE` 44개를 셌다. 비교 질의는 `flyway_schema_history`를 제외한다. V17~V20은 기존 표의 비교 열을 없애거나 이름을 바꾸지 않는다. 재실행에서 같은 결과를 비교하려면 두 연결에서 `public` 표를 조회하고 `TimeZone` 등 행의 텍스트 출력에 영향을 주는 설정을 맞춰야 한다.
- 검토 환경은 macOS `27.2`(arm64), Git `2.54.0`, GitHub CLI `2.106.0`, Codex CLI `0.173.0`이었다.

#### 고도화 후보

- H-114는 갱신된 설명으로 목록에 남아 있다. 이번 검토에서 새 후보는 없다.

#### 부채 후보

- 별도 후보 없음.

#### 확인하지 않은 것

- PR 본문·댓글, GitHub의 현재 HEAD·초안 여부·CI 결과를 확인하지 못했다. PR 양식 여덟 항목, 작성자의 전체 검증 명령·실패 원문, 소유자 호출 표기와 결정 댓글도 확인하지 못했다.
- ADE 요청과 DB 업그레이드·비교 SQL·백업·복구를 실행하지 않았다. `docker version`은 클라이언트 버전을 출력했지만 데몬 소켓 접근은 권한 오류로 끝났다. HTTP 응답과 966행의 해시 및 변경 감지 결과는 작성자의 실행 기록이다.
- 작성자의 원본 로그, 덤프, 금고 키, 비공개 허브 자료와 설계 정본은 열지 않았다. 서버·웹·연결 프로그램 기동과 Electron 창, Windows의 소유자 4단계도 확인하지 않았다.
