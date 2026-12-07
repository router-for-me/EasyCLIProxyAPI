import { useEffect, useState } from 'react';
import { Check, Copy, LoaderCircle, Search, X } from 'lucide-react';
import { MessageNotice } from '../appNotice';
import { useI18n } from '../i18n';
import { copyTextToClipboard } from '../services/clipboard';
import { managementApi } from '../services/managementApi';
import { oauthModelsFromPayload, type OAuthModelDefinition } from '../services/oauthModels';
import { Dialog } from './Dialog';

export function AuthFileModelsDialog({ name, displayName = name, onClose }: {
  name: string;
  displayName?: string;
  onClose: () => void;
}) {
  const { t } = useI18n();
  const [models, setModels] = useState<OAuthModelDefinition[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState('');
  const [search, setSearch] = useState('');
  const [copied, setCopied] = useState('');

  useEffect(() => {
    let cancelled = false;
    setLoading(true);
    setModels([]);
    setError('');
    void managementApi.get('/credentials/models', { name })
      .then((payload) => { if (!cancelled) setModels(oauthModelsFromPayload(payload)); })
      .catch((e: unknown) => { if (!cancelled) setError(String(e)); })
      .finally(() => { if (!cancelled) setLoading(false); });
    return () => { cancelled = true; };
  }, [name]);

  const query = search.trim().toLowerCase();
  const visibleModels = models.filter((m) => `${m.id} ${m.displayName ?? ''}`.toLowerCase().includes(query));
  const copyModel = async (id: string) => {
    try { await copyTextToClipboard(id); setCopied(id); } catch (e) { setError(String(e)); }
  };

  return (
    <Dialog className="model-discovery-dialog auth-model-dialog auth-model-view-dialog" backdropClassName="model-discovery-backdrop" labelledBy="auth-model-view-title" onClose={onClose} dismissOnBackdrop>
      <div className="model-discovery-header">
        <div>
          <h2 id="auth-model-view-title">{t('authFiles.models.viewTitle')}</h2>
          <span className="auth-model-target">{displayName}</span>
          <span>{t('authFiles.models.viewDescription')}</span>
        </div>
        <button type="button" className="icon-button quiet" onClick={onClose} title={t('common.close')} aria-label={t('common.close')}><X size={18} aria-hidden="true" /></button>
      </div>
      <div className="model-discovery-search search-control" data-size="default">
        <Search size={16} aria-hidden="true" />
        <input autoFocus value={search} onChange={(e) => setSearch(e.currentTarget.value)} placeholder={t('authFiles.models.search')} />
      </div>
      <div className="surface-section model-discovery-content">
        {loading ? (
          <div className="model-discovery-message"><LoaderCircle size={20} className="spin" />{t('authFiles.models.loading')}</div>
        ) : (
          <div className="model-discovery-results">
            <MessageNotice message={error} onDismiss={() => setError('')} />
            {!visibleModels.length ? (
              <div className="model-discovery-message">{t(models.length ? 'authFiles.models.noMatch' : 'authFiles.models.viewEmpty')}</div>
            ) : (
              <div className="model-discovery-list">
                {visibleModels.map((m) => (
                  <button type="button" className="model-discovery-row auth-model-view-row" key={m.id} onClick={() => void copyModel(m.id)} title={t('authFiles.models.copyModel')}>
                    <span><strong title={m.id}>{m.id}</strong>{m.displayName ? <small title={m.displayName}>{m.displayName}</small> : null}</span>
                    {copied === m.id ? <Check size={16} /> : <Copy size={16} />}
                  </button>
                ))}
              </div>
            )}
          </div>
        )}
      </div>
      <div className="model-discovery-actions">
        <button type="button" className="secondary-button" onClick={onClose}>{t('common.close')}</button>
      </div>
    </Dialog>
  );
}
