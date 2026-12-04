# apps/desktop — 데스크톱 앱

서버가 내주는 Web 화면을 창에 띄우는 Electron 앱이다. 처음 열면 「서버 연결」 창에서 서버 주소를 받고, 사람이 로그인하면 이 PC를 그 사람의 기기로 연결한다(기기 토큰을 `zm-baton` 명령과 같은 `config.json`에 쓴다). 메뉴 「프로젝트 폴더 더하기…」로 폴더를 Git 저장소로 준비해 등록하고, 개발 워크스페이스 화면에 이 PC의 ADE를 켜서 건넨다. 사용 절차는 [docs/stage1/desktop-app.md](../../docs/stage1/desktop-app.md), 근거는 zm-docs DEC-0278·DEC-0281이다. 1단계 설치·호환 시험([docs/stage1/compat-test-ui.md](../../docs/stage1/compat-test-ui.md))에도 쓴다.

- 서버 주소의 순서: `ZM_BATON_SERVER_URL` → 설정 폴더의 `desktop.json` → 「서버 연결」 창. 메뉴 「서버 바꾸기…」로 다시 고른다.
- preload는 둘이다. 「서버 연결」 창(앱 자신의 `static/setup.html`)의 `setup-preload`, 그리고 서버 창의 `server-preload`다. `server-preload`는 `zmBatonDesktop.ade()` 하나만 연다. 앱은 자기 창의 주 프레임이 자기 서버 출처일 때만 답한다.
- 프로젝트 폴더 준비는 `src/project.ts`(Git 명령과 `zm-baton repo add` 실행), ADE를 켜고 끄는 일은 `src/ade.ts`가 한다. 둘 다 Electron 없이 시험한다.
- 앱이 켠 ADE는 `--until-stdin-closes`로 켜고 그 표준 입력을 쥔다. 끌 때는 입력을 닫는다. 앱이 강제로 끝나도 입력이 닫혀 ADE와 그 터미널이 끝난다. 앱은 프로세스를 직접 끝내지 않는다. 끝나지 않는 ADE는 알리기만 한다(저장소 규칙 6절 3항: 끝내기 전에 명령줄 표식을 확인한다).
- 앱은 한 번에 하나만 켜진다(`requestSingleInstanceLock`). 호환 검사(`ZM_BATON_DESKTOP_CHECK`)는 예외다.
- 기기 연결은 주 프로세스가 한다(`src/connect.ts`). 창의 로그인 쿠키와 CSRF 토큰으로 `POST /api/devices`를 부르고 리디렉션을 따르지 않는다. 로그인한 사람이 바뀌면 다시 확인한다. 시험 확인 모드에서는 하지 않는다.
- 서버마다 세션(`persist:server-<출처의 해시>`)을 따로 쓴다. 쿠키는 포트로 나뉘지 않으므로(RFC 6265 §8.5) 같은 호스트의 다른 서버와 로그인이 섞이지 않게 하기 위해서다. 창과 주 프로세스의 요청이 같은 세션의 쿠키를 쓴다.

- 창에는 Node 기능을 주지 않는다(`contextIsolation`, `sandbox`, `nodeIntegration: false`).
- 서버(`ZM_BATON_SERVER_URL`, 기본 `http://127.0.0.1:18081/`) 밖으로의 이동을 막는다. 직접 이동·리디렉션·iframe 이동·새 창이 대상이다.
- 권한 요청·권한 확인·장치 권한을 모두 거부한다. 서버 응답에 콘텐츠 보안 정책을 더한다. 연결은 서버 자신과 ADE 주소(`ZM_BATON_ADE_ADDR`, 기본 `127.0.0.1:18082`)로만 허락한다.

```sh
npm ci
npm start         # 컴파일 뒤 창을 연다
npm test          # 거부 시험: 서버 밖으로 나가지 못하고 권한을 얻지 못하는지(test/probe.mjs)
npm run test:unit # 서버 주소 확인·기기 연결·프로젝트 폴더·ADE(test/*.test.mjs, Electron 없이. 폴더 시험은 실제 Git을 쓴다)
npm run package   # out/zm-baton-desktop-win32-x64/ 에 Windows 실행 파일 폴더를 만든다
```

시험용 확인 모드: `ZM_BATON_DESKTOP_CHECK=<파일>`을 주면 창을 숨긴 채 가장 최근 작업을 열고, 그 실행 시도가 끝날 때까지(최대 `ZM_BATON_DESKTOP_CHECK_SECONDS`초) 화면의 상태를 읽어 파일에 쓴 뒤 끝난다. 끝나는 것을 보면 종료 코드 0, 시간 안에 못 보면 2다. `ZM_BATON_DESKTOP_CHECK_MODE=probe`는 거부 시험용으로, 정한 시간 동안 페이지만 지켜본다. `dist/`·`out/`·`node_modules/`는 Git에 넣지 않는다.
