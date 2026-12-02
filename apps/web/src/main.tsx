import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';
import { AuthGate } from './auth/AuthGate';
import { Shell } from './Shell';
import './tokens.css';
import './base.css';
import './ui/ui.css';
import './shell/shell.css';
import './styles.css';
import './ui/panes.css';
import './ui/prose.css';
import './work/work.css';
import './decisions/decisions.css';
import './documents/documents.css';
import './inbox/inbox.css';
import './ui/contradictions.css';
import './review/review.css';
import './review/explanation.css';
import './question/question.css';
import './sessions/sessions.css';
import './accounts/accounts.css';
import './vault/vault.css';
import './gateway/gateway.css';
import './chat/chat.css';
import './ade/ade.css';
import './org/org.css';
import './me/me.css';
import './audit/audit.css';
import './auth/auth.css';
import './kit/kit.css';

createRoot(document.getElementById('root')!).render(
  <StrictMode>
    <AuthGate>{(auth, reread) => <Shell auth={auth} onAuthChanged={reread} />}</AuthGate>
  </StrictMode>,
);
