# 독립 검토 기록: `work/slice-2-llm-search-gateway` (`1052be7`, 1차)

## AI 검토 결과

- **적용한 기준**: zm-baton 검토 기준 v0.5 (`docs/review-standard.md`)
- **검토자**: Claude Code CLI 2.1.333 / Claude Opus 5.5 (`claude-opus-5-5`) / 세션 `232a571e-647c-45a4-8971-b307f10dd9d1` (실행기 영수증 기준 기재)
  - 이 세션은 읽기 전용 1차 독립 검토만 맡았다.
  - 파일을 고치지 않았다. 시험과 셸 명령도 돌리지 않았다. 세션이 읽기·찾기 도구(Read, Grep, Glob)만 쓰도록 제한되어 있었다.
- **작성자**: Antigravity / 세션 `4387c783-0d55-4879-bc38-0ecad713ffed`
- **독립성 근거**:
  - 작성 실행기는 Antigravity, 검토 실행기는 Claude Code다. 서로 다른 실행기다.
  - 이 세션은 작성 대화를 이어받지 않았다.
  - 받은 입력은 세 가지뿐이다.
    - 작업 폴더의 원본 파일
    - 추가 입력 폴더의 `git-meta.txt`·`changed-files.txt`·`diff.patch`
    - 지시서
- **검토한 커밋**: `1052be790c5ca6c99f411bb423f349a87a1ee385` (`1052be7`)
  - 기준 커밋은 `9f8b0e5fbccf2a852c384c67595243077114a365`(`9f8b0e5`, `main`)다.
  - `git-meta.txt`에는 작업 트리 `status` 줄이 없다. 커밋되지 않은 변경이 없는지는 확인하지 못했다.
- **판정**: **병합 가능(기술 판정)**
  - 「지금도 지키는 선 셋」에 닿는 지적이 없다.
    - 공개 저장소에 비밀값·개인 정보·절대 경로가 없다.
    - 기존 설정과 자료를 망가뜨리지 않는다.
    - 서버를 받는 주소 설정은 바뀌지 않았다.
  - 확인할 수 있었던 수락 조건(아래 중점 항목 1~5) 안에서는 병합을 막는 기능 결함이 없다.
  - 아래 지적은 모두 병합을 막지 않는다. 다만 지적 1(DNS 재해석 틈)과 지적 3(조직 키 사용 상한 없음)은 소유자가 꼭 읽어야 한다. 고도화 후보 가운데 가장 먼저 당길 것으로 본다.
- **소유자 호출 조건**: **해당한다.** 조건 1(권한·보안 경로)과 조건 2(DB 구조)에 걸린다. 파일은 아래 「소유자 호출 조건」 절에 있다. 이 판정은 기술 판정이다. 병합하려면 소유자의 결정이 PR 댓글로 따로 있어야 한다.
- **소유자 호출 근거**: 확인 못 함. PR 본문과 댓글을 읽을 수 없었다.

## 중점 검토 항목 대조

| 항목 | 결과 | 근거 | 확신 |
|---|---|---|---|
| `server_egress`·모든 웹 검색 공급자의 사설·루프백·링크로컬·메타데이터·미지정·CGNAT·멀티캐스트 차단 | 충족 (IPv6 변환 대역 빈틈은 지적 2) | • `SsrfGuard.kt:129-149`: `0/8`, `10/8`, `100.64/10`, `127/8`, `169.254/16`, `172.16/12`, `192.168/16`, `224/4`, `240/4`, `::/128`, `::1/128`, `fc00::/7`, `fe80::/10`, `ff00::/8`, 문서용 대역을 막는다.<br>• `:154-160`은 Java의 `isAnyLocal/isLoopback/isLinkLocal/isSiteLocal/isMulticast`도 함께 본다.<br>• LLM `server_egress`는 `LlmGatewayService.kt:371`, 검색은 `SearchGatewayService.kt:185`에서 매 시도 직전에 `verifyPublicEgress`를 부른다.<br>• 검색에는 사설 경로 분기가 아예 없다. | 높음 |
| DNS 혼합 응답(공인+사설) Fail-Closed | 충족 | • `SsrfGuard.kt:209-213`: 해석된 주소를 모두 검사하고, 하나라도 걸리면 403이다.<br>• 해석 결과가 비어도 403이다(`:208`).<br>• 해석에 실패해도 403이다(`:22-23`).<br>• 단위 시험: `LlmGatewayTests.kt:42-44`. | 높음 |
| HTTP 301/302/307/308 자동 추적 금지 | 충족 | • 두 HttpClient 모두 `Redirect.NEVER`다(`LlmGatewayService.kt:61`, `SearchGatewayService.kt:58`).<br>• 응답 상태가 300~399면 403으로 막는다(`SsrfGuard.kt:235-238`, 호출은 `LlmGatewayService.kt:299`, `SearchGatewayService.kt:203`).<br>• 302로 메타데이터 주소를 돌려주는 모의 서버 종단 시험: `LlmGatewayTests.kt:165-169`, `:221-223`. | 높음 |
| `private_cidr_allowlisted`를 조직 소유자만 쓰기 | 충족 | 네 겹으로 막는다.<br>• `GATEWAY_MANAGE`는 `Relation.SELF`, `personOnly`이고 대상은 조직이다(`PermissionRules.kt:142`). 그래서 조직 소유자만 통과한다.<br>• 개인 범위로 이 경로를 쓰면 400이다(`LlmGatewayService.kt:137-139`).<br>• DB CHECK가 있다(`V18:32`).<br>• 화면도 잠근다(`GatewayForm.tsx:115`).<br>• 거부 시험: 운영자 403(`LlmGatewayTests.kt:245-248`), 개인 범위 400(`:254-257`). | 높음 |
| 허용 CIDR이 메타데이터 대역과 겹치지 않게 하기 | 충족 | • 등록 때 `169.254/16`, `fe80::/10`과 겹치면 거절한다. 부분 대역도 거절한다(`SsrfGuard.kt:168-172`).<br>• `/0`도 거절한다(`:85-87`).<br>• 호출 때도 해석된 주소가 링크로컬이면 다시 막는다(`:224-226`).<br>• IPv4 사상 표기(`::ffff:169.254.0.0/112`)는 Java가 IPv4로 바꾼 뒤 접두 길이가 32를 넘어 거절된다(`:77-83`). | 높음 |
| `client_local`은 중앙 서버 호출을 400으로 거부하고 개인끼리 격리 | 충족 (조직 범위 `client_local` 허용은 부채 7) | • 업스트림 호출 전에 400을 낸다(`LlmGatewayService.kt:210-213`). 거부도 사용량에 `blocked`로 남는다.<br>• 개인 엔드포인트의 대상 공개 범위는 `PERSONAL`이다(`Permissions.kt:306-308`).<br>• 목록·호출·사용량 SQL이 `scope='org' or owner_user_id=:me`로 거른다(`:92`, `:247`, `:387`).<br>• 시험: 400(`LlmGatewayTests.kt:272-274`), 조직 소유자도 남의 개인 엔드포인트를 부르면 404(`:277`). | 높음 |
| `/v1/**`에 `AuthInterceptor` 적용, CSRF | 충족 | • `AuthInterceptor.kt:108`이 `/v1/**`를 등록한다.<br>• 모든 `/v1` 처리기는 `@Access(AccessKind.PERSON)`이고 `permissions.person(...)`을 부른다(`OpenAiCompatApi.kt:57-72`).<br>• `required` 모드에서는 쿠키와 `X-CSRF-Token`을 요구한다(`AuthInterceptor.kt:84-95`).<br>• 다른 사이트에서 보낸 요청은 거절한다(`:45-47`).<br>• 인증 없는 401 시험: `LlmGatewayTests.kt:144-146`.<br>• OpenAI SDK식 Bearer 호출은 받을 수 없다(부채 1). | 높음 |
| `/api/gateway/**`의 `AccessKind.PERSON`·`permissions.person(...)` 일관성 | 충족 | `OpenAiCompatApi.kt`의 처리기 열 개 모두 같은 형태다. 서비스 쪽에서 다시 `facts.person`과 `requireOrg`를 거친다. | 높음 |
| `resolveActiveSecretForScope`의 `for share`, 범위·소유자 일치, `active` 확인 | 충족 | • `VaultService.kt`(diff 1515-1526): `select … for share`.<br>• 범위가 다르거나, 개인 범위인데 소유자가 다르면 403이다.<br>• `active`가 아니면 409다.<br>• 호출 때는 엔드포인트의 범위·소유자를 넘긴다(`LlmGatewayService.kt:215`, `SearchGatewayService.kt:155`). 등록 때도 같은 검사를 한다(`LlmGatewayService.kt:396-408`, `SearchGatewayService.kt:94-101`). | 높음 |
| 오류 응답에 비밀값·API 키가 나오지 않는다 | 충족 | • `BadGatewayException` 문구에는 공급자 종류, HTTP 상태, 예외 클래스 이름만 들어간다(`LlmGatewayService.kt:293`, `:301`, `:305`).<br>• 업스트림 본문을 응답에 다시 싣지 않는다.<br>• 시험: 429일 때 키가 응답에 없다(`LlmGatewayTests.kt:226-228`).<br>• 내부 IP가 문구에 나오는 문제는 고도화 4. | 높음 |
| DEC-0076 (`setup-token` 차단) | 충족 | • 키를 직접 받는 칸이 없다. 금고 참조만 받는다(`CreateLlmEndpointRequest`).<br>• 이름·주소·모델 칸에서 `sk-ant-oatNN-`와 `setup[_-]?token`을 거절한다(`LlmGatewayService.kt:130`, `:436-440`, `SearchGatewayService.kt:90-92`).<br>• 금고 자체도 Slice 1에서 같은 값을 거절한다.<br>• 시험: `LlmGatewayTests.kt:260-263`. | 높음 |
| DEC-0077 (같은 공급자 개인 계정 사이 자동 폴백 금지) | 충족 (실행 때 폴백은 아직 없음, 부채 3) | • 등록 때 개인→개인, 같은 `provider_kind`면 400이다(`LlmGatewayService.kt:415-417`).<br>• 남의 개인 엔드포인트와 다른 조직 엔드포인트는 404다(`:411-413`).<br>• `dispatchChat`(`:273-310`)은 `fallback_endpoint_id`를 읽지 않는다. 실행 때 자동 폴백 경로 자체가 없다.<br>• 시험: `LlmGatewayTests.kt:280-285`. | 높음 |
| V18을 기존 V17 설치본에 안전하게 적용할 수 있는가 | 충족 | • 새 표 셋과 인덱스만 만든다. 기존 표를 바꾸거나 자료를 옮기지 않는다.<br>• `application*.properties`, `deploy/**`, `.env.example`이 `changed-files.txt`에 없다. 새 필수 환경 변수도, 배포 스크립트 변경도 없다.<br>• 되돌리기: 세 표를 `drop`하면 된다. 기존 자료에는 영향이 없다. 다만 Flyway 이력 정리가 함께 필요하다. | 높음 |
| V18 FK·CHECK·인덱스 정합성 | 충족 (DB 수준 보강 여지는 부채 6) | • `organizations`·`users`·`vault_items`·자기 참조 FK가 있다.<br>• `scope`·`owner_user_id` 짝 CHECK(`:27-30`), 사설 경로는 조직만(`:32`), 자기 자신 폴백 금지(`:33`)가 있다.<br>• 목록·사용량 조회 순서에 맞는 인덱스가 있다(`:36-37`, `:56-57`, `:78`). | 높음 |
| 내보내기에서 남의 개인 엔드포인트·사용량·금고 비밀이 새지 않는가 | 충족 (거부 시험 없음, 지적 5) | • `ExportScope.kt:58-62`: 볼 수 없는 `lep_`를 숨긴다.<br>• 숨긴 ID를 참조하는 `llm_usage_events`(`endpoint_id`)와 `audit_log`(대상 ID)는 `referencesHidden` 반복(`:69-76`)으로 함께 빠진다.<br>• 비밀값은 원래 V18 표에 없다. `vault_item_versions`는 Slice 1부터 내보내지 않는다(`Export.kt:69`).<br>• `allowed_cidrs`(`text[]`)는 `json_agg`로 직렬화된다(`Export.kt:174`). | 중간 (코드로 추론, 내보내기 시험 없음) |
| 웹 `#gateway`와 `DESIGN.md`·`designRules.test.ts` 정합성 | 충족 | • `gateway.css`의 모든 값은 `tokens.css` 변수다. 쓰인 토큰이 실제로 있는 것을 확인했다(`tokens.css:12-120`). 색·px 글자 크기·그라데이션·굵은 왼쪽 테두리·이모지가 없다.<br>• 아이콘 `ai`가 있다(`Icon.tsx:27`).<br>• `DESIGN.md:104`(추가 줄)의 설명이 `screens.ts`·`FOOT_ITEMS`·잠금 문구와 같다. | 높음 |
| 웹에 민감값·로컬 경로가 없는가 | 충족 | 양식에 평문 키 칸이 없고 금고 ID만 받는다(`GatewayForm.tsx:133-136`). 시험 자료는 합성 값이다. | 높음 |
| 바뀐 모든 파일이 500줄 미만인가 | 충족 | • 가장 큰 파일은 `LlmGatewayService.kt` 482줄과 `VaultService.kt` 496줄이다.<br>• 나머지는 `Shell.tsx` 359, `Permissions.kt` 325, `LlmGatewayTests.kt` 303, `PermissionRules.kt` 298, `Export.kt` 282, `SearchGatewayService.kt` 253, `SsrfGuard.kt` 240줄이고, 다른 파일은 모두 그보다 작다.<br>• `VaultService.kt`는 500줄에 4줄 남았다(부채 9). | 높음 |

## 지적

| 번호 | 위치 | 검토 항목 | 근거 | 확신 | 병합 막음 |
|---|---|---|---|---|---|
| 1 | `SsrfGuard.kt:109-113`, `:205-215`; `LlmGatewayService.kt:279-291`; `SearchGatewayService.kt:185-195` | 3, 5(보안) | **SSRF 검사와 실제 연결이 DNS를 따로 해석한다.**<br>• `VerifiedEgressTarget`은 "연결 직전에 확인한 IP 목록"이라고 적혀 있다. 그런데 반환값을 쓰는 곳이 없다. `HttpClient`는 같은 호스트 이름을 다시 해석해 연결한다.<br>• `server_egress`는 활동 중인 구성원이면 누구나 **개인 범위**로 등록할 수 있다(`LlmGatewayService.kt:133-141`).<br>• 그래서 TTL 0으로 응답을 바꾸는 DNS(rebinding)를 쓰면, 검사는 공인 IP로 통과하고 연결은 루프백이나 메타데이터로 가는 틈이 이론상 있다.<br>• 지금은 JVM 기본 DNS 캐시(보안 관리자가 없으면 성공 결과를 30초 보관)가 두 번째 해석을 캐시에서 돌려줘 틈이 매우 좁다. 그러나 이 보호는 명시된 장치가 아니다. `networkaddress.cache.ttl`을 0으로 바꾸면 틈이 열린다.<br>• 서버는 아직 `127.0.0.1`에서만 받는다. 1단계 기준으로는 고도화 후보다(고도화 1). | 중간 (JVM 캐시 동작을 실측하지 않음) | 아니오 (고도화 후보, 우선 당김 권장) |
| 2 | `SsrfGuard.kt:129-149` | 3, 5(보안) | **IPv6 변환·내장 대역이 차단 목록에 없다.**<br>• NAT64 `64:ff9b::/96`, 6to4 `2002::/16`, IPv4 호환 `::/96`(예: `::7f00:1`)이 빠졌다.<br>• NAT64나 6to4가 있는 네트워크에서는 이 주소가 내부 IPv4로 이어질 수 있다.<br>• 보통 환경에서는 영향이 거의 없다. | 중간 | 아니오 (고도화 후보) |
| 3 | `LlmGatewayService.kt:204-236`; `PermissionRules.kt:143` | 1, 3 | **조직 엔드포인트 호출에 상한이 없다.**<br>• 활동 중인 구성원이면 누구나 조직 금고 키가 붙은 조직 엔드포인트를 횟수·토큰·비용 상한 없이 부를 수 있다.<br>• 기존 AI 계정(`work/usage-accounts`)에는 하루 상한과 멈춤 판정이 있다. 게이트웨이에는 상한도, 속도 제한도 없다.<br>• `GATEWAY_INVOKE`는 선언만 되어 있고 어디서도 판정하지 않는다.<br>• 비용 산식도 자리 표시 값이다(부채 4).<br>• 소유자 혼자 쓰는 지금은 피해가 없다. 2인 이상 운영 전에 상한이 필요한지 소유자가 정해야 한다. | 높음 (코드로 직접 확인) | 아니오 (고도화 후보·소유자 질문) |
| 4 | `LlmGatewayService.kt:377-394` | 1 | **`endpoint_id` 없이 `model`만 보내면 엉뚱한 엔드포인트로 갈 수 있다.**<br>• `default_model`이 같은 엔드포인트가 없으면 `candidates.firstOrNull()`, 즉 가장 최근에 바뀐 아무 엔드포인트로 보낸다.<br>• 결과 1: Anthropic 엔드포인트에 `gpt-…` 모델 이름이 그대로 가서 업스트림 4xx가 나고 502로 끝난다.<br>• 결과 2: 첫 후보가 `client_local`이면 서버 엔드포인트가 있어도 400이 난다.<br>• `/v1/models`의 `id`는 `default_model`이 비면 엔드포인트 **이름**인데(`:106`), 이름으로는 경로를 고르지 않는다.<br>• 자동 폴백은 아니다. 실패가 계기가 아니므로 DEC-0077 위반은 아니다.<br>• 웹 화면은 이 경로를 쓰지 않고, 시험은 모두 `endpoint_id`를 넘긴다.<br>• 고칠 방법: 모델이 맞지 않으면 404를 내고, 자동 선택 후보에서 `client_local`을 뺀다. | 높음 | 아니오 (OpenAI 호환 클라이언트 실사용 전에 고칠 것) |
| 5 | `LlmGatewayTests.kt` 전체, `ExportScope.kt:58-62` | 3, 7 | **격리 거부 시험이 호출 404 하나뿐이다.**<br>• 다음 경로는 SQL과 `canSee`로 막혀 있지만 시험이 없다.<br>&nbsp;&nbsp;(a) 남의 개인 엔드포인트가 `GET /api/gateway/endpoints`에 나오지 않는다.<br>&nbsp;&nbsp;(b) 남의 개인 엔드포인트 사용량이 `GET /api/gateway/usage`에 나오지 않는다.<br>&nbsp;&nbsp;(c) 남의 개인 엔드포인트를 토글하면 404다.<br>&nbsp;&nbsp;(d) 내보내기에서 남의 개인 `llm_endpoints`·`llm_usage_events`·감사 행이 빠진다.<br>• G31.2는 권한 밖 노출이 0건임을 거부 시험으로 확인하라고 한다.<br>• 코드로 읽은 범위에서 노출은 없었다. | 높음 (시험이 없다는 사실) | 아니오 (병합 전 추가 권장) |
| 6 | `LlmGatewayService.kt:238-267` | 3, 11 | **조직 엔드포인트 사용 기록이 모든 구성원에게 보인다.**<br>• 누가(`actor_id`) 어떤 모델로 몇 토큰을 썼는지가 활동 중인 구성원 모두에게 보이고, 내보내기에도 실린다.<br>• 개인 정보로 볼지는 정책 문제다. 개인 학습 기록을 비교·평가에 쓰지 않는다는 G28 취지와 맞는지 소유자가 정한다. | 중간 | 아니오 (소유자 질문) |
| 7 | 이 PR 범위 | 8, 12 | **PR이 크다.**<br>• 손으로 쓴 변경이 2,683줄이다. 기준의 400줄을 넘는다. 나누기를 검토했는지, 그 이유가 PR 본문에 있어야 한다.<br>• Slice 1(#55) 뒤처리도 함께 들어 있다.<br>&nbsp;&nbsp;- `docs/hardening-backlog.md`에 H-78~H-81을 옮겼다.<br>&nbsp;&nbsp;- `docs/core-modules/README.md` 모듈 5를 「기록 미작성」으로 등록했다.<br>• 같은 작업 번호(TSK-034)라 결론 1번 위반은 아니다. 다만 #55가 이 처리를 하지 않고 병합된 사실을 PR 본문에 적는 것이 좋다. | 높음 | 아니오 |

## 소유자 호출 조건

`changed-files.txt`(32개, `9f8b0e5..1052be7`)를 경로 표와 대조했다. 이름을 바꾸거나 지운 파일은 없다.

1. **조건 1(정책·권한·보안 경로)**: **해당**
   - `apps/server/src/main/kotlin/io/github/hanumoka/zmbaton/server/auth/AuthInterceptor.kt` (`**/auth/**`)
   - `apps/server/src/main/kotlin/io/github/hanumoka/zmbaton/server/permission/PermissionRules.kt` (`**/permission/**`)
   - `apps/server/src/main/kotlin/io/github/hanumoka/zmbaton/server/permission/Permissions.kt` (`**/permission/**`)
   - `apps/server/src/main/kotlin/io/github/hanumoka/zmbaton/server/permission/RecordVisibility.kt` (`**/permission/**`)
   - 경로 표 밖이지만 변경 종류로도 걸린다. 보안은 외부 입력 처리와 SSRF, 시크릿은 금고 주입, 권한은 내보내기 범위다.
     - `gateway/SsrfGuard.kt`, `gateway/LlmGatewayService.kt`, `gateway/SearchGatewayService.kt`, `gateway/OpenAiCompatApi.kt`, `gateway/GatewayModels.kt`
     - `vault/VaultService.kt`
     - `Export.kt`, `ExportScope.kt`
2. **조건 2(되돌릴 수 없는 변경)**: **해당**
   - `apps/server/src/main/resources/db/migration/V18__llm_and_search_core.sql` (DB 구조)
   - 배포 설정(`deploy/**`, `application*.properties`)은 바뀌지 않았다.
3. **조건 3(판정 불가)**: 해당하지 않는다.
4. **조건 4(작성 AI의 막음 지적 이견)**: 해당하지 않는다. 막음 지적이 없다.
5. **조건 5(막음 조건 면제 시도)**: 확인할 수 있는 범위에서는 해당하지 않는다.

**핵심 모듈**

- **모듈 5(금고 참조와 실행 주입)**: 첫 병합은 #55였다. 이 PR은 첫 병합이 아니다.
  - 다만 #55 때 하지 않은 「기록 미작성」 등록을 이 PR이 한다(`docs/core-modules/README.md:17`).
  - 그 줄의 PR 칸은 `#55`뿐이다. 병합하는 AI는 Slice 2의 PR 번호를 함께 적는다.
  - 범위를 검증하는 내부 복호화 주입이 새로 생겼다. 소유자는 모듈 5 기록의 「실패하면」 칸에 다음 셋을 넣어야 한다.
    - 범위가 맞지 않으면 403
    - 비활성 항목이면 409
    - `for share` 잠금
- **모듈 1(업무 판정·권한)**: `GATEWAY_MANAGE`·`GATEWAY_INVOKE`와 `lep` 대상이 더해졌다. 소유자는 모듈 1 기록의 해당 칸을 고친다.
- `docs/hardening-backlog.md`의 H-82 상태가 「고치는 중(Slice 2)」이다. 병합 때 「고침」으로 바꾼다.

## 확인한 것

- **추가 입력**:
  - `git-meta.txt`: HEAD `1052be7`, base `9f8b0e5`. 작성자 보고 결과도 들어 있다. 서버 50개 스위트 315건 통과, 웹 27개 파일 343건 통과, 웹 빌드 성공.
  - `changed-files.txt`: 32개.
  - `diff.patch`: 전문.
- **원본을 처음부터 끝까지 읽은 파일**:
  - `SsrfGuard.kt`, `LlmGatewayService.kt`, `SearchGatewayService.kt`, `OpenAiCompatApi.kt`, `GatewayModels.kt`
  - `V18__llm_and_search_core.sql`, `AuthInterceptor.kt`, `Export.kt`, `ExportScope.kt`, `LlmGatewayTests.kt`
  - `Gateway.tsx`, `GatewayForm.tsx`, `GatewayDetail.tsx`, `GatewayList.tsx`, `gateway.css`, `gatewayApi.ts`
- **diff로 읽은 부분**:
  - `ApiErrors.kt`, `Ids.kt`
  - `PermissionRules.kt`·`Permissions.kt`·`RecordVisibility.kt`·`VaultService.kt`의 바뀐 덩어리
  - `PermissionRulesTests.kt`, `gateway.test.tsx`, `Shell.tsx`, `screens.ts`, `problems.ts`, `shell.test.tsx`, `main.tsx`, `DESIGN.md`, `core-modules/README.md`, `hardening-backlog.md`
- **권한 판정 원본**:
  - `PermissionRules.kt:203-253`: `canSee`, `owns`, `check`의 `SELF` 분기.
  - `Permissions.kt:19-61`: `person`, `require`, `see`.
- **`designRules.test.ts`의 검사 항목**: 색, px 글자 크기, 그라데이션, 굵은 왼쪽 테두리, 대문자, 이모지. 이 항목으로 `gateway.css`와 `gateway/*.tsx`를 대조했다. `tokens.css`에서 사용한 토큰 16개가 정의되어 있는 것을 확인했다.
- **공개 저장소 보안**:
  - `diff.patch`에서 사용자 PC 절대 경로, 홈 경로, 계정 흔적, 키 모양 문자열, 비밀번호 대입을 찾았다.
  - 걸린 것은 setup-token 판별 정규식 두 줄과 고도화 목록 설명 한 줄뿐이다. 실제 키, 사내 정보, 개인 정보는 없다.
  - 시험 키는 `synthetic-…-${UUID}` 합성 값이다.
- **파일 줄 수**: 바뀐 파일 모두를 원본 기준으로 셌다. 모두 500줄 미만이다.

## 확인하지 않은 것

- **시험과 빌드를 직접 돌리지 않았다.** 아래는 작성자가 `git-meta.txt`에 적은 결과다. 이 검토자가 재현하지 않았다. 그 결과를 어느 커밋에서 돌렸는지도 `git-meta.txt`만으로는 확인할 수 없다.
  - `apps/server`의 `.\gradlew.bat test --rerun-tasks`: 50개 스위트, 315건, 실패·오류·건너뜀 0
  - `apps/web`의 `npm test`: 27개 파일, 343건 통과
  - `apps/web`의 `npm run build`: 성공
- 실제 상용 공급자(OpenAI·Anthropic·Tavily·Exa·DuckDuckGo) 호출, DNS rebinding 재현, JVM DNS 캐시 동작은 실측하지 않았다.
- V17 설치본에 V18을 실제로 적용하는 것과 Docker Compose 갱신 경로는 돌려 보지 않았다.
- PR 본문, 댓글, 소유자 결정 댓글을 읽지 못했다. 그래서 다음을 확인하지 못했다.
  - 변경 종류 표시
  - 소유자 호출 칸
  - 시험 환경과 버전
  - 400줄 초과에 대한 설명
- 결정 기록 DEC-0247·DEC-0076·DEC-0077과 TSK-034 수락 조건의 원문은 저장소 밖에 있어 읽지 못했다. 위의 충족 판정은 코드 주석, 지시서, 검토 기준에 적힌 요약을 기준으로 했다.
- `Requester.person`의 `local` 모드 동작, `workApi.call`이 CSRF 헤더를 붙이는 방식, `RecordVisibility`가 모르는 종류(`spr`)를 어떻게 다루는지는 원본을 열지 않았다.
- 1440px·390px 화면, 키보드 조작, 초점 이동을 브라우저에서 확인하지 않았다.

## 고도화 후보

작성 AI는 병합 전에 아래 항목을 `docs/hardening-backlog.md`(H-83부터)에 옮긴다.

1. **검증한 IP로만 연결하기** (지적 1)
   - `VerifiedEgressTarget.resolvedAddresses` 가운데 하나에 직접 연결하고, TLS SNI와 `Host` 헤더에는 원래 호스트 이름을 쓴다. 다른 방법으로 연결 시점에 IP를 다시 검사하는 사용자 정의 소켓 계층을 둘 수도 있다.
   - JVM DNS 캐시에 기대지 않게 한다.
   - 서버를 이 PC 밖으로 열기 전에 반드시 당긴다.
2. **IPv6 차단 목록 보강** (지적 2)
   - `64:ff9b::/96`, `64:ff9b:1::/48`, `2002::/16`, `::/96`, `2001:db8::/32`(문서용)을 더한다.
   - 6to4·NAT64는 내장된 IPv4를 꺼내 다시 검사한다.
3. **조직 게이트웨이 호출 상한** (지적 3)
   - 엔드포인트별·사람별 하루 호출 수와 토큰 상한을 둔다. 429 응답과 `blocked` 사용 기록을 남긴다.
   - `GATEWAY_INVOKE`를 실제 판정에 쓰거나 지운다.
4. **오류 문구의 내부 정보 줄이기**
   - SSRF 거부 문구가 해석된 IP를 보인다(`SsrfGuard.kt:211`, `:225`, `:228`).
   - 사설 경로 업스트림의 HTTP 상태도 그대로 보인다(`LlmGatewayService.kt:301`, `:305`).
   - 사람에게는 범주만 보이고, 자세한 값은 감사 기록에만 남긴다.
5. **응답 본문 크기 상한**
   - `BodyHandlers.ofString()`은 업스트림 본문을 끝까지 메모리에 읽는다(`LlmGatewayService.kt:291`, `SearchGatewayService.kt:195`).
   - 상한(예: 수 MB)을 넘으면 502로 끊는다.
6. **`server_egress`의 평문 `http` 금지**
   - 공인망으로 나가는 경로에 `http://`를 허용하면 API 키가 평문으로 나간다(`SsrfGuard.kt:186`).
   - `server_egress`와 검색은 `https`만 받게 한다.
7. **허용 CIDR 경로의 남은 위험 대역**
   - 소유자가 명시하면 루프백(`127/8`)·미지정(`0/8`)·멀티캐스트도 허용된다(`SsrfGuard.kt:218-232`). 시험이 `127.0.0.1/32`에 기대고 있다.
   - 소유자 확인을 한 번 더 받게 하거나, 따로 표시한 시험 설정에서만 허용한다.

## 부채 후보

1. **OpenAI 호환이라고 했지만 SDK로 부를 수 없다** (`OpenAiCompatApi.kt:57-72`, `AuthInterceptor.kt:56-59`, `V18:45`)
   - `Authorization: Bearer …`는 세션 토큰으로 간주되어 거절된다. `/v1/**`는 사실상 브라우저 쿠키와 CSRF로만 부를 수 있다.
   - `virtual_key_id` 칸은 있지만 발급·검증 코드가 없다.
   - 「OpenAI 호환」의 범위를 PR 본문과 화면 문구에 적거나, 가상 키를 다음 묶음으로 계획한다.
2. **개인 엔드포인트 토글이 쓰기 권한 대신 `Act.READ`로 판정된다** (`LlmGatewayService.kt:189-191`)
   - 결과는 소유자만 바꿀 수 있어서 맞다. 그러나 의미가 어긋난다.
   - `SELF` 관계의 개인 관리 Act(예: `GATEWAY_PERSONAL_MANAGE`)를 쓰는 편이 판정 한 곳 원칙에 맞다.
3. **`fallback_endpoint_id`는 저장만 되고 쓰이지 않는다** (`LlmGatewayService.kt:154-157`, `:273-310`)
   - 웹 양식에도 칸이 없다.
   - 지금 DEC-0077은 등록 때 검증으로만 지켜진다. 실행 때 폴백을 구현하면 그 경로에서 다시 검증하고 시험해야 한다.
4. **비용 산식이 자리 표시 값이다** (`LlmGatewayService.kt:433-434`)
   - 토큰당 2·6 마이크로달러로 고정되어 있다. 그런데 칸 이름(`cost_usd_micros`)과 화면은 실제 비용처럼 보인다.
   - 가격표 기반 산식으로 바꾸거나 「추정치」라고 표시한다. 기존 AI 계정 화면의 「가격표 환산」 표기와 맞춘다.
5. **양식 초기값이 처음 그릴 때 한 번만 정해진다** (`GatewayForm.tsx:23`, `:26`, `:115`)
   - 범위와 실행 경로의 초기값을 처음 그릴 때의 `canManageGateway`로 정한다.
   - 범위를 조직에서 개인으로 바꿔도 이미 고른 `private_cidr_allowlisted`가 남는다. 이때 서버가 400으로 막으므로 자료 손상은 없다.
6. **V18의 DB 수준 정합성 보강** (`V18__llm_and_search_core.sql`)
   - `llm_endpoints`에는 `search_providers`(`:75`)와 달리 `unique (org_id, name)`가 없다.
   - `allowed_cidrs`가 사설 경로에서만 쓰인다는 규칙과 `vault_item_id`·`endpoint_id`의 같은 조직 여부를 앱만 검사한다.
   - 다음 마이그레이션에서 CHECK나 복합 FK를 고려한다.
7. **조직 범위 `client_local` 허용 여부**
   - DB와 앱 모두 조직 범위의 `client_local`을 허용한다. 「개인 PC 로컬 LLM」이라는 정의와 맞는지는 DEC-0247 원문으로 소유자가 확인한다.
8. **조직 엔드포인트의 내부망 정보가 모든 구성원에게 보인다**
   - 조직 엔드포인트의 `base_url`과 `allowed_cidrs`가 모든 구성원의 목록 응답과 화면에 보인다.
   - 소유자 1인 운영에서는 문제가 없다. 팀 운영 전에 공개 범위를 정한다.
9. **`VaultService.kt`가 500줄에 가깝다**
   - 496줄이다. 다음 금고 변경에서 500줄을 넘으면 내부 복호화 포트(`resolveActiveSecret*`)를 따로 떼는 것을 검토한다.
