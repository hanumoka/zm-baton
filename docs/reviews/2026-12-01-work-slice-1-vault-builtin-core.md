# 독립 검토 기록: `work/slice-1-vault-builtin-core` (`f182a8c`, 3차 최종)

## AI 검토 결과

- **적용한 기준**: zm-baton 검토 기준(`docs/review-standard.md`), 2차 독립 검토 기록(추가 입력 폴더의 `review-round2.md`)과 그 기록이 따른 1차 지적 목록
- **검토자**: Claude Code CLI 2.1.333 / Claude Opus 5.5 (`claude-opus-5-5`) / 세션 `d9e4f12a-3b7c-48e0-9651-82a1c4f7e309`
  - 이 세션의 역할은 읽기 전용 3차 최종 독립 검토다.
  - 파일을 고치지 않았다. 시험과 셸 명령도 돌리지 않았다. 세션이 읽기·찾기 도구(Read, Grep, Glob)만 쓰도록 제한되어 있었다.
- **작성자**: Antigravity / 세션 `4387c783-0d55-4879-bc38-0ecad713ffed`
- **독립성 근거**:
  - 작성 실행기는 Antigravity이고 검토 실행기는 Claude Code다. 둘은 다른 실행기다.
  - 세션 번호가 모두 다르다. 작성 세션, 1차 검토 세션(`a3d91b64-5c2e-4f88-8b17-6e4c92a01d53`), 2차 검토 세션(`c7b2e840-9f1a-4d6e-a512-38f0d1b9c624`), 이 세션이다.
  - 이 세션은 작성 대화도, 1·2차 검토 대화도 이어받지 않았다.
  - 받은 입력은 다음뿐이다.
    - 작업 폴더의 원본 파일
    - 추가 입력 폴더의 `git-meta.txt`·`changed-files.txt`·`review-round2.md`·`diff-round3.patch`
    - 지시서
- **검토한 커밋**: `f182a8c14d7a9e6e1f4e2a6bbba0e7e17cb1a472` (`f182a8c`)
  - 2차 검토 커밋은 `1a09701`, 1차 검토 커밋은 `9470db3`이다.
  - 기준 커밋은 `a1bfc1385553927e07bf64b522f3485744530201`(`a1bfc13`, `origin/main`)이다.
  - `git-meta.txt`의 HEAD는 검토한 커밋과 같고, `status`는 비어 있다.
- **판정**: **병합 가능(기술 판정)**
  - 2차에서 병합을 막은 지적은 1번 하나였다. 이번에 해소되었다.
    - Docker Compose 새 설치 안내(`sessions.md`)에 KEK 설정을 넣었다.
    - 기존 설치 갱신 안내 셋(`documents.md`, `handoff.md`, `work-and-decisions.md`)은 KEK 안내를 넣었고, 명령을 `update.ps1`로 바꿨다.
  - 2차의 병합을 막지 않는 지적 2번과 4번도 해소되었다.
  - `1a09701..f182a8c` 변경은 문서 다섯 개와 업데이트 스크립트 두 개의 머리 주석뿐이다. 실행 코드는 바뀌지 않았다.
  - 이번에 새로 적은 지적(아래 7·8번)은 모두 병합을 막지 않는다.
- **소유자 호출 조건**: 해당한다.
  - 조건 1(권한·보안 경로)과 조건 2(DB 마이그레이션, 배포 설정)에 걸린다. 2차와 같다.
  - 이번 판정은 기술 판정이다. 병합하려면 소유자 확인이 따로 필요하다.
  - 파일 목록은 아래 「소유자 호출 조건」 절에 있다.
- **소유자 호출 근거**: 확인하지 못했다. PR 본문과 댓글을 읽을 수 없었다.

## 이전 지적 대조 결과

| 회차·번호 | 항목 | 결과 | 근거 | 확신 |
|---|---|---|---|---|
| 2차-1 (막음) | `sessions.md` 새 설치 안내에 KEK 설정이 없다 | **해소** | • `docs/stage1/sessions.md:27`: 제목을 「데이터베이스 비밀번호와 금고 KEK를 정한다」로 바꿨다.<br>• `:32`: 명령 주석이 `ZM_BATON_VAULT_KEK`도 바꾸라고 한다.<br>• `:35`: 형식(32바이트 Base64 또는 64자리 16진수), 기동 거부(Fail-Closed), 런북 링크를 넣었다.<br>• `:118`: 「실패하면」 2번에 `vault key encryption key (KEK) is invalid` 증상을 넣었다. 이 문구는 `VaultCrypto.kt:29`의 출력 문구와 같다.<br>남은 표현 문제는 지적 7번에 적었다. | 높음 |
| 2차-1 (막음) | `documents.md`·`handoff.md`·`work-and-decisions.md`가 `git pull` 뒤 `--profile app up -d --build`로 갱신하라고 한다(KEK 사전 점검과 `before-update` 백업을 거치지 않음) | **해소** | • `documents.md:39`·`:44`, `handoff.md:36`·`:41`, `work-and-decisions.md:66`·`:71`의 세 곳 모두에 V17 첫 갱신 전 KEK 설정과 분리 보관 안내를 넣었다.<br>• 세 곳 모두 명령을 `pwsh deploy/compose/update.ps1`로 바꿨다.<br>• 그래서 이 경로도 `update.ps1:59-69`의 KEK 사전 점검, `:95-97`의 `before-update` 백업, `:99-107`의 되돌림용 이미지 태그를 거친다.<br>• `cd $repo` 뒤 상대 경로로 부르는데, 스크립트는 `$PSScriptRoot`를 기준으로 동작하므로 경로가 맞다.<br>새로 생긴 사소한 어긋남은 지적 8번에 적었다. | 높음 |
| 2차-1 (교차 확인) | 같은 종류의 결함이 `docs/stage1`의 다른 문서에 남았는지 | **남은 것 없음** | `--profile app up`, `.env.example`, `update.ps1`/`update.sh`로 다시 찾았다(「확인한 것」 참조).<br>• `--build`로 새 코드를 빌드하는 안내는 `sessions.md:41`과 `backup-restore-update.md:42` 두 곳만 남았다. 앞의 것은 같은 문서 1단계, 뒤의 것은 그 문서의 전제조건(`:31`)이 KEK를 요구한다.<br>• `run-locally.md:49`의 `.env.example` 복사는 2차에서 해소를 확인했다.<br>• 나머지 `up -d`(`--build` 없음) 안내는 설정을 바꾼 뒤 이미 있는 이미지로 컨테이너를 다시 만드는 것이다. 새 코드로 바꾸는 경로가 아니다. 대상은 `auth.md:55`, `audit-retention-export.md:107`, `backup-restore-update.md:66`·`:111`, `contradictions.md:96`, `sessions.md:138`이다. | 높음 |
| 2차-2 | 사전 점검은 빈 값과 자리 표시 값만 거르는데, 문서는 "32바이트"·"유효한 값" 확인이라고 쓴다 | **해소** | • `backup-restore-update.md:143`·`:153`을 "비어 있거나 자리 표시 값인지 확인한다. 형식과 길이는 서버가 기동할 때 검증한다"로 고쳤다.<br>• `update.ps1:7-8`, `update.sh:4` 머리 주석도 같은 범위로 적었다.<br>• 이제 스크립트 동작(`update.ps1:67`, `update.sh:57-61`)과 문서 표현이 맞는다.<br>• 형식 검증 자체는 고도화 후보로 남는다. | 높음 |
| 2차-3 | 스크립트의 `.env` 직접 읽기와 Compose dotenv 해석이 어긋나는 경우 | 미변경 | `diff-round3.patch`는 스크립트의 실행 줄을 바꾸지 않았다. 2차와 같이 병합을 막지 않는 고도화 후보로 둔다. | 높음 |
| 2차-4 | 스크립트 머리 주석, 전제조건, 복원 주의 문장이 바뀐 동작과 맞지 않는다 | **해소** | • `update.ps1:7-8`·`:21`, `update.sh:4`·`:11`: 단계 목록에 KEK 점검(1단계)을 넣고 번호를 다시 매겼다. 전제조건에 KEK를 넣었다.<br>• `backup-restore-update.md:31`: 전제조건에 32바이트 KEK와 런북 링크를 넣었다.<br>• `backup-restore-update.md:133`: 복원 「주의」에 "백업 시점과 같은 `ZM_BATON_VAULT_KEK`·`ZM_BATON_VAULT_KEK_ID`가 필요하다"를 넣었다. 런북 `vault-kek-runbook.md:39-49`와 같은 내용이다. | 높음 |
| 2차-5 | setup-token 판별에서 `setup[_-]?token` 낱말이 오탐된다 | 미변경 | 관련 diff가 없다. 고도화 후보로 남는다. | 높음 |
| 2차-6 (1차 3·5·6번, 4번 (e)(f)) | 팀 범위, 403과 404, `approved_by_user_id`, 상세 덩어리 테두리, 원문 열람·담당자 지정 화면 | 미변경 | 관련 diff가 없다. 소유자 확인이나 부채 후보로 남는다. | 높음 |

## 지적

| 번호 | 위치 | 검토 항목 | 근거 | 확신 | 병합 막음 |
|---|---|---|---|---|---|
| 7 | `docs/stage1/sessions.md:32`, `:35`, `:118` | 12(문서 절차) | KEK 안내 문장 가운데 실제 동작보다 좁거나 오해를 부를 수 있는 곳이 있다.<br>• `:32` 주석은 KEK를 "임의의 값으로 바꾼다"라고 쓴다. 그러나 서버는 32바이트 Base64(`base64:` 접두) 또는 64자리 16진수만 받는다(`vault-kek-runbook.md:11`). 비밀번호처럼 아무 문자열을 넣으면 기동이 거부된다. 바로 아래 `:35`가 형식과 런북 링크를 알려 주므로 실제 피해는 작다.<br>• `:35`와 `:118`은 기동 거부 원인을 "비어 있거나 자리 표시 값 그대로"로만 적는다. 형식이나 길이가 틀린 경우도 같은 증상을 낸다(`vault-kek-runbook.md:58`).<br>• 이 문서는 새 설치용이고, 서버는 기동을 거부하는 쪽으로 실패하며(Fail-Closed), 지워지는 자료도 없다.<br>고칠 방법: `:32`를 "런북의 명령으로 만든 키를 넣는다"로 바꾼다. `:35`·`:118`의 원인에 "형식·길이 오류"를 더한다. | 높음 | 아니오 |
| 8 | `docs/stage1/handoff.md:41`·`:46`, `documents.md:32`, `handoff.md:25-30`, `work-and-decisions.md:56-60` | 12(문서 절차) | 갱신 명령을 `update.ps1`로 바꾸면서 생긴 사소한 어긋남이다.<br>• `handoff.md:46`은 "실행 중에 서버를 다시 띄워도 그 실행은 끊기지 않는다"라고 쓴다. 그러나 `update.ps1:90-93`은 끝나지 않은 실행이 있으면 `-IgnoreLiveRuns` 없이는 멈춘다. 이 문서에는 그 선택지 안내가 없다.<br>• 세 문서의 전제조건에 PowerShell 7(`pwsh`)이 없다. `backup-restore-update.md:32`에는 있다.<br>• 두 경우 모두 서버를 바꾸기 전에 멈추는 방향이라 안전하다.<br>고칠 방법: `handoff.md` 갱신 명령 아래에 "실행이 남아 있으면 스크립트가 멈춘다. 끝난 뒤 다시 하거나 `-IgnoreLiveRuns`를 붙인다"를 한 줄 넣는다. 세 문서 전제조건에 `pwsh`를 더한다. | 높음 | 아니오 |
| 9 | `deploy/compose/update.ps1:62-67`, `deploy/compose/update.sh:53-61` | 1(경계값) | 2차 지적 3번(dotenv 해석 차이)이 그대로 남아 있다. 이번 diff 범위 밖이다. | 중간(Compose dotenv 동작을 실측하지 않음) | 아니오(고도화 후보) |
| 10 | 2차 지적 5·6번 | 1, 3, 11, DESIGN.md | 이번 diff에서 다루지 않았다. 2차 기록의 판단을 그대로 이어 간다. | 높음 | 아니오 |

## 소유자 호출 조건

`changed-files.txt`(42개, `a1bfc13..f182a8c`)를 검토 기준의 경로 표와 대조했다. 2차의 38개에 `docs/stage1/documents.md`, `handoff.md`, `sessions.md`, `work-and-decisions.md` 네 개가 더해졌다. 이 넷은 호출 조건 경로에 들지 않는다. 이름을 바꾸거나 지운 파일은 없다.

1. **조건 1(정책·권한·보안 경로)**: **해당**
   - `apps/server/src/main/kotlin/io/github/hanumoka/zmbaton/server/permission/PermissionRules.kt` (`**/permission/**`)
   - `apps/server/src/main/kotlin/io/github/hanumoka/zmbaton/server/permission/Permissions.kt` (`**/permission/**`)
   - `apps/server/src/main/kotlin/io/github/hanumoka/zmbaton/server/permission/RecordVisibility.kt` (`**/permission/**`)
   - 경로 표 밖이지만 변경 종류(권한·보안·시크릿: 금고, KEK, 감사·내보내기 가림)로도 걸린다. 대상 파일은 다음과 같다.
     - `vault/VaultCrypto.kt`, `vault/VaultService.kt`, `vault/VaultModels.kt`, `vault/VaultApi.kt`
     - `Export.kt`, `ExportScope.kt`
2. **조건 2(되돌릴 수 없는 변경)**: **해당**
   - `apps/server/src/main/resources/db/migration/V17__vault_builtin_core.sql` (DB 구조)
   - `apps/server/src/main/resources/application.properties` (배포 설정)
   - `deploy/compose/compose.yaml` (배포 설정)
   - `deploy/compose/.env.example` (배포 설정)
   - `deploy/compose/update.ps1` (배포 설정. `f182a8c`에서는 주석만 바뀌었다)
   - `deploy/compose/update.sh` (배포 설정. `f182a8c`에서는 주석만 바뀌었다)
3. **조건 3(판정 불가)**: 해당하지 않는다. 판정은 「병합 가능(기술 판정)」이다.
4. **조건 4(작성 AI의 막음 지적 이견)**: 해당하지 않는다.
   - 이번 회차에는 병합을 막는 지적이 없다.
   - 작성 AI는 2차 막음 지적을 고쳐서 받아들였다.
5. **조건 5(막음 조건 면제 시도)**: 확인할 수 있는 범위에서는 해당하지 않는다.
   - 2차 막음 지적은 면제받지 않고 문서를 고쳐서 해소했다.

**핵심 모듈 5(금고 참조와 실행 주입) 첫 병합 확인**

- 이 변경은 금고 저장·암호화·권한 코드와 내부 복호화 포트(`resolveActiveSecret`)를 처음 들여온다. 그래서 **모듈 5의 첫 병합**에 해당한다.
- `docs/core-modules/README.md:17`은 지금도 모듈 5를 「코드 없음」으로 적고 있다. `changed-files.txt`에도 이 파일이 없다.
- 병합 조건은 아니다. 다만 병합하는 AI는 병합 때 이렇게 해야 한다.
  - 모듈 5를 「기록 미작성」으로 바꾼다.
  - PR 번호를 적는다.
- 실행 주입은 아직 없다.
- `permission/**`이 바뀌었으므로, 소유자는 모듈 1(업무 판정·권한) 기록의 해당 칸도 고쳐야 한다.

## 확인한 것

- 추가 입력 폴더의 파일:
  - `git-meta.txt`: HEAD `f182a8c`, 2차 `1a09701`, 1차 `9470db3`, `origin/main` `a1bfc13`, `status` 비어 있음
  - `changed-files.txt`: 42개
  - `review-round2.md`: 2차 기록 전문
  - `diff-round3.patch`: `1a09701..f182a8c` 전문
- **실행 코드가 바뀌지 않았다는 것**:
  - `diff-round3.patch`가 바꾼 파일은 일곱 개다: `update.ps1`, `update.sh`, `backup-restore-update.md`, `documents.md`, `handoff.md`, `sessions.md`, `work-and-decisions.md`.
  - `update.ps1`은 `<# … #>` 도움말 블록(1-27줄) 안만 바뀌었다. `update.sh`는 `#` 주석 줄(1-12줄)만 바뀌었다. 두 파일 원본을 끝까지 읽어, 실행 줄(`update.ps1:28-140`, `update.sh:13-125`)이 2차 기록이 설명한 동작과 같다는 것을 확인했다.
  - 서버(`apps/server`)·웹(`apps/web`)·`compose.yaml`·`.env.example`은 diff에 없다.
  - 시험 코드가 바뀐 문서의 내용을 읽는지도 찾았다. `RiskPathsTests.kt:68`이 `docs/stage1/handoff.md`를 경로 문자열로만 쓸 뿐, 파일 내용을 읽는 곳은 없다.
  - 따라서 `1a09701`의 시험 결과(서버 48개 스위트 311건, 웹 26개 파일 340건)는 코드 트리 기준으로 `f182a8c`에도 그대로 적용된다고 판단한다. 이 판단은 추론이며, 다시 실행해 확인하지 않았다.
- **고친 문서와 스크립트를 원본에서 읽은 범위**:
  - `sessions.md` 1-60줄, 110-144줄
  - `documents.md` 25-54줄, `handoff.md` 20-49줄, `work-and-decisions.md` 50-79줄
  - `backup-restore-update.md` 1-70줄. 143·153줄은 diff와 Grep 결과로 확인했다.
  - `update.ps1`·`update.sh` 전문, `vault-kek-runbook.md` 전문
- **교차 확인**:
  - `docs` 전체에서 `--profile app up`, `.env.example`, `update.ps1`/`update.sh`를 찾았다. 결과는 위 「이전 지적 대조 결과」의 교차 확인 줄에 있다.
  - `docs` 안 `ZM_BATON_VAULT_KEK` 언급 수: `backup-restore-update.md` 8, `documents.md` 1, `handoff.md` 1, `run-locally.md` 4, `sessions.md` 3, `vault-kek-runbook.md` 11, `work-and-decisions.md` 1.
- **설정과 문구가 맞는지**:
  - `.env.example:10-11`의 자리 표시 값 `replace-with-…`는 두 스크립트의 거절 패턴에 걸린다.
  - `compose.yaml:73-74`는 빈 기본값과 `kek-v1`을 쓴다.
  - `VaultCrypto.kt:29`의 기동 거부 문구는 `sessions.md:118`의 증상 문구와 같다.
- `docs/core-modules/README.md:17`: 모듈 5가 「코드 없음」이다.
- **공개 저장소 보안 규칙**:
  - `diff-round3.patch`에서 사용자 PC 절대 경로, 사용자 홈 경로, 계정 흔적, 키 모양 문자열(`sk-ant-` 등), 비밀번호 대입을 찾았다.
  - 걸린 것은 바뀌지 않은 앞뒤 줄 하나뿐이다. 이전부터 있던 `$repo` 일반 예시 경로다.
  - 새로 들어간 줄에는 비밀값, 실제 키, 사내 정보, 개인 정보가 없다.

## 확인하지 않은 것

- **시험과 빌드를 직접 돌리지 않았다.** 이 세션은 읽기 전용이고 셸을 쓸 수 없다. 아래는 작성자가 `1a09701`에서 돌렸다고 보고한 결과이며, 이 검토자가 재현하지 않았다.
  - `apps/server`의 `.\gradlew.bat test --rerun-tasks`: 48개 스위트, 311건 통과, 실패·오류·건너뜀 0
  - `apps/web`의 `npm test`: 26개 파일, 340건 통과
  - `apps/web`의 `npm run build`: 통과
- `f182a8c`에서 시험을 다시 돌렸는지는 확인하지 못했다. 실행 코드가 바뀌지 않았다는 점에 기대어 결과가 유지된다고 판단했다.
- `update.ps1`·`update.sh`를 실제로 돌리지 않았다. `docker compose` 기동, `pg_dump`/`pg_restore`, KEK 복구 왕복도 실측하지 않았다.
- Compose dotenv 해석의 세부 동작은 실측하지 않았다(지적 9번).
- PR 본문, 댓글, 소유자 결정 댓글을 읽지 못했다. 그래서 다음을 확인하지 못했다.
  - 변경 종류 표시
  - 소유자 호출 칸
  - 시험 환경과 버전 기재
  - 400줄이 넘는 변경을 나눌지 검토했는지
- 바뀌지 않은 서버·웹 파일은 다시 정독하지 않았다. 대상은 `Vault*.kt`, `Export*.kt`, 권한 파일, `V17`, 시험 파일, 웹 금고 화면이다. 1·2차 기록의 결과를 그대로 받아들였다.
- `docs/review-standard.md` 원문은 이번에 다시 열지 않았다. 절 구성과 조건 번호는 2차 기록과 지시서를 따랐다.
- 1440px·390px 화면과 브라우저 키보드 조작을 확인하지 않았다.
- 결정 기록 DEC-0247 등의 원문은 저장소 밖에 있어 읽지 못했다.

## 고도화 후보

1. **업데이트 사전 점검을 Compose 해석 결과로 하기** (2차 고도화 1번을 이어 감)
   - 스크립트가 `.env`를 직접 읽지 않게 한다. 대신 `docker compose --profile app config`에서 `services.server.environment.ZM_BATON_VAULT_KEK`를 읽는다.
   - 같은 자리에서 다음 형식도 확인한다.
     - KEK: Base64/16진수 32바이트
     - `ZM_BATON_VAULT_KEK_ID`: `^[a-zA-Z0-9._-]{1,64}$`
   - 이렇게 하면 지적 9번이 없어지고, 형식이 틀린 키로 서버를 바꾸는 일도 막는다. 값은 화면에 찍지 않는다.
2. **이미 적용한 DB와 KEK ID 대조**
   - `vault_item_versions.kek_key_id`에 지금 설정과 다른 ID가 있으면, 업데이트 전에 경고하거나 멈춘다.
3. **setup-token 판별의 오탐 줄이기** (`VaultService.kt:41`)
   - `setup[_-]?token` 낱말 일치는 참조 키에만 적용한다. 또는 토큰 모양(`sk-ant-oat\d{2}-`)만 보도록 좁힌다.
4. **KEK 안내 문장을 한곳에 모으기** (지적 7·8번)
   - 「형식, 생성 명령, 실패 증상」을 `vault-kek-runbook.md` 한곳에만 두고, 다른 문서는 링크와 한 줄 요약만 둔다.
   - 그러면 "임의의 값", "비어 있거나 자리 표시 값" 같은 좁은 표현이 문서마다 따로 생기지 않는다.
   - 갱신 안내 문서들의 전제조건에 `pwsh`와 `-IgnoreLiveRuns` 안내를 함께 넣는다.
5. **이전 회차 고도화 후보 가운데 아직 다루지 않은 것**
   - `resolveActiveSecret`의 잠금과 호출 주체 감사
   - `noRollbackFor = [ForbiddenException]`의 부분 커밋 위험
   - 잠금이 권한 판정보다 먼저인 순서
   - `vault_security_staff_scopes.org_id` DB 제약
   - 사유 칸에 비밀값 모양 거르기
   - `retired` 항목 원문 열람 허용 여부
   - 폐기·철회 한 번 더 확인
   - IDE 시험용 KEK를 `src/test/resources`로 옮기기
   - 작성 AI는 병합 전에 이 항목들을 `docs/hardening-backlog.md`로 옮긴다.
