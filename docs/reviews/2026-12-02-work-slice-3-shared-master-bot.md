# 독립 검토 기록: `work/slice-3-shared-master-bot` (`331447c`, 2차 최종)

## AI 검토 결과

- **적용한 기준**: zm-baton 검토 기준 v0.5 (`docs/review-standard.md`). 1차 독립 검토 기록(추가 입력 폴더의 `review-round1.md`)과 그 기록의 지적·고도화·부채 목록을 대조 기준으로 함께 썼다.
- **검토자**: Claude Code CLI 2.1.333 / Claude Opus 5.5 (`claude-opus-5-5`) / 세션 `3519cbb9-f1a6-435c-b370-02cd2a9c6873` (실행기 영수증 기준 기재)
  - 실행기 버전과 세션 번호는 병합하는 AI가 실행기 영수증을 보고 적는다.
  - 이 세션은 읽기 전용 2차 독립 검토만 맡았다.
  - 파일을 고치지 않았고 시험과 셸 명령도 돌리지 않았다. 세션은 읽기·찾기 도구(Read, Grep, Glob)만 쓸 수 있었다.
- **작성자**: Antigravity / 세션 `4387c783-0d55-4879-bc38-0ecad713ffed`
- **독립성 근거**:
  - 작성 실행기는 Antigravity이고 검토 실행기는 Claude Code다. 서로 다른 실행기다.
  - 이 세션은 작성 대화도, 1차 검토 대화(세션 `3bb7ef96-e820-41ce-84a2-5603587c5a1e`)도 이어받지 않았다.
  - 받은 입력은 다음뿐이다.
    - 작업 폴더의 원본 파일
    - 추가 입력 폴더의 `git-meta.txt`·`changed-files.txt`·`review-round1.md`·`diff-round2.patch`·`diff.patch`
    - 지시서
- **검토한 커밋**: `331447c1ddba6bd5c12d498d21991c3688c1ad8c` (`331447c`)
  - 1차 검토 커밋은 `4c401c3`이다.
  - 기준 커밋은 `4fc0bfc6b2cbcf095f70a3d6ab32c2a058f5c780`(`4fc0bfc`, `main`)이다.
  - `git-meta.txt`의 `head_sha`는 검토한 커밋과 같다. `git_status`는 `clean`이다.
- **판정**: **병합 가능(기술 판정)**
  - 1차에서 병합을 막은 지적 두 건이 모두 해소되었다.
    - **1차-1**: `chat.css`가 쓰는 CSS 변수 25종이 모두 `tokens.css`에 정의되어 있다. 중첩된 `.chat-screen`은 `.chat-main`으로 바뀌었다.
    - **1차-2**: 동기 `bot_turn`은 이제 `maxAttempts = 1`로 들어간다. 그래서 턴이 실패하면 바로 끝 상태 `failed`가 되고 `#inbox`에 `bot_failure`가 생긴다. `queued`에 영원히 남는 경로는 사라졌다. `draft_work`의 `Act.WORK_CREATE` 검사는 `WorkItemApi`와 같은 역할 판정이다.
  - 1차의 병합을 막지 않는 권고도 대부분 반영되었다.
    - 1차-5: 격리·거부 시험 5종을 더했다.
    - 고도화 1: 다른 요청자나 다른 채널이 같은 `idempotency_key`를 쓰면 409로 막는다.
    - 부채 1: 주석을 실제 동작에 맞게 고쳤다.
    - 나머지 항목은 `H-90`~`H-95`로 백로그에 옮겼다.
  - 이번에 새로 적은 지적 7~10번은 모두 병합을 막지 않는다.
  - 「지금도 지키는 선 셋」에 닿는 것도 없다.
    - `diff-round2.patch`에 비밀값·개인 정보·절대 경로가 없다.
    - 2차 변경에는 마이그레이션이나 설정 변경이 없다.
    - 서버가 받는 주소 설정도 바뀌지 않았다.
- **소유자 호출 조건**: **해당한다.**
  - PR 전체(`4fc0bfc..331447c`)가 조건 1(권한·보안 경로)과 조건 2(DB 구조)에 걸린다. 1차와 같다.
  - 이 판정은 기술 판정이다. 병합하려면 소유자의 결정이 PR 댓글로 따로 있어야 한다.
  - 파일 목록은 아래 「소유자 호출 조건」 절에 있다.
- **소유자 호출 근거**: 확인 못 함. PR 본문과 댓글을 읽을 수 없었다.

## 이전 지적 대조 결과

| 회차·번호 | 항목 | 결과 | 근거 | 확신 |
|---|---|---|---|---|
| 1차-1 (막음) | `chat.css`가 `tokens.css`에 없는 CSS 변수 13개를 쓴다 | **해소** | • `chat.css` 전문(200줄)에서 `var(--…)` 이름을 모두 모아 `tokens.css:7-132`와 대조했다. 정의 안 된 이름은 0개다.<br>• 쓰는 이름은 25종이다: `--s-1`~`--s-6`, `--w-text`, `--w-aside`, `--rule`, `--c-rule`, `--c-rule-strong`, `--c-ink`, `--c-ink-2`, `--c-paper`, `--c-canvas`, `--fs-xs`·`--fs-sm`·`--fs-md`·`--fs-lg`, `--r-sm`·`--r-md`, `--c-warn`·`--c-warn-tint`, `--c-accent`·`--c-accent-tint`.<br>• 1차에서 없던 13개(`--w-page`, `--line`, `--line-strong`, `--ink`, `--ink-muted`, `--bg`, `--bg-panel`, `--t-xs`~`--t-lg`, `--warn`, `--ok`)는 더 이상 쓰지 않는다.<br>• `1px solid`는 `var(--rule) solid`로, 직접 쓴 폭 `17rem`은 `var(--w-aside)`로 바뀌었다(`chat.css:19`, `:43`).<br>• `Chat.tsx:113`의 안쪽 `div`는 `chat-main`이 되었다. `.chat-screen`은 `Chat.tsx:88` 한 곳에만 남는다.<br>• `apps/web` 전체에서 `chat-screen`·`chat-main`을 찾았다. 시험 코드는 이 클래스 이름에 기대지 않는다.<br>• 새로 생긴 사소한 디자인 어긋남은 지적 7번에 적었다. | 높음 |
| 1차-2 (막음) | 실패한 대화 턴이 `queued`로 영원히 남고 `bot_failure`에 닿지 않는다 | **해소** | • `BotTurnOrchestrator.kt:153-162`가 `enqueue(..., maxAttempts = 1)`을 부른다. `DurableExecutionService.kt:59`의 `coerceIn(1, 10)`을 거쳐 그대로 1로 저장된다.<br>• `claimById`가 `attempt_count`를 1로 올린다(`:124`).<br>• 실패는 `catch (e: RuntimeException)`이 받는다(`BotTurnOrchestrator.kt:234-236`). `failOrRetry`에서 `1 >= 1`이므로 `exhausted`가 되고, 그다음이 이어진다(`DurableExecutionService.kt:193-208`).<br>&nbsp;&nbsp;1. 상태를 `failed`로, `completed_at`을 지금으로 바꾼다.<br>&nbsp;&nbsp;2. `bot.execution.failed` 아웃박스 행을 쓴다.<br>&nbsp;&nbsp;3. 요청자에게 `#inbox` `bot_failure`를 만든다.<br>&nbsp;&nbsp;4. 감사 기록을 남긴다.<br>• `runTurn`에는 `@Transactional`이 없다. `ChatApi.kt:97-105`의 처리기에도 없다. `failOrRetry`는 다른 빈의 `@Transactional` 메서드라서 원래 예외가 다시 던져져도 실패 상태는 커밋된다.<br>• 리스가 만료돼 스케줄러가 회수할 때도 `max_attempts = 1`이라 바로 `failed`로 끝난다. 다시 시도하지 않는다.<br>• 1차가 짚은 결과 (a)~(c)를 다시 보았다.<br>&nbsp;&nbsp;(a) 실행은 `failed`로 보인다.<br>&nbsp;&nbsp;(b) `bot_failure`가 실제 경로에서 생긴다.<br>&nbsp;&nbsp;(c) 사람 메시지만 남는 것은 그대로지만, 실패가 `#inbox`로 알려진다.<br>• 시험: `BotMasterTests.kt:232-243`. 경합 때 실패를 두 번 기록할 수 있는 점은 지적 8번에 적었다. | 높음 (코드로 직접 확인. 시험은 작성자 보고) |
| 1차-2 (부속) | `draft_work`의 `Act.WORK_CREATE` 권한 검사 | **동작함** | • `BotTurnOrchestrator.kt:336`이 `permissions.require(actor, Act.WORK_CREATE, Target("org", orgId, orgId, owner = …))`를 부른다. `workItems.create`보다 먼저다.<br>• `WORK_CREATE`의 역할은 `REQUESTER`·`ASSIGNEE`·`OPERATOR`이고, 관계는 기본값 `ANY`다(`PermissionRules.kt:112`).<br>• `check`의 순서는 이렇다(`PermissionRules.kt:231-245`).<br>&nbsp;&nbsp;1. 사람인지 본다.<br>&nbsp;&nbsp;2. 구성원인지 본다.<br>&nbsp;&nbsp;3. 대상을 볼 수 있는지 본다. 조직 대상은 `ORG` 공개라 구성원은 볼 수 있다.<br>&nbsp;&nbsp;4. 같은 조직인지 본다.<br>&nbsp;&nbsp;5. 역할을 본다.<br>&nbsp;&nbsp;6. `ANY`이므로 통과한다.<br>• 결과는 `WorkItemApi.kt:46`의 `permissions.person(…, Act.WORK_CREATE)`(대상 없음)과 같다.<br>• 같은 꼴의 조직 대상 호출이 `Org.kt:213`, `LoginAdministration.kt:61`, `BotProfileService.kt:327`에 이미 있다.<br>• 역할이 없으면 `ForbiddenException`이 나고 403이 된다(`ApiErrors.kt:27`). 이것이 `RuntimeException`이라 위 실패 경로로 이어진다. | 높음 |
| 1차-3 | 승인자 역할이 없는 사람의 `solo_bot` 제안은 아무도 닫을 수 없다 | 미변경 (백로그 `H-90`) | • 코드는 바뀌지 않았다.<br>• 새 시험 `BotMasterTests.kt:227-230`이 이 상태를 실제로 만든다. 운영자의 제안이 403을 받고 `waiting_approval`에 남는다. 그래서 2인 이상 운영 전에 소유자가 정해야 할 일이 더 분명해졌다. | 높음 |
| 1차-4 | 새로 만든 조직 봇 프로필·LLM 연결이 쓰이지 않는다 | 미변경 (백로그 `H-91`) | 관련 diff가 없다. | 높음 |
| 1차-5 | 격리·거부 시험이 일부 경로에만 있다 | **해소** | (a) 남의 실행에 `decide`를 보내면 404다: `BotMasterTests.kt:216`.<br>(b) 승인자 역할이 없는 사람이 판정하면 403이다: `:230`. 운영자는 `operator` 역할만 있고(`:188`), `BOT_APPROVAL_DECIDE`에는 `APPROVER`가 필요하다(`PermissionRules.kt:146`).<br>(c) `GET /api/bot/executions`에 남의 실행이 없다: `:217-220`. 서비스는 `canSee`로 거른다(`DurableExecutionService.kt:258`).<br>(d) 내보내기에서 V19 표 여섯이 남의 것을 뺀다: `:245-255`.<br>&nbsp;&nbsp;• `chat_channels`·`chat_messages`(`channel_id`)·`durable_executions`·`bot_sessions`(`channel_id`)·`outbox_events`(`execution_id`)·개인 `bot_profiles`를 본다.<br>&nbsp;&nbsp;• 열 이름은 V19와 맞는다(`V19:62`, `:85`, `:112`, `:127`). 모음 이름도 `Export.kt:139-144`와 맞는다.<br>&nbsp;&nbsp;• `getValue`를 써서, 모음이 없으면 시험이 실패한다.<br>(e) 실패한 동기 턴은 `failed`와 `bot_failure`로 끝난다: `:232-243`. 응답 키 `idempotency_key`는 `BotModels.kt:93`의 `@JsonProperty`와 맞는다.<br>보강하면 좋은 점은 지적 10번에 적었다. | 높음 (시험 코드) / 중간 (실행은 작성자 보고) |
| 1차-6 | PR이 크다(손으로 쓴 변경 2,663줄) | 확인 못 함 | • 2차를 더하면 `changed-files.txt` 기준 28개 파일, 2,732줄이 더해졌다.<br>• PR 본문에 나누기를 검토했는지와 그 이유가 있는지는 읽을 수 없었다. | — |
| 1차 고도화 1 | 멱등 키를 요청자·채널에 묶기 | **부분 해소** | • `BotTurnOrchestrator.kt:163-166`: 요청자나 채널이 다르면 `ConflictException`을 던져 409가 된다. 남의 이전 메시지 본문을 돌려주던 노출 경로가 닫혔다.<br>• 시험: `BotMasterTests.kt:224-226`(다른 요청자).<br>• 같은 요청자가 같은 채널에 같은 키로 다른 본문을 보내는 경우는 아직 거부하지 않는다. 이것은 `H-92`로 옮겼다. | 높음 |
| 1차 고도화 2 | 같은 키 재전송 때 실패한 실행 처리 | 백로그 기재 불완전 | • `H-92`의 출처 칸에 「고도화 2」가 있다.<br>• 그러나 내용 칸에는 「실패한 실행에 같은 키가 다시 오면 200, `deduplicated=true`, 메시지 없음으로 답한다」는 사실과 그 처리 방향이 없다(지적 9번). | 높음 |
| 1차 고도화 3·4·5·6·8 | 원자성과 리스, 동시 생성, 공용 채널 문맥, 조직 엔드포인트, 아웃박스 | 백로그 이관 | `H-92`(3), `H-91`(4), `H-93`(5·6), `H-94`(8) | 높음 |
| 1차 고도화 7 | 격리 거부 시험 보강 | **해소** | 1차-5와 같다. | 높음 |
| 1차 부채 1 | 주석의 `ActorKind.BOT` | **해소** | `BotTurnOrchestrator.kt:35-37`이 이제 「요청한 사람이 볼 수 있는, `visibility <> 'personal'` 공유 기록만 질의한다」고 적는다. 실제 구현과 맞는다. | 높음 |
| 1차 부채 2·3 | 이월 효과, 포인터 원문, 프롬프트 중복 | 백로그 이관 (일부 누락) | • `H-94`가 이월 요약 주입, 포인터 저장소, 중복 제거를 담았다.<br>• 다음 두 가지는 빠졌다(지적 9번).<br>&nbsp;&nbsp;- 자동 이월 때 실행과 메시지가 서로 다른 `bot_session_id`를 가리킨다.<br>&nbsp;&nbsp;- 이월 임계치를 겹친 가드레일이 아니라 기본 봇 가드레일에서 읽는다. | 높음 |
| 1차 부채 4·5·8 | 가드레일 강제, `#inbox` 봇 항목, 파일 크기 | 백로그 이관 | • `H-95`에 들어갔다.<br>• `BotTurnOrchestrator.kt`는 실제로 490줄이다. `H-95`는 「485줄」로 적었다(지적 9번). | 높음 |
| 1차 부채 6·7 | V19의 앞당긴 값과 `like '%kind%'` 제약 매칭, 손으로 정의한 타입 | 백로그 기재 불완전 | `H-95`의 출처 칸에는 「부채 6·7」이 있다. 그러나 내용 칸과 방향 칸에 해당 서술이 없다(지적 9번). | 높음 |

## 지적

| 번호 | 위치 | 검토 항목 | 근거 | 확신 | 병합 막음 |
|---|---|---|---|---|---|
| 7 | `apps/web/src/chat/chat.css:196-200`, `apps/web/src/chat/ChatMessages.tsx:97` | 12 (웹 디자인 규칙) | **「기록 완료」 상태 배지가 강조색을 쓴다.**<br>• `data-tone='ok'`가 `--c-accent`·`--c-accent-tint`를 쓴다.<br>• `apps/web/DESIGN.md:44`는 강조색을 「주 동작, 현재 선택, 포커스에만」 쓰라고 한다. `:45`는 상태색을 강조색과 따로 두라고 한다. `tokens.css:5`, `:21`, `:28`의 주석도 같다.<br>• 이 배지는 사람 승인 기록이 끝났다는 **상태** 표시다. 같은 카드 안의 「승인」 단추(`btn-primary`)와도 색이 겹친다.<br>• 글자(「기록 완료」)가 함께 있어 색만으로 상태를 전하지는 않는다. `designRules.test.ts`는 이것을 검사하지 않는다.<br>• 고칠 방법(둘 중 하나):<br>&nbsp;&nbsp;- `ok` 배지를 중립색(`--c-ink-2`, `--c-rule-strong`)으로 둔다.<br>&nbsp;&nbsp;- 소유자가 「정상」 상태색 토큰을 새로 정한다. | 높음 | 아니오 |
| 8 | `DurableExecutionService.kt:187-220`; `BotTurnOrchestrator.kt:220-236` | 4, 6 | **`failOrRetry`가 지금 상태를 확인하지 않아, 드문 경합에서 실패를 두 번 기록하거나 끝난 실행을 `failed`로 덮을 수 있다.**<br>• 경우 1(리스 경합):<br>&nbsp;&nbsp;1. LLM 응답이 60초 리스보다 늦는다.<br>&nbsp;&nbsp;2. 스케줄러가 먼저 `failOrRetry`를 부른다. `max_attempts = 1`이라 `failed`가 되고 `bot_failure` 1건이 생긴다.<br>&nbsp;&nbsp;3. 그 뒤 `complete`가 409를 낸다.<br>&nbsp;&nbsp;4. `catch`가 `failOrRetry`를 한 번 더 부른다. `bot_failure`·아웃박스·감사 기록이 한 벌 더 생긴다.<br>&nbsp;&nbsp;5. 그런데 봇 메시지는 이미 저장되어 있다.<br>• 경우 2: `complete`·`markWaitingApproval`가 성공한 뒤 응답을 만들다 예외가 나면, `succeeded`나 `waiting_approval`이 `failed`로 덮인다. 앞의 경우에는 `bot_proposal` 항목도 남는다.<br>• 둘 다 드문 타이밍이다. 1차 고도화 3(`H-92`)의 연장이다.<br>• 고칠 방법:<br>&nbsp;&nbsp;- `failOrRetry`의 갱신에 `state = 'running'` 조건을 붙이고, 바뀐 행이 0이면 아무것도 하지 않는다.<br>&nbsp;&nbsp;- 또는 `catch`에서 리스 소유자를 넘겨 확인한다. | 중간 (코드로 추론. 실측하지 않음) | 아니오 (고도화 후보) |
| 9 | `docs/hardening-backlog.md:156`, `:158`, `:159` | 12 (문서 사실) | **백로그로 옮긴 내용 일부가 출처 칸에만 있고, 내용·방향 칸에는 없다.**<br>• `H-92`: 고도화 2의 내용이 없다. 실패(`failed`)한 실행에 같은 키가 다시 오면 200, `deduplicated=true`로 답하고 메시지 없이 실행 상태만 돌려준다. 이때 다시 시도할지, 실패를 알릴지가 정해지지 않았다.<br>• `H-94`: 부채 2의 세부가 빠졌다.<br>&nbsp;&nbsp;- 자동 이월이 실행을 넣은 뒤에 일어나 `bot_session_id`가 어긋난다(`BotTurnOrchestrator.kt:179-184`).<br>&nbsp;&nbsp;- 임계치를 기본 봇 가드레일에서 읽는다.<br>• `H-95`: 출처는 「부채 6·7」을 적는데 다음 서술이 없다.<br>&nbsp;&nbsp;- 부채 6: V19의 앞당긴 값과 `pg_get_constraintdef … like '%kind%'` 매칭(다음 마이그레이션부터 제약 이름을 명시).<br>&nbsp;&nbsp;- 부채 7: `BotModels.kt`·`chatApi.ts`를 손으로 정의한 것(`packages/contracts`로 옮길지).<br>• `H-95`: 「485줄」로 적었다. 원본 `BotTurnOrchestrator.kt`는 490줄이다. `changed-files.txt`의 490 추가와도 맞는다.<br>• 고칠 방법: 위 문구를 해당 칸에 한 줄씩 더하고 줄 수를 고친다. 문서만 바뀌는 수정이다. | 높음 | 아니오 |
| 10 | `BotMasterTests.kt:216-255` | 7 | **새 격리 시험이 「없음」만 확인하고 「있음」 대조가 없다. 일부 분기는 시험이 없다.**<br>• 내보내기 단언 여섯은 모두 `assertFalse(… any …)`다. 행 키 이름(`channel_id`, `execution_id`)이 바뀌거나 내보내기가 빈 목록을 내도 통과한다. 운영자 자신의 `opChId` 채널·메시지·실행이 **들어 있다**는 단언을 함께 두면, 시험이 늘 통과하는 꼴이 되는 것을 막는다.<br>• `GET /api/bot/executions` 격리(`:217-220`)도 같다. 운영자 자신의 `opPropId`가 목록에 있다는 단언이 없다.<br>• 409 방어는 「다른 요청자」만 시험한다. 「같은 요청자·다른 채널」 분기(`BotTurnOrchestrator.kt:164`의 `channelId` 비교)는 시험이 없다. 지금은 `solo_bot`이 사람마다 하나뿐이라 이 경우를 만들 수 없어 영향이 작다.<br>• 실패 시험은 403(`draft_work`) 경로만 다룬다. LLM 게이트웨이 오류 경로는 같은 `catch`를 지나므로 코드상 같게 동작한다. | 높음 (시험 코드) | 아니오 |

## 소유자 호출 조건

`changed-files.txt`(28개, `4fc0bfc..331447c`)를 검토 기준의 경로 표와 대조했다.

- 1차의 27개에 `docs/hardening-backlog.md`가 더해졌다. 이 파일은 호출 조건 경로가 아니다.
- 2차 diff(`4c401c3..331447c`)가 바꾼 파일은 여섯이다: `BotTurnOrchestrator.kt`, `BotMasterTests.kt`, `Chat.tsx`, `chat.css`, `hardening-backlog.md`, 그리고 줄 수 통계에 반영된 `changed-files.txt`의 같은 항목들. 이 가운데 보호 경로에 드는 파일은 없다.
- 이름을 바꾸거나 지운 파일은 없다.

1. **조건 1(정책·권한·보안 경로)**: **해당** (PR 전체 기준)
   - `apps/server/src/main/kotlin/io/github/hanumoka/zmbaton/server/permission/PermissionRules.kt` (`**/permission/**`)
   - `apps/server/src/main/kotlin/io/github/hanumoka/zmbaton/server/permission/Permissions.kt` (`**/permission/**`)
   - `apps/server/src/main/kotlin/io/github/hanumoka/zmbaton/server/permission/RecordVisibility.kt` (`**/permission/**`)
   - 경로 표 밖이지만 변경 종류로도 걸린다.
     - 권한: 봇 제안의 승인 상태 전이, 내보내기 범위, 2차에서 더한 `draft_work`의 `WORK_CREATE` 판정과 멱등 키 409. 파일은 `bot/BotTurnOrchestrator.kt`, `bot/DurableExecutionService.kt`, `bot/BotProfileService.kt`, `bot/ChatApi.kt`, `Export.kt`, `ExportScope.kt`다.
     - 보안: 외부 입력 처리. 도구 출력과 LLM 프롬프트 조립이다.
2. **조건 2(되돌릴 수 없는 변경)**: **해당** (PR 전체 기준)
   - `apps/server/src/main/resources/db/migration/V19__bot_master_and_chat_core.sql` (DB 구조)
   - 2차에서 V19는 바뀌지 않았다. 되돌리는 순서는 1차 기록을 따른다.
   - 배포 설정(`deploy/**`, `application*.properties`)은 바뀌지 않았다.
3. **조건 3(판정 불가)**: 해당하지 않는다. 판정은 「병합 가능(기술 판정)」이다.
4. **조건 4(작성 AI의 막음 지적 이견)**: 해당하지 않는다. 작성 AI는 1차 막음 지적 두 건을 고쳐서 받아들였다. 이번 회차에는 막음 지적이 없다.
5. **조건 5(막음 조건 면제 시도)**: 확인할 수 있는 범위에서는 해당하지 않는다.
   - 1차 막음 지적은 면제받지 않고 코드를 고쳐서 해소했다.
   - 다만 2차 서버 검증은 일부 스위트만 돌렸다(아래 「확인하지 않은 것」). 병합하는 AI는 병합 전에 `331447c`에서 전체 시험 결과를 PR에 붙인다. 그렇지 않으면 결론 7번(G26.2)에 닿을 수 있다.

**핵심 모듈**

- **모듈 1(업무 판정·권한·승인)**: 첫 병합은 #17이었다. 이 PR은 첫 병합이 아니다.
  - 새로 생긴 것:
    - `BOT_ORG_MANAGE`·`BOT_APPROVAL_DECIDE`
    - `approvals.target_kind='durable_execution'`
    - 대상 `chn`·`bot`·`dex`
    - 봇 경로의 `WORK_CREATE` 판정
  - 소유자는 모듈 1 기록의 해당 칸을 고친다. 「승인자 없는 `solo_bot` 제안」(`H-90`)은 「실패하면」 칸에 들어갈 내용이다.
- **모듈 5(금고 참조와 실행 주입)**: 코드 변경은 없다.
  - 봇은 Slice 2 게이트웨이를 거쳐 금고 주입을 간접으로 쓸 뿐이다.
  - `docs/core-modules/README.md:17`의 `#55, #56` 표기 보정만 들어 있다(1차에서 반영). 2차에서는 바뀌지 않았다.
- **모듈 6(마스터 관찰과 공지)**: 첫 병합은 #11이었다. 이 PR은 첫 병합이 아니다.
  - 상시 공용 마스터 봇의 관찰 범위가 새로 생겼다. 요청자 기준 공유 기록만 보고(DEC-0050), `manager_notes`는 보지 않는다.
  - 2차에서는 다음 실패 처리가 정해졌다. 소유자는 모듈 6 기록의 「무엇을 하는가」와 「실패하면」 칸을 고친다.
    - 동기 턴은 한 번만 시도한다.
    - 실패하면 바로 `failed`가 되고 `#inbox` `bot_failure`로 알린다.
  - `docs/core-modules/README.md:18`의 모듈 6 줄은 아직 Slice 3 내용을 담지 않았다. 병합 조건은 아니다.

## 확인한 것

- **추가 입력**:
  - `git-meta.txt`: HEAD `331447c`, 1차 `4c401c3`, base `4fc0bfc`, `clean`. 작성자 보고 결과도 들어 있다.
    - 1차 전체 서버 시험: `4c401c3`에서 51개 스위트 317건, 실패·오류·건너뜀 0
    - 2차 서버 대상 시험: `331447c`에서 `BotMasterTests`·`ExportTests`·`OrgMigrationTests`·`PermissionRulesTests`, 17건 통과
    - 웹: `331447c`에서 `npm test` 28개 파일 346건 통과, `npm run build` 성공
  - `changed-files.txt`: 28개.
  - `review-round1.md`: 1차 기록 전문.
  - `diff-round2.patch`: `4c401c3..331447c` 전문.
- **원본을 처음부터 끝까지 읽은 파일**:
  - `apps/web/src/tokens.css`(132줄), `apps/web/src/chat/chat.css`(200줄), `apps/web/src/chat/Chat.tsx`(139줄)
  - `bot/BotTurnOrchestrator.kt`(490줄), `bot/DurableExecutionService.kt`(316줄)
  - `BotMasterTests.kt`(289줄)
- **대조한 기존 원본**:
  - `PermissionRules.kt:60-99`(`Target`, `Relation`), `:112`, `:145-146`, `:228-256`(`check`)
  - `Permissions.kt:25-46`(`person`, `require`)
  - `WorkItemApi.kt:46`, `ChatApi.kt:96-105`, `ApiErrors.kt:27-28`
  - `ExportScope.kt:55-92`, `Export.kt:139-144`
  - `V19`의 `create table`과 `channel_id`·`execution_id` 열
  - `BotModels.kt:89-125`의 `@JsonProperty`
  - `ChatMessages.tsx:60-105`
  - `apps/web/DESIGN.md:34`, `:44-45`
  - `docs/core-modules/README.md` 전문
  - `docs/hardening-backlog.md:142-159`
  - `docs/review-standard.md` 전문
- **형식 기준**: `docs/reviews/2026-12-01-work-slice-1-vault-builtin-core.md`.
- **파일 줄 수**:
  - 2차에서 바뀐 파일은 원본에서 셌다: `BotTurnOrchestrator.kt` 490, `BotMasterTests.kt` 289, `chat.css` 200, `Chat.tsx` 139, `hardening-backlog.md` 161.
  - 나머지 바뀐 파일은 1차 이후 바뀌지 않았다. 1차 기록대로 가장 큰 것은 `Permissions.kt` 377줄이다.
  - 모두 500줄 미만이다. `BotTurnOrchestrator.kt`는 500줄까지 10줄 남았다. 다음 봇 변경 전에 나눠야 한다(`H-95`).
- **공개 저장소 보안**:
  - `diff-round2.patch`에서 사용자 PC 절대 경로, 홈 경로, 계정 흔적, 키 모양 문자열, 비밀번호 대입을 찾았다.
  - 새로 들어간 줄에는 시험용 합성 키 접두(`cross-user-key-`, `sync-fail-`)와 합성 표시 이름뿐이다. 실제 키, 사내 정보, 개인 정보는 없다.

## 확인하지 않은 것

- **시험과 빌드를 직접 돌리지 않았다.** 이 세션은 읽기 전용이고 셸을 쓸 수 없다. 위 결과는 작성자가 `git-meta.txt`에 적은 것이고, 이 검토자가 재현하지 않았다.
- **`331447c`에서 서버 전체 시험을 돌린 결과가 없다.** 2차 서버 검증은 네 스위트 17건만이다. 전체 51개 스위트 결과는 `4c401c3`의 것이다.
  - 2차 서버 변경은 `BotTurnOrchestrator.kt`와 `BotMasterTests.kt` 둘뿐이다. 그래서 다른 스위트에 영향이 있을 가능성은 낮다고 추론한다.
  - 그래도 병합 전에 `331447c`에서 `.\gradlew.bat test --rerun-tasks`를 돌려 PR에 붙여야 한다(G26.2).
- 브라우저에서 `#chat`을 열지 않았다. 토큰 교체 뒤의 실제 렌더링, 1440px·390px 폭, 키보드 조작과 초점 이동은 확인하지 않았다.
- LLM 엔드포인트를 연결한 턴, LLM 오류(502) 때의 실패 경로, 리스 만료 경합(지적 8번)은 실측하지 않았다.
- PR 본문, 댓글, 소유자 결정 댓글을 읽지 못했다. 그래서 다음을 확인하지 못했다.
  - 변경 종류 표시
  - 소유자 호출 칸
  - 시험 환경과 버전
  - 400줄을 넘는 변경을 나눌지 검토했는지
- 2차에서 바뀌지 않은 파일은 다시 정독하지 않고 1차 기록의 결과를 받아들였다. 대상은 `V19`, `BotProfileService.kt`, `ChatApi.kt`, 권한 파일 셋, `Export.kt`, 웹 `ChatComposer.tsx`·`chatApi.ts`·`chat.test.tsx`다.
- `LlmGatewayService`의 예외 계층이 모두 `RuntimeException`인지는 원본을 열어 확인하지 않았다. 아니라면 그 예외는 `catch`를 지나쳐 1차-2 결함이 그 경로에만 남는다. Kotlin 서비스 예외의 관례로 보아 가능성은 낮다.
- 결정 기록 DEC-0050·DEC-0185·DEC-0247과 TSK-034 수락 조건의 원문은 저장소 밖에 있어 읽지 못했다.

## 고도화 후보

작성 AI는 병합 전에 아래 항목을 `docs/hardening-backlog.md`에 옮긴다. 기존 항목에 덧붙여도 된다.

1. **`failOrRetry`가 지금 상태를 확인하게 하기** (지적 8번, `H-92`에 덧붙임)
   - 갱신에 `state = 'running'` 조건(가능하면 리스 소유자도)을 붙인다.
   - 바뀐 행이 0이면 아웃박스·`bot_failure`·감사 기록을 쓰지 않는다.
   - 그러면 리스 경합 때 실패가 두 번 기록되거나 끝난 실행이 `failed`로 덮이는 일을 막는다.
2. **멱등 키가 있는지 엿볼 수 있는 응답 줄이기**
   - 다른 사람의 키를 보내면 409, 없는 키를 보내면 200이다. 그래서 같은 조직 구성원이 남의 키가 있는지 확인할 수 있다.
   - 지금은 서버가 UUIDv7로 키를 만들고 웹은 키를 보내지 않아 영향이 거의 없다.
   - 외부 클라이언트가 키를 직접 보내기 전에, 고유 범위를 `(org_id, requested_by_user_id, idempotency_key)`로 좁히는 것을 검토한다. 새 마이그레이션이 필요하다.
3. **실패한 실행에 같은 키가 다시 올 때의 응답** (지적 9번, `H-92` 문구 보강)
   - 지금은 200, `deduplicated=true`, 메시지 없음이다.
   - 409나 별도 상태 코드로 실패를 분명히 알릴지, 새 시도를 허용할지 정한다.
4. **격리 시험의 「있음」 대조와 남은 분기** (지적 10번)
   - 내보내기와 `GET /api/bot/executions`에 운영자 자신의 행이 있다는 단언을 더한다.
   - 공용 채널이 생기면 「같은 요청자·다른 채널」 409 시험을 더한다.

## 부채 후보

1. **「정상」 상태색 토큰이 없다** (지적 7번)
   - 상태색은 막힘·경고 둘뿐이다. 그래서 완료나 정상 표시에 강조색을 빌려 쓰게 된다.
   - 중립색으로 둘지, 새 토큰을 둘지 소유자가 정한다.
2. **`BotTurnOrchestrator.kt`가 490줄이다**
   - 1차 부채 8의 예측대로 500줄 가까이 왔다. 다음 봇 변경은 먼저 나눠야 한다.
   - 나눌 곳은 모드 실행(`executeMode`, `tryInvokeBoundEndpoint`, 대체 답)과 승인 판정(`decideApproval`)이다.
3. **백로그 문구를 출처와 맞추기** (지적 9번)
   - `H-92`·`H-94`·`H-95`의 내용 칸이 출처 칸이 가리키는 1차 항목을 모두 담도록 한 줄씩 보강한다.
   - `H-95`의 줄 수를 490으로 고친다.

---

**정리**: 1차 막음 지적 두 건(`chat.css` 토큰, 실패한 턴의 `queued` 고착)과 권고 항목(격리·거부 시험 5종, 다른 요청자·채널의 멱등 키 409, 주석 정정, `H-90`~`H-95` 이관)이 반영되었다. 그래서 기술 판정은 **병합 가능**이다. 지적 7~10번은 병합을 막지 않는다.

병합 전에 두 가지가 필요하다.
1. `331447c`에서 서버 전체 시험 결과를 PR에 붙인다.
2. 소유자 호출 조건 1·2에 걸리므로, 소유자의 결정을 PR 댓글로 받는다.
