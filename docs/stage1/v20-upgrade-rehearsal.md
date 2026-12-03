# V20 업그레이드·금고 키 복구 리허설 기록 (Slice 6)

**목적**: V1.0 Slice 6 검증 네 단계 중 앞의 세 단계를 실제로 돌린 결과와, 같은 확인을 다시 할 때의 순서를 남긴다. 네 번째 단계(소유자 개인 프로젝트로 처음부터 끝까지 한 번 쓰기)는 소유자가 직접 한다.
**대상**: 소유자, 다음에 업그레이드·복구를 확인할 AI 세션.
**마지막 검토**: 2026-12-03. 확인한 코드는 `main@fce9cc9`이고, V16 기준은 `522f5f9`다.

## 결과 요약

| 단계 | 무엇을 확인했나 | 결과 |
|---|---|---|
| 1 | 빈 PostgreSQL 17에서 V1~V20을 적용하고 서버·웹·데스크톱·로컬 ADE·연결 프로그램을 띄운다 | 통과. 데스크톱은 Electron 프로세스와 서버 연결까지만 확인했고 창 화면은 소유자가 본다 |
| 2 | V16 DB를 V20으로 올려도 기존 자료의 건수와 내용이 같다 | 통과 |
| 3 | `pg_dump`와 따로 둔 금고 키로 새 컨테이너에 복원하면 금고 값이 풀린다 | 통과 |
| 4 | 소유자 개인 프로젝트 1곳으로 금고 키 등록 → LLM 호출 → 봇 대화 → `#ade` → `#inbox` → 첫 화면 전환 | 남음. 소유자가 Windows 노트북에서 한다 |

## 시험한 환경

- macOS(Apple Silicon), Docker(colima) `postgres:17`
- JDK `25.0.5`(Homebrew `openjdk@25`), Gradle `9.7.1`, Go `1.27`, Node.js `24.23.0`
- 서버는 `ZM_BATON_AUTH=local`, `ZM_BATON_RELAY=off`로 띄웠다

## 1단계: 빈 DB에서 전부 띄운다

1. 빈 `zm_baton` DB에 서버(`main@fce9cc9`)를 띄우니 Flyway가 V1~V20을 적용했고 `/actuator/health`가 `UP`이었다. 웹 화면 `/`는 200이었다.
2. `zm-baton login --server http://127.0.0.1:18081`로 기기를 등록했다. `zm-baton status`가 「서버 응답: 정상」을 보였다.
3. `zm-baton ade serve --allowed-origins http://127.0.0.1:18081`이 `127.0.0.1:18082`에서만 받았다. 토큰 없는 요청과 허용하지 않은 `Origin` 요청은 둘 다 403이었다.
4. `zm-baton agent`가 「agent started」를 남기고 기다렸다. 등록한 저장소가 없다는 경고만 나왔다. Ctrl+C(SIGINT)로 「agent stopped」를 남기고 끝났다.
5. `apps/desktop`에서 `npm start`로 Electron이 떴다. 이 세션에는 화면을 찍을 권한이 없어 창 내용은 보지 못했다.

## 2단계: V16 DB를 V20으로 올린다

이전 PC의 V16 사본을 쓰지 않고 이 PC에서 새로 만들었다(소유자 결정).

1. `522f5f9`(V16까지 있는 커밋)로 서버를 별도 DB `zm_baton_v16`, 포트 18091에 띄웠다. V1~V16이 적용됐다.
2. 같은 커밋의 `zm-baton import zm-docs --apply`로 소유자 허브의 커밋된 기록을 넣었다. 프로젝트 10건, 작업 34건, 결정 267건이다.
3. 웹 API로 작업 3건, `DCS-` 결정 2건, 제품 문서 2건을 더 만들었다.
4. 서버를 끄고 모든 표의 건수와 핵심 표의 내용 요약값을 남긴 뒤 `pg_dump -Fc`로 떴다.
5. 새 DB `zm_baton_upg`에 `pg_restore`하고 `main@fce9cc9` 서버를 포트 18092에 띄웠다. Flyway가 V17~V20 네 개만 적용했다.
6. 다시 셌다.

| 확인 | 결과 |
|---|---|
| V16에 있던 표 건수 | 전부 같다. 다른 것은 `flyway_schema_history` 16 → 20뿐이다 |
| 내용 요약값(md5) — `work_items`(id·제목·단계), `decisions`(id·질문·상태·절), `documents`(id·제목), `document_versions`(문서·판·본문), `projects`(id·이름), `audit_log`(id) | 여섯 개 모두 같다 |
| V20 서버 API | `GET /api/work-items?limit=500` 37건, `GET /api/decisions?limit=500` 269건 |
| V17~V20이 새로 만든 표 16개 | 모두 0건 |

내용 요약값은 다음 질의로 낸다. 업그레이드 전후 DB에서 같은 질의를 돌려 비교한다.

```sql
SELECT 'work_items', md5(string_agg(id||'|'||title||'|'||stage, ',' ORDER BY id)) FROM work_items
UNION ALL SELECT 'decisions', md5(string_agg(id||'|'||coalesce(question,'')||'|'||status||'|'||coalesce(sections::text,''), ',' ORDER BY id)) FROM decisions
UNION ALL SELECT 'documents', md5(string_agg(id||'|'||title, ',' ORDER BY id)) FROM documents
UNION ALL SELECT 'document_versions', md5(string_agg(doc_id||'|'||number||'|'||body_markdown, ',' ORDER BY doc_id, number)) FROM document_versions
UNION ALL SELECT 'projects', md5(string_agg(id||'|'||name, ',' ORDER BY id)) FROM projects
UNION ALL SELECT 'audit_log', md5(string_agg(id::text, ',' ORDER BY id)) FROM audit_log;
```

## 3단계: 백업과 따로 둔 금고 키로 복원한다

1. 업그레이드한 서버에서 `POST /api/vault/items`로 시험용 임의 값을 개인 범위에 등록했다(`kek_key_id` `kek-v1`). 곧바로 `reveal`하니 같은 값이었다.
2. `pg_dump`로 떴다. 평문 덤프에 그 값의 원문과 금고 키 문자열은 없었다.
3. 새 `postgres:17` 컨테이너(포트 15433, 다른 DB 비밀번호)에 `pg_restore`했다.
4. 무작위로 만든 **다른 키**로 서버를 띄워 `reveal`하니 거절됐다. 서버 로그에는 `failed to unwrap vault DEK`가 남았고 응답은 500이었다(아래 「남은 것」).
5. 백업 시점과 **같은 키**로 다시 띄워 `reveal`하니 원래 값과 같았다.
6. 복원한 DB의 `vault_access_requests`에 열람 2건, `audit_log`에 `vault.created` 1건·`vault.revealed` 2건이 있었다. 서버 로그 네 개 어디에도 원문은 없었다.

## 남은 것

- 4단계는 소유자가 한다. 연결할 개인 프로젝트와 LLM(상용 API 키 또는 로컬 LLM)을 소유자가 정한다. Windows에서 띄우는 순서는 [run-locally.md](run-locally.md)를 따르고, 금고 키는 [vault-kek-runbook.md](vault-kek-runbook.md)대로 만든다.
- 키가 틀릴 때 복호화 실패가 화면에 이유 없는 500으로 간다. [고도화 후보](../hardening-backlog.md) `H-114`로 올렸다.
- 데스크톱 창 화면은 소유자가 4단계에서 함께 본다.

## 실패하면

| 증상 | 대응 |
|---|---|
| 업그레이드 뒤 건수나 요약값이 다르다 | V16 덤프로 되돌리고, 다른 표를 가진 마이그레이션을 찾아 고친 뒤 빈 DB와 업그레이드 DB 양쪽에서 다시 확인한다 |
| 같은 키인데 `reveal`이 거절된다 | `ZM_BATON_VAULT_KEK_ID`가 백업 시점과 같은지 본다. 키 ID는 암호화에 묶여 있다([vault-kek-runbook.md](vault-kek-runbook.md) 4절) |
