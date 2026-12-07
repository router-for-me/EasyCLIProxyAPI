import { Fragment, memo, useEffect, useId, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from 'react';
import { RefreshCw, Search, SlidersHorizontal, X } from 'lucide-react';
import { Checkbox } from '../components/Checkbox';
import { Dialog } from '../components/Dialog';
import { EmptyState } from '../components/EmptyState';
import { MessageNotice } from '../appNotice';
import { useI18n } from '../i18n';
import { readJsonStorage, removeStorage, writeJsonStorage } from '../services/storage';
import './AgentClientList.css';

const VISIBLE_CLIENTS_KEY = 'cpa-gui.agent-visible-clients.v1';

type Client<Id extends string> = {
  id: Id; name: string; icon: ReactNode; summary: string; installed: boolean; detected: boolean;
};

function readVisibleClients<Id extends string>(clients: Client<Id>[]): Id[] | null {
  const value = readJsonStorage<unknown>(VISIBLE_CLIENTS_KEY, null);
  if (!Array.isArray(value)) return null;
  const known = clients.filter((c) => value.includes(c.id)).map((c) => c.id);
  return known.length ? known : null;
}

function AgentClientListInner<Id extends string>({
  clients, selected, onSelect, onRefresh, loading, busy, error, onDismissError,
}: {
  clients: Client<Id>[]; selected: Id; onSelect: (id: Id) => void; onRefresh: () => void;
  loading: boolean; busy: boolean; error: string; onDismissError: () => void;
}) {
  const { t } = useI18n();
  const [visibleIds, setVisibleIds] = useState(() => readVisibleClients(clients));
  const [managing, setManaging] = useState(false);
  const [draftIds, setDraftIds] = useState<Id[] | null>(null);
  const [query, setQuery] = useState('');
  const [listQuery, setListQuery] = useState('');
  const listRef = useRef<HTMLDivElement>(null);
  const listSearchRef = useRef<HTMLInputElement>(null);
  const searchRef = useRef<HTMLInputElement>(null);
  const titleId = useId();
  const descriptionId = useId();
  const close = () => setManaging(false);

  const orderedClients = useMemo(
    () => [...clients].sort((l, r) => Number(r.installed) - Number(l.installed)),
    [clients],
  );
  const automaticIds = useMemo(
    () => orderedClients.filter((c) => c.detected || c.id === selected).map((c) => c.id),
    [orderedClients, selected],
  );
  const activeVisibleIds = visibleIds ?? automaticIds;
  const visibleIdSet = useMemo(() => new Set(activeVisibleIds), [activeVisibleIds]);
  const visibleClients = useMemo(
    () => orderedClients.filter((c) => visibleIdSet.has(c.id)),
    [orderedClients, visibleIdSet],
  );
  const displayEntries = useMemo(() => {
    const q = listQuery.trim().toLowerCase();
    const match = (c: Client<Id>) => c.name.toLowerCase().includes(q) || c.summary.toLowerCase().includes(q);
    const shown = (q ? visibleClients.filter(match) : visibleClients).map((client) => ({ client, hidden: false, firstHidden: false }));
    const hidden = q ? orderedClients.filter((c) => !visibleIdSet.has(c.id) && match(c))
      .map((client, i) => ({ client, hidden: true, firstHidden: i === 0 })) : [];
    return [...shown, ...hidden];
  }, [listQuery, orderedClients, visibleClients, visibleIdSet]);

  const draftSelection = draftIds ?? automaticIds;
  const matches = useMemo(() => {
    const q = query.trim().toLowerCase();
    return q ? orderedClients.filter((c) => c.name.toLowerCase().includes(q)) : orderedClients;
  }, [orderedClients, query]);

  useLayoutEffect(() => {
    listRef.current?.querySelector<HTMLElement>('button.active')?.scrollIntoView({ block: 'nearest' });
  }, [selected, visibleClients.length]);

  useEffect(() => {
    if (!busy && visibleIds?.length && !visibleIds.includes(selected)) onSelect(visibleIds[0]);
  }, [busy, onSelect, selected, visibleIds]);

  const persistVisibleIds = (nextIds: Id[] | null) => {
    if (nextIds === null) removeStorage(VISIBLE_CLIENTS_KEY);
    else writeJsonStorage(VISIBLE_CLIENTS_KEY, nextIds);
    setVisibleIds(nextIds);
  };

  const save = () => {
    if (!draftSelection.length) return;
    persistVisibleIds(draftIds);
    if (!draftSelection.includes(selected)) {
      const first = orderedClients.find((c) => draftSelection.includes(c.id));
      if (first) onSelect(first.id);
    }
    setManaging(false);
  };

  return (
    <>
      <aside className="panel agent-client-list" aria-label={t('agents.localClients')}>
        <div className="agent-client-list-heading">
          <strong>{t('agents.localClients')}</strong>
          <button type="button" className="icon-button quiet small-button" onClick={onRefresh}
            disabled={loading || busy} title={t('agents.redetect')} aria-label={t('agents.redetect')}>
            <RefreshCw size={15} className={loading ? 'spin' : ''} aria-hidden="true" />
          </button>
        </div>
        {error ? <MessageNotice message={error} onDismiss={onDismissError} /> : null}
        <div className="agent-client-quick-search search-control" data-size="compact">
          <Search size={14} aria-hidden="true" />
          <input ref={listSearchRef} type="search" value={listQuery} disabled={busy}
            placeholder={t('agents.clients.search')} aria-label={t('agents.clients.search')}
            onChange={(e) => setListQuery(e.currentTarget.value)}
            onKeyDown={(e) => { if (e.key === 'Escape' && listQuery) setListQuery(''); }} />
          {listQuery ? (
            <button type="button" className="icon-button quiet tiny-button" aria-label={t('quota.search.clear')} title={t('quota.search.clear')}
              onClick={() => { setListQuery(''); listSearchRef.current?.focus(); }}>
              <X size={13} aria-hidden="true" />
            </button>
          ) : null}
        </div>
        <div className="agent-list-items" ref={listRef}>
          {displayEntries.length ? displayEntries.map(({ client, hidden, firstHidden }) => {
            const summaryText = hidden ? `${t('ui.ux.agentAddAndSelectHint')} · ${client.summary}` : client.summary;
            return (
              <Fragment key={client.id}>
                {firstHidden ? <div className="agent-hidden-matches-heading" role="presentation">{t('ui.ux.agentHiddenMatchesLabel')}</div> : null}
                <button type="button" className={selected === client.id ? 'active' : ''} aria-pressed={selected === client.id} disabled={busy}
                  onClick={() => { if (hidden) { persistVisibleIds([...activeVisibleIds, client.id]); setListQuery(''); } onSelect(client.id); }}>
                  <span className="agent-client-icon">{client.icon}</span>
                  <span><strong title={client.name}>{client.name}</strong><small title={summaryText}>{summaryText}</small></span>
                  {client.installed ? <i className="agent-installed-indicator" title={t('agents.clientDetected')} aria-hidden="true" /> : null}
                </button>
              </Fragment>
            );
          }) : <EmptyState variant="compact" title={t('agents.clients.noResults')} />}
        </div>
        <div className="agent-client-list-footer">
          <small>{t('agents.clients.listed', { count: visibleClients.length })}</small>
          <button type="button" className="secondary-button compact-button" disabled={busy || loading}
            onClick={() => { setDraftIds(visibleIds); setQuery(''); setManaging(true); }}>
            <SlidersHorizontal size={15} aria-hidden="true" />{t('agents.clients.manage')}
          </button>
        </div>
      </aside>
      {managing ? (
        <Dialog className="agent-client-manager" labelledBy={titleId} describedBy={descriptionId} initialFocusRef={searchRef} onClose={close}>
          <header>
            <h2 id={titleId}>{t('agents.clients.manage')}</h2>
            <button type="button" className="icon-button quiet" aria-label={t('common.close')} onClick={close}><X size={18} aria-hidden="true" /></button>
          </header>
          <p id={descriptionId}>{t('agents.clients.description')}</p>
          <div className="agent-client-search search-control" data-size="default">
            <Search size={16} aria-hidden="true" />
            <input ref={searchRef} type="search" value={query} onChange={(e) => setQuery(e.currentTarget.value)}
              placeholder={t('agents.clients.search')} aria-label={t('agents.clients.search')} />
          </div>
          <div className="agent-client-catalog">
            {matches.map((client) => (
              <label key={client.id} className="agent-client-option">
                <Checkbox aria-label={client.name} checked={draftSelection.includes(client.id)}
                  onChange={(e) => setDraftIds(e.currentTarget.checked ? [...draftSelection, client.id] : draftSelection.filter((id) => id !== client.id))} />
                <span className="agent-client-icon">{client.icon}</span>
                <span className="agent-client-option-copy"><strong>{client.name}</strong><small title={client.summary}>{client.summary}</small></span>
              </label>
            ))}
            {!matches.length ? <p role="status">{t('agents.clients.noResults')}</p> : null}
          </div>
          <div className="agent-client-manager-defaults">
            <button type="button" className="secondary-button compact-button" onClick={() => setDraftIds(null)}>{t('agents.clients.automatic')}</button>
            <small>{t('agents.clients.automaticHint')}</small>
          </div>
          <footer>
            <span role="status">{t(draftSelection.length ? 'agents.clients.selected' : 'agents.clients.minimum', { count: draftSelection.length })}</span>
            <div>
              <button type="button" className="secondary-button" onClick={close}>{t('common.cancel')}</button>
              <button type="button" className="primary-button" onClick={save} disabled={!draftSelection.length}>{t('common.save')}</button>
            </div>
          </footer>
        </Dialog>
      ) : null}
    </>
  );
}

export const AgentClientList = memo(AgentClientListInner) as typeof AgentClientListInner;
