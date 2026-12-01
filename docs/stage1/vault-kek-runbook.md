# 내장 금고 KEK 분리 백업·복구 런북 (`ZM_BATON_VAULT_KEK`)

목적은 `zm-baton` 내장 AES-256-GCM 금고(`V17`, `DEC-0247`)의 마스터 키 암호화 키(KEK)를 안전하게 생성·보관하고, PostgreSQL 백업(`pg_dump`)과 분리해 복구하는 절차를 정리하는 것이다.

## 1. 원칙과 Fail-Closed 동작

- `zm-baton` 금고는 **봉투 암호화(AES-256-GCM)**를 사용한다.
  - 항목 판본(`vault_item_versions`)마다 새 32바이트 DEK와 새 12바이트 IV를 생성해 평문 비밀값을 암호화한다.
  - DEK는 환경변수 `ZM_BATON_VAULT_KEK`로 감싸(`encrypted_dek`) DB에 저장한다.
  - 모든 암호화에는 항목 ID·판본 번호·KEK ID를 AAD(Associated Authenticated Data)로 묶는다.
- **Fail-Closed 기동**: `ZM_BATON_VAULT_KEK`가 비어 있거나, Base64/16진수 디코딩 결과가 정확히 32바이트(256비트)가 아니면 서버는 포트를 열기 전에 즉시 기동을 중단한다(`VaultConfigurationFailureAnalyzer`가 원인과 조치만 출력하며 키 원문은 출력하지 않는다).
- **분리 백업 원칙**: `pg_dump` 백업 파일에는 암호화된 `vault_item_versions`가 포함되지만 `ZM_BATON_VAULT_KEK`는 절대 DB나 Git 저장소, 백업 디렉터리에 함께 두지 않는다.
- **내보내기(`GET /api/export`) 제외**: `vault_item_versions`와 `vault_security_staff_scopes`는 조직 내보내기 번들에 포함되지 않는다.

## 2. KEK 생성 절차

전제조건: 서버 실행 호스트 또는 소유자 PC에서 안전한 난수 생성기(`openssl` 또는 PowerShell `RandomNumberGenerator`)를 실행할 수 있어야 한다.

### Linux / macOS
```sh
printf 'base64:%s\n' "$(openssl rand -base64 32)"
```

### Windows (PowerShell)
```powershell
$bytes = New-Object byte[] 32
[System.Security.Cryptography.RandomNumberGenerator]::Fill($bytes)
"base64:" + [Convert]::ToBase64String($bytes)
```

### 설정 적용
1. 생성한 문자열을 `deploy/compose/.env`(Git 제외 대상) 또는 운영 환경변수 `ZM_BATON_VAULT_KEK`에 넣는다.
2. 필요하면 `ZM_BATON_VAULT_KEK_ID`(기본값 `kek-v1`, 영숫자·`._-` 1~64자)로 키 식별자를 지정한다. **주의**: `ZM_BATON_VAULT_KEK_ID`는 암호화 AAD에 묶이므로 이미 항목이 저장된 뒤 ID만 임의로 바꾸면 기존 판본 복호화가 거절된다.
3. 같은 문자열과 `ZM_BATON_VAULT_KEK_ID`를 **DB 백업과 물리적으로 분리된 개인 비밀번호 관리자 또는 오프라인 금고**에 즉시 기록한다.

완료 확인:
- 서버를 시작했을 때 `VaultConfigurationException` 없이 정상 기동하고, `/actuator/health`가 `UP`을 반환한다.

## 3. DB + KEK 복구 절차

전제조건:
- 정상 `pg_dump` 백업 파일(`deploy/compose/backup.ps1` 또는 `backup.sh` 산출물)
- 해당 백업 시점의 `ZM_BATON_VAULT_KEK` 및 `ZM_BATON_VAULT_KEK_ID`

단계:
1. 새 PostgreSQL 17 인스턴스를 준비하고 `pg_restore`로 DB를 복원한다.
2. 새 서버 환경에 백업 시점과 동일한 `ZM_BATON_VAULT_KEK`와 `ZM_BATON_VAULT_KEK_ID`를 설정한다.
3. `zm-baton` 서버를 기동한다.
4. 조직 소유자 계정으로 로그인해 금고 항목 목록 조회(`GET /api/vault/items`)와 1건 감사 원문 열람(`POST /api/vault/items/{id}/reveal`, 사유 필수)으로 복호화 왕복을 확인한다.

완료 확인:
- 기존에 등록한 `active` 금고 항목이 오류 없이 복호화되고, `vault_access_requests`와 `audit_log`에 열람 기록이 남으며 평문 비밀값은 기록되지 않는다.

## 4. 실패 시 대응

| 증상 | 원인 | 대응 |
|---|---|---|
| 서버 기동 시 `zm-baton server refused to start` | `ZM_BATON_VAULT_KEK` 누락·길이 불일치·형식 오류 | 위 2절 명령으로 32바이트 키를 확인·설정하고 재기동한다. |
| 복호화 시 `vault version was encrypted with KEK '...'` | `ZM_BATON_VAULT_KEK_ID` 불일치 | DB `vault_item_versions.kek_key_id`와 일치하는 키 ID·키 값을 복원한다. |
| 복호화 시 `failed to unwrap vault DEK` | 잘못된 KEK 값 또는 DB 행 변조 | 올바른 백업 시점 KEK를 확인한다. KEK를 영구 분실한 경우 기존 암호문은 복구할 수 없으므로 새 KEK로 서버를 기동한 뒤 각 항목을 `revoked`/`retired` 처리하고 새 비밀값을 재등록한다. |
