import { useState, type FormEvent } from 'react';
import { authApi, passwordProblem, type AuthState } from '../authApi';
import { Icon } from '../icons/Icon';

type Props = {
  /** What the server said before anyone signed in: whether an owner still needs a first password. */
  state: AuthState;
  onSignedIn: (state: AuthState) => void;
};

const message = (e: unknown) => (e instanceof Error ? e.message : String(e));

/**
 * The sign-in screen of a server in `required` mode (docs/stage1/auth.md): a login name and a
 * password. Until the first setup is done it says which account the install made (DEC-0276: the
 * install settings, or admin/admin). A person without a password uses a setup token from the
 * organisation owner instead. Nothing else of the screen is drawn until someone signs in.
 */
export function Login({ state, onSignedIn }: Props) {
  const [mode, setMode] = useState<'login' | 'setup'>(state.setup_pending ? 'setup' : 'login');
  return (
    <main className="au-page">
      <div className="au-col">
        <p className="au-brand">
          <Icon name="lock" />
          <span>zm-baton</span>
        </p>
        {mode === 'login' ? <SignIn firstInstall={state.first_install === true} onSignedIn={onSignedIn} /> : <Setup firstOwner={state.setup_pending} onSignedIn={onSignedIn} />}
        <p className="au-switch">
          {mode === 'login' ? (
            <>
              <span>아직 비밀번호가 없거나 잊었다.</span>
              <button type="button" className="btn btn-quiet" onClick={() => setMode('setup')}>
                설정 코드로 비밀번호 정하기
              </button>
            </>
          ) : (
            <>
              <span>이미 비밀번호가 있다.</span>
              <button type="button" className="btn btn-quiet" onClick={() => setMode('login')}>
                로그인으로 돌아가기
              </button>
            </>
          )}
        </p>
      </div>
    </main>
  );
}

function SignIn({ firstInstall, onSignedIn }: { firstInstall: boolean; onSignedIn: (s: AuthState) => void }) {
  const [login, setLogin] = useState('');
  const [password, setPassword] = useState('');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const missing = login.trim() === '' ? '아이디를 넣는다' : password === '' ? '비밀번호를 넣는다' : null;

  async function submit(e: FormEvent) {
    e.preventDefault();
    if (missing !== null || busy) return;
    setBusy(true);
    try {
      onSignedIn(await authApi.login(login.trim(), password));
    } catch (err) {
      setError(message(err));
      setPassword('');
    } finally {
      setBusy(false);
    }
  }

  return (
    <form className="au-form wn" onSubmit={submit} aria-labelledby="au-title">
      <h1 id="au-title" className="dt-title">
        로그인
      </h1>
      {firstInstall && (
        <p className="wn-lead">
          처음 설치한 서버다. 설치 설정(<code>ZM_BATON_ADMIN_USERNAME</code>·<code>ZM_BATON_ADMIN_PASSWORD</code>)에 적은 아이디와
          비밀번호로 로그인한다. 적지 않았다면 아이디 <code>admin</code>, 비밀번호 <code>admin</code>이다. 이미 비밀번호를 정한 계정이면 그
          아이디와 비밀번호를 쓴다. 조직 설정을 마친 뒤 「나」에서 비밀번호를 바꾼다.
        </p>
      )}
      {error && (
        <p role="alert" className="wd-refused">
          <Icon name="alert" />
          <span>{error}</span>
        </p>
      )}
      <label>
        <span>아이디</span>
        <input className="field" value={login} onChange={(e) => setLogin(e.target.value)} autoComplete="username" autoFocus maxLength={50} />
      </label>
      <label>
        <span>비밀번호</span>
        <input
          className="field"
          type="password"
          value={password}
          onChange={(e) => setPassword(e.target.value)}
          autoComplete="current-password"
          aria-invalid={error !== null || undefined}
        />
      </label>
      <div className="wd-acts">
        <button type="submit" className="btn btn-primary" disabled={missing !== null || busy} aria-busy={busy || undefined}>
          로그인
        </button>
        {missing !== null && <span className="ctl-why">{missing}</span>}
      </div>
    </form>
  );
}

function Setup({ firstOwner, onSignedIn }: { firstOwner: boolean; onSignedIn: (s: AuthState) => void }) {
  const [token, setToken] = useState('');
  const [login, setLogin] = useState(firstOwner ? 'owner' : '');
  const [password, setPassword] = useState('');
  const [again, setAgain] = useState('');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const problem = token.trim() === '' ? '설정 코드를 넣는다' : login.trim().length < 2 ? '아이디는 2자 이상이다' : passwordProblem(password, again, login);

  async function submit(e: FormEvent) {
    e.preventDefault();
    if (problem !== null || busy) return;
    setBusy(true);
    try {
      onSignedIn(await authApi.setup(token.trim(), login.trim(), password));
    } catch (err) {
      setError(message(err));
    } finally {
      setBusy(false);
    }
  }

  return (
    <form className="au-form wn" onSubmit={submit} aria-labelledby="au-title">
      <h1 id="au-title" className="dt-title">
        {firstOwner ? '처음 비밀번호 정하기' : '설정 코드로 비밀번호 정하기'}
      </h1>
      <p className="wn-lead">
        조직 소유자에게 받은 설정 코드(<code>zmbt_</code>로 시작)를 넣는다. 최초 소유자는 서버 시작 기록에서 코드를 확인한다.
        코드는 24시간 동안 한 번만 사용할 수 있으며 새 코드가 발급되면 이전 코드는 만료된다.
      </p>
      {error && (
        <p role="alert" className="wd-refused">
          <Icon name="alert" />
          <span>{error}</span>
        </p>
      )}
      <label>
        <span>설정 코드</span>
        <input className="field mono" value={token} onChange={(e) => setToken(e.target.value)} autoComplete="off" spellCheck={false} autoFocus />
      </label>
      <label>
        <span>아이디</span>
        <input className="field" value={login} onChange={(e) => setLogin(e.target.value)} autoComplete="username" maxLength={50} />
      </label>
      <label>
        <span>새 비밀번호(12자 이상)</span>
        <input className="field" type="password" value={password} onChange={(e) => setPassword(e.target.value)} autoComplete="new-password" />
      </label>
      <label>
        <span>새 비밀번호 한 번 더</span>
        <input className="field" type="password" value={again} onChange={(e) => setAgain(e.target.value)} autoComplete="new-password" />
      </label>
      <div className="wd-acts">
        <button type="submit" className="btn btn-primary" disabled={problem !== null || busy} aria-busy={busy || undefined}>
          비밀번호 정하고 로그인
        </button>
        {problem !== null && <span className="ctl-why">{problem}</span>}
      </div>
    </form>
  );
}
