import React from 'react';
import { createRoot } from 'react-dom/client';
import { mockIPC } from '@tauri-apps/api/mocks';
import { I18nProvider } from '../../src/i18n';
import { QuotaPage } from '../../src/pages/QuotaPage';
import { updateQuotaCache } from '../../src/services/quotaCache';
import { quotaKey, type QuotaState } from '../../src/services/quotaService';
import '../../src/styles/index.css';

// Fictional credentials and local IPC only; this fixture never connects to an upstream service.
localStorage.setItem('easy-cli-proxy-api.locale', 'en');
document.documentElement.dataset.theme = 'light';

const files: Record<string, unknown>[] = [
  { name: 'codex-team.json', provider: 'codex', type: 'codex', auth_index: 'codex-1', email: 'codex@example.test' },
  { name: 'aws-quickwork-1.json', provider: 'aws-quickwork', type: 'aws-quickwork', auth_index: 'aws-1', supports_quota: true },
  { name: 'aws-quickwork-2.json', provider: 'aws-quickwork', type: 'aws-quickwork', auth_index: 'aws-2', supports_quota: true },
  { name: 'doubao-1.json', provider: 'doubao', type: 'doubao', auth_index: 'doubao-1', supports_quota: true },
  { name: 'step2api-1.json', provider: 'step2api', type: 'step2api', auth_index: 'step2api-1', supports_quota: true },
  { name: 'zcode-1.json', provider: 'zcode', type: 'zcode', auth_index: 'zcode-1', supports_quota: true },
];

updateQuotaCache(Object.fromEntries(files.map((file, index) => [
  quotaKey(file),
  { status: 'success', rows: [{ label: `${index}-window`, remainingPercent: 60 }] } satisfies QuotaState,
])));

mockIPC(async (cmd, args) => {
  if (cmd === 'set_app_locale') return null;
  if (cmd !== 'management_request') throw new Error(`Unhandled fixture command: ${cmd}`);
  const request = (args as { request?: { path?: string; method?: string } } | undefined)?.request;
  if (request?.path === '/credentials' && request?.method === 'GET') {
    return { observed_at: new Date().toISOString(), files: structuredClone(files) };
  }
  if (request?.path === '/plugins' && request?.method === 'GET') return { plugins: [] };
  throw new Error(`Unhandled fixture request: ${request?.method} ${request?.path}`);
});

createRoot(document.getElementById('root')!).render(
  <I18nProvider><div className="app-shell">
    <aside className="sidebar" aria-hidden="true" />
    <div className="workspace"><main className="content"><QuotaPage /></main></div>
  </div></I18nProvider>,
);
