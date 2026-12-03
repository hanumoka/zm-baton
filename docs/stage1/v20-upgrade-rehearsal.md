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
3. `zm-baton ade serve --allowed-origins http://127.0.0.1:18081`이 `127.0.0.1:18082`에서만 받았다. `GET /api/ade/repos`로 출처 검사와 토큰 검사를 나눠 확인했다. 데몬은 `Origin`을 먼저 보고(없거나 허용 밖이면 403) 그다음 토큰을 본다(없거나 틀리면 401).

   | `Origin` | 토큰(`Authorization: Bearer`) | 응답 |
   |---|---|---|
   | 없음 | 없음 | 403 |
   | `http://evil.example` | 맞는 토큰 | 403 |
   | `http://127.0.0.1:18081` | 없음 | 401 |
   | `http://127.0.0.1:18081` | 틀린 토큰 | 401 |
   | `http://127.0.0.1:18081` | 맞는 토큰 | 200 |
4. `zm-baton agent`가 「agent started」를 남기고 기다렸다. 등록한 저장소가 없다는 경고만 나왔다. Ctrl+C(SIGINT)로 「agent stopped」를 남기고 끝났다.
5. `apps/desktop`에서 `npm start`로 Electron이 떴다. 이 세션에는 화면을 찍을 권한이 없어 창 내용은 보지 못했다.

## 2단계: V16 DB를 V20으로 올린다

이전 PC의 V16 사본을 쓰지 않고 이 PC에서 새로 만들었다(소유자 결정).

1. `522f5f9`(V16까지 있는 커밋)로 서버를 별도 DB `zm_baton_v16`, 포트 18091에 띄웠다. V1~V16이 적용됐다.
2. 같은 커밋의 `zm-baton import zm-docs --apply`로 소유자 허브의 커밋된 기록을 넣었다. 프로젝트 10건, 작업 34건, 결정 267건이다.
3. 웹 API로 작업 3건, `DCS-` 결정 2건, 제품 문서 2건을 더 만들었다.
4. 서버를 끄고 `pg_dump -Fc`(사용자 지정 형식 아카이브)로 떴다.
5. 새 DB에 그 아카이브를 `pg_restore`하고 `main@fce9cc9` 서버를 포트 18092에 띄웠다. Flyway가 V17~V20 네 개만 적용했다. 서버를 끈 뒤 비교했다.

| 확인 | 결과 |
|---|---|
| V16에 있던 표 44개(`flyway_schema_history` 제외) 전체 행 — 표마다 V16 시점의 **모든 열**로 행 하나씩 md5를 내고, 정렬해 다시 md5를 낸다 | 44개 표, 966행 모두 건수와 요약값이 같다 |
| 비교가 변화를 잡는가 — 업그레이드한 DB의 `audit_log` 한 행의 `details`에 값 하나를 더했다가 되돌림 | 더한 동안 `audit_log`만 달라졌고, 되돌리니 다시 같았다 |
| `flyway_schema_history` | 16행 → 20행 |
| V20 서버 API | `GET /api/work-items?limit=500` 37건, `GET /api/decisions?limit=500` 269건 |
| V17~V20이 새로 만든 표 16개 | 모두 0건 |

행을 문자열로 바꿀 때 `ROW(...)::text`를 쓰므로 `NULL`인 칸은 빈 칸으로 남고 그 행이 빠지지 않는다. 비교 순서는 다음과 같다.

1. V16 DB에서 아래 질의를 돌려, 표마다 비교 질의 한 줄씩을 만든다. 열 목록이 V16 시점으로 고정된다.
2. 만든 질의를 업그레이드 전 DB와 업그레이드 뒤 DB에서 각각 돌린다.
3. 두 결과를 `diff`한다.

```sql
SELECT format(
  'SELECT %L AS t, count(*) AS n, coalesce(md5(string_agg(h, %L ORDER BY h)), %L) AS digest FROM (SELECT md5(ROW(%s)::text) AS h FROM %I) r;',
  c.table_name, ',', 'empty', string_agg(quote_ident(c.column_name), ', ' ORDER BY c.ordinal_position), c.table_name)
FROM information_schema.columns c
WHERE c.table_schema = 'public'
  AND c.table_name IN (SELECT tablename FROM pg_tables WHERE schemaname = 'public' AND tablename <> 'flyway_schema_history')
GROUP BY c.table_name ORDER BY c.table_name;
```

처음 돌렸을 때는 표 건수와 여섯 표의 일부 열만 비교했다. 독립 검토가 그것만으로는 전체 보존을 말할 수 없다고 지적해, 같은 V16 아카이브를 새 DB에 다시 복원해 위 방법으로 다시 쟀다.

## 3단계: 백업과 따로 둔 금고 키로 복원한다

1. 2단계의 첫 업그레이드 DB에서 서버를 띄우고 `POST /api/vault/items`(`scope` `personal`, `secret_ref`, `secret_value`)로 시험용 임의 값을 등록했다. 생성 응답의 `kek_key_id`는 `kek-v1`이었다. 곧바로 `POST /api/vault/items/{id}/reveal`(`reason` 필수)을 부르니 응답의 `plaintext`가 같은 값이었다.
2. 백업을 두 가지로 떴다.
   - 복원용: `pg_dump -Fc`(사용자 지정 형식 아카이브). 3번에서 `pg_restore`에 넣었다.
   - 검사용: `pg_dump`(평문 SQL)를 파일로 남기지 않고 바로 `grep`했다. 그 값의 원문과 금고 키 문자열이 둘 다 없었다.
3. 새 `postgres:17` 컨테이너(포트 15433, 다른 DB 비밀번호)에 복원용 아카이브를 `pg_restore`했다.
4. 무작위로 만든 **다른 키**로 서버를 띄워 `reveal`하니 거절됐다. 서버 로그에는 `failed to unwrap vault DEK`가 남았고 응답은 500이었다(아래 「남은 것」).
5. 백업 시점과 **같은 키**(같은 `ZM_BATON_VAULT_KEK_ID`)로 다시 띄워 `reveal`하니 원래 값과 같았다.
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
