import { createRoot } from 'react-dom/client';

import { App } from './App';
import './styles.css';

// No StrictMode: it would run the attach effect twice and attach the terminal twice.
createRoot(document.getElementById('root')!).render(<App />);
