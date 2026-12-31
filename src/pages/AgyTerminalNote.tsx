import { useEffect, useState } from 'react';
import { Check, Copy, Terminal } from 'lucide-react';
import { Select } from '../components/Select';
import { useI18n } from '../i18n';
import { agyTerminalCommands, type AgyShell } from '../services/agyTerminalCommands';
import { copyTextToClipboard } from '../services/clipboard';
import { maskSecret } from '../services/managementApi';

type Props = { directory?: string; apiKey?: string | null; baseUrl?: string | null };

export function AgyTerminalNote({ directory, apiKey, baseUrl }: Props) {
  const { t } = useI18n();
  const [shell, setShell] = useState<AgyShell>(() => /^Win|Windows NT/i.test(navigator.platform || navigator.userAgent) ? 'powershell' : 'unix');
  const [feedback, setFeedback] = useState<'copied' | 'failed'>();
  const commands = agyTerminalCommands(shell, apiKey ?? '', baseUrl ?? '', directory);
  useEffect(() => { setFeedback(undefined); }, [commands]);
  useEffect(() => {
    if (!feedback) return;
    const timer = window.setTimeout(() => setFeedback(undefined), 2200);
    return () => window.clearTimeout(timer);
  }, [feedback]);
  const copy = async () => {
    try { await copyTextToClipboard(commands); setFeedback('copied'); }
    catch { setFeedback('failed'); }
  };
  const Icon = feedback === 'copied' ? Check : Copy;
  return (
    <aside className="agent-agy-note" aria-label={t('agents.agy.note')}>
      <header>
        <strong><Terminal size={15} aria-hidden="true" />{t('agents.agy.note')}</strong>
        {commands && <>
          <Select aria-label={t('agents.agy.shell')} value={shell} onChange={e => setShell(e.currentTarget.value as AgyShell)}>
            <option value="powershell">PowerShell</option>
            <option value="unix">Bash / Zsh</option>
          </Select>
          <button type="button" className="secondary-button compact-button" onClick={copy}>
            <Icon size={13} aria-hidden="true" />{t(feedback === 'copied' ? 'agents.agy.copied' : 'agents.agy.copy')}
          </button>
        </>}
      </header>
      {!apiKey || !baseUrl ? <p>{t('agents.agy.apply')}</p> : !commands ? <p role="alert">{t('agents.agy.invalidPath')}</p> : <>
        <p>{t('agents.agy.instructions')}</p>
        <pre><code>{agyTerminalCommands(shell, maskSecret(apiKey), baseUrl, directory)}</code></pre>
        <p><code>/model</code> {t('agents.agy.switch')} · {t('agents.agy.session')}</p>
        {feedback === 'failed' && <p role="alert">{t('common.copyFailed')}</p>}
      </>}
    </aside>
  );
}
