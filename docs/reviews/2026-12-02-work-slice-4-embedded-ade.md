# zm-baton 독립 검토 기록 — `work/slice-4-embedded-ade` (V1.0 Slice 4 내장 ADE)

- **적용 기준**: zm-baton 검토 기준 v0.5
- **대상 브랜치**: `work/slice-4-embedded-ade` (기준 `main@105ca46`)
- **검토 실행기·모델**: Claude Code CLI 2.1.334 / `claude-opus-5-5` (읽기 전용 `--tools "Read,Grep,Glob" --restricted`)
- **최종 판정**: **병합 가능(기술 판정)** (잔여 병합 막음 0건, 소유자 호출 조건 1 해당으로 병합 전 소유자 결정 댓글 필수)

---

## 라운드 요약

| 차수 | 검토 커밋 | 세션 번호 | 영수증(`is_error` / `models` / `permission_denials` / `git status`) | 판정 |
|---|---|---|---|---|
| 1차 | `9332084` | `6d69ddda-6936-4194-b792-1a9b33375378` | `false` / `['claude-opus-5-5']` / `0` / clean | 수정 후 재검토 (막음 3건: B-1 `gofmt`/`go vet`, B-2 WS UTF-8 Text 프레임, B-3 Vite Origin `15173`) |
| 2차 | `c2a1ca8` | `3c661084-04bd-4bc6-8ab7-f1f0ad5775f5` | `false` / `['claude-opus-5-5']` / `0` / clean | **병합 가능(기술 판정)** (잔여 막음 0건) |
| 3차(최종) | `05783e3` | `8bb6e21c-e01a-4952-8b8a-475e99c958cb` | `false` / `['claude-opus-5-5']` / `0` / clean | **병합 가능(기술 판정)** (`pty_windows.go` `STARTF_USESTDHANDLES` 실 Windows CI 수정 + `hardening-backlog.md` 검증, 잔여 막음 0건) |

---

## 소유자 호출 조건 판정

| 조건 | 판정 | 근거 |
|---|---|---|
| 조건 1 (정책·권한·보안 경로) | **해당** | 변경 종류가 보안(세션 토큰 인증, Origin 검증, NTFS ACL, 셸·`claude`·`codex` 실행 격리, 경로 탈출 차단)과 권한(역할 게이트)이므로 `docs/review-standard.md` v0.5 「결정보다 넓힌 곳」 1에 따라 소유자 승인 결정 댓글이 필요하다. |
| 조건 2 (DB 구조·배포 설정) | 해당 없음 | `apps/server/**`, `db/migration/**`, `deploy/**` 변경 0건. |
| 조건 3·4·5 | 해당 없음 | 1차 막음 지적 3건을 모두 수정·재검토 완료. 면제 시도 없음. |

- **걸린 파일**:
  - `apps/agent/internal/ade/{local_server,token,token_unix,token_windows,ws,worktree,diff,pty,pty_unix,pty_windows,terminal_manager}.go`
  - `apps/agent/cmd/zm-baton/ade.go`
  - `apps/agent/internal/session/{hook,ade_sync}.go`
  - `apps/web/src/ade/access.ts`, `apps/web/src/Shell.tsx`, `apps/web/src/shell/{Sidebar,TabBar,CommandBar,screens}`

---

## 1차 지적 해소 및 우선 고도화 확인 (`9332084` → `c2a1ca8`)

| 항목 | 결과 | 확인 근거 |
|---|---|---|
| **B-1** `gofmt`·`go vet` | 해소 | `gofmt -w .` 적용, `ws.go`·`pty_windows.go`·`worktree.go` 정렬 수정. `gofmt -l .` 출력 0줄, `go vet ./...` 경고 0건(작성 세션 실측). |
| **B-2** UTF-8 WebSocket 프레임 | 해소 | `local_server.go` 스냅샷·스트림을 `wsOpcodeBinary`로 전환, `TerminalPane.tsx` `binaryType = 'arraybuffer'` + `TextDecoder('utf-8', { stream: true })` 적용, `ade_multibyte_test.go` 분할 한글 Binary 재조립 시험 추가. |
| **B-3** Origin 기본 포트 | 해소 | `DefaultAllowedOrigins`를 Vite 개발 서버 주소(`127.0.0.1:15173`, `localhost:15173`)로 일치시키고 `15173` 허용(200)·`5173` 거부(403) 시험 추가. |
| **H-a** ConPTY 종료 감지 | 반영 | `pty_windows.go`에서 `WaitForSingleObject` 감시 goroutine이 `ClosePseudoConsole`을 호출해 출력 파이프 EOF 전달, `Close()`와 잠금 공유로 이중 닫기 방지. |
| **H-b** Windows 토큰 ACL 틈 | 반영 | `token_windows.go`에서 0바이트 임시 파일 생성 → `%SystemRoot%\System32\icacls.exe` SID 전용 ACL 먼저 적용 → 토큰 쓰기 순서로 개선. |
| **H-c** `.git` 대소문자 차단 | 반영 | `diff.go`에서 모든 경로 마디를 `strings.EqualFold(seg, ".git")`로 차단하고 `.GIT/config` 거부 시험 추가. |
| **H-g** 스트림 종료 시 WS 닫기 | 반영 | `local_server.go`에서 스트림 종료 시 Close(1000) 전송 및 연결 종료. |
| **H-j** Worktree 삭제 2단계 확인 | 반영(화면) | `WorktreeList.tsx`에 2단계 인라인 확인 및 ignore 파일(`.env` 등) 삭제 경고 추가. |
| **메모 4·5·6** | 반영 | 토큰 파일명 `ade-token` 안내 일치, 잠금 안내 `master_admin` 포함, 5초 백그라운드 폴링 `silent=true`로 단추 잠김 제거, 미연결·Diff 잘림 배지 중립색 적용. |

---

## 잔여 고도화 후보 (이관 완료)

`docs/hardening-backlog.md`에 `H-96`~`H-107`로 이관했다.

- `H-96`: RFC 6455 마스크/조각/RSV/중복 Close 프레임 정리
- `H-97`: 구독 채널(64) 가득 참 시 드롭 표시·백프레셔
- `H-98`: Unix 탭 종료 시 `Setsid` 프로세스 그룹 전체 정리
- `H-99`: 터미널 탭 수 상한 및 종료 탭 링 버퍼 정리
- `H-100`: A/B 규칙 3 `NotifyTerminalAnswered` 비동기화 및 실행기별 일반화
- `H-101`: A/B 규칙 1 동일 탭 내 중첩 `claude -p` 프로세스 세션 충돌 방지
- `H-102`: `sessionStorage` 토큰 보호를 위한 CSP 도입 검토
- `H-103`: 데몬 측 실행 중 탭 있는 Worktree·외부 실행 Worktree 삭제 보호
- `H-104`: `pty_windows.go` `Close()` 종료 대기 상한 및 Windows `cmd /c exit` 실런타임 시험
- `H-105`: `token_windows.go` `os.Remove` 제거 및 `SystemRoot` 부재 방어
- `H-106`: `diff.go` Windows NTFS 별칭(`.git.`, 8.3 이름, ADS) 차단
- `H-107`: 클라이언트 `TextDecoder` 스트리밍·2단계 삭제 화면 시험 및 `.GIT/config` 오류 문구 검증

## 확인하지 못한 것

- 독립 검토 세션은 읽기 전용 도구(`Read`·`Grep`·`Glob`)만 사용했으며 빌드·시험·`gofmt`·`go vet`은 작성 세션 실측과 GitHub Actions CI 결과를 인용했다.
- 실 Windows 런타임 ConPTY·`icacls` 동작은 커밋 `05783e3`의 GitHub Actions `agent (Go, windows-latest)` CI(3m14s, job `143254791024`)에서 `TestPTYWebSocketStreamingAndRelaySync`·`TestEnsureSessionTokenPermissions` 포함 전 시험 통과를 확인했다.
- macOS PTY는 현재 파이프 대체 경로로 동작하며 대화형 TUI는 미지원이다.
