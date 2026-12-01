# 독립 검토 기록: `work/slice-0-org-owner-guard` (`8209a62`)

## AI 검토 결과

- **적용한 기준**: zm-baton 검토 기준 v0.5 (`docs/review-standard.md`)
- **검토자**: Claude Code CLI 2.1.333 / Claude Opus 5.5 (`claude-opus-5-5`) / 세션 `f4a7c2d1-8e3b-4c9a-91d6-2b5e7a8c4f10` / 역할: 읽기 전용 독립 검토. 파일을 고치지 않았고, 시험과 셸은 돌리지 않았다.
- **작성자**: Antigravity / 세션 `4387c783-0d55-4879-bc38-0ecad713ffed`
- **독립성 근거**: 검토자와 작성자는 실행기(Claude Code와 Antigravity)도 세션 번호도 다르다. 검토자는 작성 세션의 대화를 이어받지 않았다. 받은 것은 지시서와 추가 입력 폴더의 `diff.patch`, `changed-files.txt`, `git-meta.txt`뿐이고, 나머지는 저장소 원본 파일을 직접 읽었다.
- **검토한 커밋**: `8209a62441ac94bb8fbe3f48baf6067b986f0e8f`. 기준 커밋은 `origin/main` `522f5f9dc124fda43e820644d4aeabaaabdef644`다.
- **판정**: **병합 가능(기술 판정)**
  - 수락 조건 1~4를 서버 코드가 막는 것을 코드로 확인했다. 비소유자 운영자의 `operator` 부여·해제, 운영자 정지·해제, 혼합 패치의 부분 반영, 거절 감사 행 유실이 모두 막힌다.
  - 「병합 막음」 지적은 없다.
  - 다만 소유자 호출 조건 1에 걸린다. 이 기술 판정만으로는 병합하지 않는다. 소유자의 병합 결정이 PR 댓글로 있어야 한다.
- **소유자 호출 조건**: **해당**. 조건 1에 걸린 파일은 `apps/server/src/main/kotlin/io/github/hanumoka/zmbaton/server/permission/PermissionRules.kt`(경로 패턴 `**/permission/**`)다. 아래 「소유자 호출 조건」 절에 자세히 적었다.
- **소유자 호출 근거**: 확인 못 함. 검토자는 PR 본문과 댓글을 열람하지 않았다.

## 중점 항목 결과

| 항목 | 결과 | 근거 | 확신 |
|---|---|---|---|
| 1-a. 비소유자 `OPERATOR`가 `addPerson`으로 `operator`를 가진 사람을 추가 | 막힘(403). DB 쓰기 없음. 거절 감사 보존 | `Org.kt:211-214`. 역할을 해석한 직후, `insert`보다 먼저 `permissions.require(..., Act.ADMIN_MANAGE, ...)`를 부른다. `Permissions.kt:43-52`는 감사를 남긴 뒤 `ForbiddenException`을 던진다. `@Transactional(noRollbackFor = [ForbiddenException::class])`(`Org.kt:208`)이라 감사 행이 커밋된다. 시험: `OrgAdminAuthorityTests.kt`가 `refusedAudits` 증가를 확인한다. | 높음(코드). 시험은 직접 돌리지 않았다 |
| 1-b. `updatePerson`으로 일반 구성원에게 `operator` 부여, 기존 운영자에게서 `operator` 박탈 | 막힘 | `Org.kt:250-257`. 현재 역할과 다음 역할에서 `operator` 포함 여부가 달라지면 `ADMIN_MANAGE`를 요구한다. 부여와 해제를 모두 잡는다. | 높음 |
| 1-c. 운영자 대상 `status` 변경(정지·해제), 자기 자신(운영자) 정지 | 막힘 | `Org.kt:258-264`. `targetIsAdmin`이면 `active`·`inactive` 어느 쪽이든 `ADMIN_MANAGE`를 요구한다. 대상이 자신이어도 같은 경로를 탄다. | 높음 |
| 1-d. 혼합 패치(`display_name`·`status`와 `roles` 동시 전송)의 부분 반영, 「박탈과 정지 동시 전송」 우회 | 막힘 | `Org.kt:247-264`에서 모든 검증·권한 판정을 끝낸 뒤에야 `Org.kt:266-290`이 쓴다. `targetIsAdmin`은 패치 적용 전 행 값(`currentRoles`)으로 한 번만 계산한다. 그래서 `roles`에서 `operator`를 빼면서 `status`를 바꾸는 요청도 둘 다 권한 판정을 받는다. | 높음 |
| 1-e. 동시성(`for update`) | 적절 | `Org.kt:234`가 대상의 `memberships` 행을 잠근다. 그래서 소유자의 동시 승격·강등과 비소유자의 정지가 직렬화된다. 서버 관리 이전(`ServerAdministration.kt:105-121`)은 설치 행 → `users` 행 순서로 잠그고 `memberships`는 잠그지 않는다. 그래서 `updatePerson`(`memberships` 행 → 설치 행 → `users` 갱신)과 순환 대기가 생기지 않는다. 다만 잠금 순서 설명 주석은 고도화 후보 H2로 적었다. | 중간 |
| 1-f. `noRollbackFor`의 안전성 | 지금 코드에서는 안전 | 두 메서드 모두 `ForbiddenException`을 던질 수 있는 곳은 `permissions.require`뿐이고, 모두 첫 DB 쓰기보다 앞에 있다. 쓰기 뒤에 부르는 `sessions.endForPerson`(`SessionService.kt:288`)과 `sessions.audit`(`SessionService.kt:722`, 트랜잭션 아님)은 `ForbiddenException`을 던지지 않는다. `Permissions.require`는 `@Transactional`이 아니다. 그래서 안쪽 트랜잭션이 롤백 전용으로 표시돼 `UnexpectedRollbackException`이 나는 경로도 없다. 다만 앞으로 쓰기 뒤에 403이 생기면 부분 커밋이 되는 유지보수 위험이 있다(고도화 후보 H1). | 중간 |
| 1-g. `OrgView.canManageAdmins` 계산과 웹 계약 일치 | 일치 | 서버 `Org.kt:185-191`은 `Target("org", orgId, orgId, owner = owner)`를 두고 `ADMIN_MANAGE`를 판정한다. 변경 API의 판정 대상(`Org.kt:213`, `Org.kt:245`)과 같다. 웹 `orgApi.ts`는 `can_manage_admins?: boolean`을 더했다. | 높음 |
| 1-h. 웹 fallback `org.can_manage_admins ?? org.can_manage` | 동작은 무해하나 기본값이 관대함 | 지금 서버는 이 필드를 늘 직렬화한다. 그래서 fallback은 서버와 웹 버전이 어긋날 때만 쓰인다. 그때 비소유자 운영자에게 잠금 없이 조작이 보이지만, 서버가 403으로 거절하므로 권한 경계는 무너지지 않는다. 컴포넌트 기본값 `canManageAdmins = true`도 마찬가지로 관대하다(지적 4). | 높음 |
| 2-a. 조직 소유자의 관리자 관리 동작 | 유지 | `owns(a, t)`는 `a.person == t.owner`다(`PermissionRules.kt:213`). 소유자는 운영자 부여·해제, 운영자 정지·해제가 모두 허용된다. 시험이 소유자의 승격·강등·정지·해제를 확인한다. 소유자가 `addPerson`으로 운영자를 추가하는 경우는 시험이 없다(지적 3). | 높음 |
| 2-b. 비소유자 운영자의 일반 구성원 추가·비관리자 역할 변경·정지·해제 | 유지 | `operator` 포함 여부가 바뀌지 않으면 추가 판정이 없다. 시험이 201·200 응답과 DB 값을 확인한다. | 높음 |
| 2-c. 소유자 정지·역할 제거 시 `409` | 유지 | `Org.kt:241-243`. 이 검사는 권한 판정보다 먼저 온다. 그래서 비소유자 운영자가 소유자를 정지하려 해도 403이 아니라 409가 난다. 시험은 소유자 본인과 비소유자 운영자 두 경우를 모두 확인한다. 서버 관리자 비활성화의 409(`ServerAdministration.kt:81-86`)도 `status` 경로에서 그대로 부른다. | 높음 |
| 2-d. API 응답 코드·오류 문구·`permission.refused` 감사 | 유지·추가 | 새 거절 문구는 「이 일(관리자 역할·정지 관리)은 조직 소유자만 한다」(`PermissionRules.kt:238-240`)다. 그런데 `kind == "org"`인 `SELF` 판정은 원래 있던 `LOGIN_MANAGE`에도 적용된다. 그래서 로그인 관리 거절 문구도 「본인만 한다」에서 「조직 소유자만 한다」로 바뀐다(지적 6). | 높음 |
| 3. 시험 유효성(고치기 전 코드에서 실패하는가) | 대체로 가른다 | `OrgAdminAuthorityTests.kt`: 고치기 전 코드는 운영자 포함 추가에 201을 준다. 그래서 첫 403 단언에서 실패한다. `PermissionRulesTests.kt`: `Act.ADMIN_MANAGE`가 없으면 컴파일부터 실패한다. `org.test.tsx`: 고치기 전 코드에는 잠금 문구가 없다. 그래서 `toContain`에서 실패한다. 반면 `shell.test.tsx`의 새 단언은 고치기 전 코드에서도 통과하는 회귀 기준선이다. 이번 변경을 가르는 시험은 아니다(지적 7). | 중간(코드를 읽어 추론. 시험은 돌리지 않았다) |
| 4-a. `apps/web/DESIGN.md` 준수 | 대체로 준수. 경미한 불일치 있음 | 자물쇠와 이유를 보이는 `<Locked>` 문법과 서버 거절 이유 표시를 따른다. 새 토큰이나 색 값은 쓰지 않았다. 다만 `OrgForm.tsx`는 `<Locked>`를 쓰지 않고 같은 마크업을 손으로 다시 썼다. 「운영자」·「관리자」 용어가 섞였고, `DESIGN.md`의 조직 화면 설명도 갱신하지 않았다(지적 5). | 높음 |
| 4-b. 파일 크기·공개 저장소 보안 | 1,000줄 초과 없음. `Org.kt` 577줄 | `Org.kt`는 변경 전 544줄이었고 이번에 33줄 늘었다. diff hunk 머리로 계산했다. 500줄을 넘으므로 PR 본문에 이유가 있어야 한다(지적 8). diff에는 절대 경로, 비밀값, 사내 정보가 없다. 시험 자료의 이름은 합성 값이다. | 높음 |
| 4-c. 소유자 호출 조건 | 조건 1 해당 | `**/permission/**` 경로의 `PermissionRules.kt`가 바뀌었다. 변경 종류도 「권한」이다(`Org.kt`). | 높음 |

## 지적

| 번호 | 위치 | 검토 항목 | 근거 | 확신 | 병합 막음 |
|---|---|---|---|---|---|
| 1 | `apps/server/src/main/kotlin/io/github/hanumoka/zmbaton/server/Org.kt:250-257`, `Org.kt:211-214` | 3. 권한을 코드가 막는가 | 소유자 전용으로 바꾼 것은 `operator` 역할뿐이다. 비소유자 운영자는 여전히 `master_admin`(마스터 관리자) 역할을 다른 구성원이나 자기 자신에게 부여·해제할 수 있다. `master_admin`은 `NOTICE_JUDGE`의 override다(`PermissionRules.kt:128`). TSK-034의 범위가 `operator`로 명시돼 있어 수락 조건 위반은 아니다. 하지만 「관리자」 역할을 소유자 전용으로 둔다는 취지와 어긋날 수 있다. 결정 기록 DEC-0146 등은 비공개라 원문으로 확인하지 못했다. 소유자에게 질문으로 넘긴다. | 낮음(정책 해석) | 아니오 |
| 2 | `Org.kt:247-257`, `apps/web/src/org/OrgControls.tsx:100-104` | 1. 수락 조건 / 11. 부채 후보 | 비소유자 운영자가 다른 운영자의 이름과, `operator`를 제외한 역할(예: `assignee` 추가·제거)은 바꿀 수 있다. 서버와 웹이 같은 동작이라 계약은 일치한다. 「관리자 대상 조작은 소유자만」으로 읽는다면 범위가 더 넓어야 한다. 이 동작을 의도했는지 PR 본문에 한 줄 적기를 권한다. | 낮음(정책 해석) | 아니오 |
| 3 | `apps/server/src/test/kotlin/io/github/hanumoka/zmbaton/server/OrgAdminAuthorityTests.kt` | 7. 시험이 충분한가 | 경계 시험 공백이 셋 있다. (1) 소유자가 `addPerson`으로 `operator`를 가진 사람을 추가하는 허용 시험이 없다. (2) `updatePerson` 거절 때 `permission.refused` 감사 행이 남는지 단언하지 않는다. `refusedAudits`는 `addPerson` 거절에만 쓴다. (3) 비소유자 운영자가 운영자 대상의 비관리자 역할만 바꾸는 허용 경로(지적 2의 동작)를 시험이 고정하지 않는다. | 높음 | 아니오 |
| 4 | `apps/web/src/org/Org.tsx:430`, `OrgDetail.tsx:173`, `OrgControls.tsx` 기본값 `canManageAdmins = true`, `OrgForm.tsx:595` | 3. 권한(화면) / 11. 부채 후보 | fallback(`?? org.can_manage`)과 prop 기본값 `true`가 「허용」 쪽으로 기운다. 서버가 막으므로 권한 우회는 아니다. 다만 새 호출부가 prop을 빠뜨리면 조작이 잠금 없이 보였다가 403을 받는다. 기본값을 `false`로 두거나 prop을 필수로 바꾸기를 권한다. | 높음 | 아니오 |
| 5 | `apps/web/src/org/OrgForm.tsx:638-643`, `OrgControls.tsx:506`, `OrgControls.tsx:543`, `apps/web/DESIGN.md` 조직 화면 항목 | 설계 규칙 3, `DESIGN.md` | 세 가지다. (1) 같은 잠금 표시를 `OrgControls.tsx`의 `Locked` 부품으로 쓰지 않고 `OrgForm.tsx`에 같은 마크업으로 다시 썼다. (2) 문구가 「운영자 역할 부여·해제…」, 「관리자의 활동 상태…」, 「관리자 역할·정지 관리」로 섞인다. 화면 역할 이름은 「운영자」이고, 「관리자」는 「서버 관리자」·「마스터 관리자」와 헷갈릴 수 있다. (3) 「구성원 로그인 계정」처럼 소유자 전용 조작을 `DESIGN.md`에 적어 둔 선례(108행)가 있는데, 이번 잠금 규칙은 적지 않았다. | 높음 | 아니오 |
| 6 | `apps/server/src/main/kotlin/io/github/hanumoka/zmbaton/server/permission/PermissionRules.kt:238-240` | 2. 계약(오류 문구) | `Relation.SELF`이고 대상이 `org`이면 거절 문구가 「본인만 한다」에서 「조직 소유자만 한다」로 바뀐다. 그래서 기존 `LOGIN_MANAGE` 거절 문구도 함께 바뀐다. 의미상으로는 개선이다. 하지만 기존 응답 문구에 기대는 시험이나 화면이 있는지 이 검토에서 다 확인하지 못했다. 작성자 보고로는 전체 시험이 통과했다. PR 본문 「무엇을 바꿨나」에 이 부수 변경을 적어야 한다. | 중간 | 아니오 |
| 7 | `apps/web/src/shell.test.tsx:44-45` | 7. 시험 | 새 단언은 회귀 기준선이라 고치기 전 코드에서도 통과한다. 검사 범위도 좁다. `id === 'ade'`이거나 라벨에 「터미널」이 든 경우만 잡으므로, 예를 들어 `terminal` id나 `ADE` 라벨은 잡지 못한다. PR 본문에서 이 시험을 「변경을 가르는 시험」으로 적지 않아야 한다. | 높음 | 아니오 |
| 8 | `apps/server/src/main/kotlin/io/github/hanumoka/zmbaton/server/Org.kt`(577줄) | 8. 파일 크기 | 500줄을 넘는 손으로 쓴 파일이다. 변경 전 544줄에서 33줄 늘었다. 기준상 PR 본문에 이유를 적어야 한다. 1,000줄 막음선과는 거리가 멀다. | 높음 | 아니오 |
| 9 | `Org.kt:250-264` | 1. 실패 경로 | 판정 순서 때문에 `{"roles":[…,"operator"], "status":"bogus"}` 같은 요청은 400이 아니라 403을 받는다. 역할 권한 판정이 상태 값 검증보다 먼저 오기 때문이다. 거절 자체는 맞으나 오류의 우선순위가 사용자 입장에서 덜 직관적이다. | 높음 | 아니오 |

## 소유자 호출 조건

| 조건 | 해당 여부 | 걸린 파일·근거 |
|---|---|---|
| 1. 정책·권한·보안 경로의 파일 변경 | **해당** | `apps/server/src/main/kotlin/io/github/hanumoka/zmbaton/server/permission/PermissionRules.kt`(경로 패턴 `**/permission/**`). 경로 표 밖이지만 변경 종류가 「권한」인 `apps/server/src/main/kotlin/io/github/hanumoka/zmbaton/server/Org.kt`(업무 판정의 권한)도 같은 이유로 소유자 호출 대상으로 본다(v0.4 확장 1). |
| 2. 되돌릴 수 없는 변경(DB 구조, 배포 설정) | 해당 없음 | 변경 11개 파일에 `apps/server/src/main/resources/db/migration/**`, `deploy/**`, `application*.properties`가 없다. |
| 3. 검토 결과 「판정 불가」 | 해당 없음 | 이 검토의 판정은 「병합 가능(기술 판정)」이다. |
| 4. 작성 AI의 「병합 막음」 지적 이견 | 해당 없음(지금 시점) | 「병합 막음」 지적이 없다. 다만 위 조건 1 「해당」 판정에 작성 AI가 동의하지 않으면 이 조건에 걸린다. |
| 5. 병합 막음 조건 면제 시도 | 확인 못 함 | PR 본문과 댓글을 열람하지 않았다. |

- 소유자 호출 근거(PR 「소유자 호출」 칸, 소유자 결정 댓글): 확인 못 함.
- 핵심 모듈: 모듈 1(업무 판정: 작업 상태 전이·권한·승인)의 `PermissionRules.kt`를 건드렸다. 이 모듈이 이미 병합돼 있으므로 첫 병합은 아닌 것으로 보인다. `docs/core-modules/README.md`는 열지 않았다. 기준상 첫 병합 뒤 권한·계약을 바꾸는 PR이면 소유자가 기록의 해당 칸을 고친다.

## 확인한 것

- 추가 입력 폴더의 `diff.patch`, `changed-files.txt`, `git-meta.txt`를 전부 읽었다. 변경은 11개 파일, 368줄 추가, 67줄 삭제다. HEAD는 `8209a62`, 기준은 `522f5f9`다.
- `AGENTS.md`, `docs/review-standard.md`(v0.5 전체), `apps/web/DESIGN.md`의 조직 화면·구성원 로그인 항목을 읽었다.
- 변경된 서버 파일 `Org.kt`와 `PermissionRules.kt`는 HEAD 기준 전문을 읽었다.
- 연관 호출부를 읽었다: `permission/Permissions.kt`(`require`, `PermissionFacts`), `admin/ServerAdministration.kt`(`guardPersonStatus`, 잠금 순서), `SessionService.kt`의 `audit`와 `endForPerson` 선언과 트랜잭션 표시.
- 웹 변경(`Org.tsx`, `OrgControls.tsx`, `OrgDetail.tsx`, `OrgForm.tsx`, `orgApi.ts`)과 `OrgControls.tsx`의 `Locked` 부품 정의를 읽었다.
- 저장소 전체에서 `memberships`의 `insert`·`update`와 `users.status` 갱신을 검색했다. 역할과 상태를 바꾸는 경로는 `Org.kt`의 `addPerson`·`updatePerson`(그리고 V13 마이그레이션의 초기 행)뿐이다. 다른 API로 우회하는 경로는 찾지 못했다.
- `OrgController`(`Org.kt:493-510`)가 두 변경 API 모두에서 먼저 `ORG_MANAGE`(운영자, 사람만)를 요구하는 것을 확인했다. 그래서 세션·기기 토큰은 이번 경로에 들어오지 못한다.
- diff 안에서 절대 경로, 비밀값, 사내 저장소 이름이 없는 것을 확인했다.

## 확인하지 않은 것

- **시험과 빌드를 검토자가 직접 돌리지 않았다.** 이 세션은 셸 실행이 막혀 있다. 아래는 작성자가 보고한 결과이고, 검토자는 재현하지 않았다.
  - `apps/web`: `npm test`(25파일 337건 통과), `npm run build`(`tsc --noEmit -p . && vite build`) 통과
  - `apps/server`: `.\gradlew.bat test --rerun-tasks`(46스위트 307건 통과, 실패·오류·건너뜀 0)
- 시험이 고치기 전 코드에서 실패하는지는 코드를 읽어 추론만 했다. 실제로 되돌려 돌려 보지 않았다.
- 변경된 시험 파일은 diff 범위만 읽었다. `org.test.tsx`의 `detail`·`team` 도우미와 `shell.test.tsx`의 `SCREENS` 정의 전문, 시험 도우미 `AuthHttp`와 `TestcontainersConfiguration`은 열지 않았다.
- `OrgDetail.tsx`, `Org.tsx`, `orgApi.ts`, `OrgForm.tsx`는 diff와 일부 줄만 읽었다. 전문은 보지 않았다.
- `LOGIN_MANAGE` 거절 문구 변경(지적 6)에 기대는 다른 서버 시험이나 웹 코드가 있는지 전수 검색하지 않았다.
- PostgreSQL의 실제 잠금 동작(`for update` 대기 뒤 다시 읽기, 교착)은 실행해 보지 않았다. 순환 대기가 없다는 판단은 코드를 읽은 추론이다.
- DEC-0146, DEC-0168~DEC-0173, DEC-0248, DEC-0093 등 결정 기록 원문은 비공개 저장소에 있어 읽지 못했다. 지적 1·2의 정책 해석은 근거가 부족하다.
- PR 본문, PR 댓글, CI 결과, 소유자 결정 댓글은 열람하지 않았다.
- `docs/core-modules/README.md`와 `docs/hardening-backlog.md`는 열지 않았다.
- 화면을 브라우저로 렌더링해 보지 않았다. 1440px·390px, 키보드 조작, 초점 이동이 대상이다.

## 고도화 후보

- **H1.** `@Transactional(noRollbackFor = [ForbiddenException::class])`의 유지보수 위험이다.
  - 지금은 모든 `require`가 첫 쓰기보다 앞에 있어 안전하다.
  - 앞으로 `addPerson`·`updatePerson` 안에서 쓰기 뒤에 `ForbiddenException`을 던지는 코드가 생기면 부분 커밋된다.
  - 대안은 둘이다. 거절 감사를 `REQUIRES_NEW`로 별도 트랜잭션에 쓰는 방식, 또는 권한 판정 단계와 쓰기 단계를 메서드로 나누는 방식이다. 최소한 「판정은 모두 쓰기 전에」라는 불변식을 주석으로 남기기를 권한다.
- **H2.** `ServerAdministration` 클래스 주석의 잠금 순서와 실제 순서가 다르다.
  - 주석은 「설치 행이 어떤 사용자 행 잠금보다 먼저」라고 적는다. 그런데 `updatePerson`은 이제 `memberships` 행을 먼저 잠그고 그다음 설치 행을 잠근다.
  - 지금 이 조합으로 교착이 생기는 경로는 찾지 못했다. 앞으로 설치 행을 쥔 채 `memberships`를 잠그는 경로가 생기면 교착 위험이 생긴다. 잠금 순서를 문서로 정해 두기를 권한다.
- **H3.** `master_admin` 역할을 부여·해제할 권한이 운영자에게 남아 있다(지적 1). 소유자가 정책을 정하면 같은 `ADMIN_MANAGE` 판정으로 넓힐 수 있다.
- **H4.** 웹 권한 표시의 기본값을 「거절」 쪽으로 바꾼다(지적 4). `canManageAdmins` 기본값을 `false`로 두고, fallback을 `?? false`로 바꾼다.
- **H5.** 거절 시험을 보강한다(지적 3). `updatePerson` 거절의 감사 행 단언, 소유자가 운영자를 추가하는 허용 시험, 운영자 대상의 비관리자 역할 변경 허용 시험을 더한다.
- **H6.** 터미널·ADE 미노출 기준선 시험의 검사 범위를 넓힌다(지적 7). id와 라벨을 금지 목록으로 대조한다.
