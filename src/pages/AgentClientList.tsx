import { Checkbox } from '../components/Checkbox';
import { Fragment, useEffect, useLayoutEffect, useId, useRef, useState, type ReactNode } from 'react';
import { RefreshCw, Search, SlidersHorizontal, X } from 'lucide-react';
import { MessageNotice } from '../appNotice';
import { Dialog } from '../components/Dialog';
import { EmptyState } from '../components/EmptyState';
import { useI18n } from '../i18n';

const VISIBLE_CLIENTS_KEY = 'cpa-gui.agent-visible-clients.v1';

type Client<Id extends string> = {
  id: Id;
  name: string;
  icon: ReactNode;
  summary: string;
  installed: boolean;
  detected: boolean;
};

function readVisibleClients<Id extends string>(clients: Client<Id>[]): Id[] | null {
  try {
    const value: unknown = JSON.parse(window.localStorage.getItem(VISIBLE_CLIENTS_KEY) ?? 'null');
    if (!Array.isArray(value)) return null;
    const known = clients.filter((client) => value.includes(client.id)).map((client) => client.id);
    return known.length ? known : null;
  } catch {
    return null;
  }
}

export function AgentClientList<Id extends string>({
  clients, selected, onSelect, onRefresh, loading, busy, error, onDismissError,
}: {
  clients: Client<Id>[];
  selected: Id;
  onSelect: (id: Id) => void;
  onRefresh: () => void;
  loading: boolean;
  busy: boolean;
  error: string;
  onDismissError: () => void;
}) {
  const { t } = useI18n();
  const [visibleIds, setVisibleIds] = useState(() => readVisibleClients(clients));
  const [managing, setManaging] = useState(false);
  const listRef = useRef<HTMLDivElement>(null);
  const close = () => setManaging(false);
  const [draftIds, setDraftIds] = useState<Id[] | null>(null);
  const [query, setQuery] = useState('');
  const [listQuery, setListQuery] = useState('');
  const listSearchRef = useRef<HTMLInputElement>(null);
  // Stable sorting keeps the existing order within each installation group.
  const orderedClients = [...clients].sort((left, right) => Number(right.installed) - Number(left.installed));
  // Keep the current client reachable even when detection fails or it was uninstalled.
  const automaticIds = orderedClients.filter((client) => client.detected || client.id === selected)
    .map((client) => client.id);
  const activeVisibleIds = visibleIds ?? automaticIds;
  const visibleClients = orderedClients.filter((client) => activeVisibleIds.includes(client.id));
  const normalizedListQuery = listQuery.trim().toLowerCase();
  const matchesListQuery = (client: Client<Id>) =>
    client.name.toLowerCase().includes(normalizedListQuery)
    || client.summary.toLowerCase().includes(normalizedListQuery);
  const filteredVisibleClients = normalizedListQuery
    ? visibleClients.filter(matchesListQuery)
    : visibleClients;
  const hiddenMatchingClients = normalizedListQuery
    ? orderedClients.filter((client) => !activeVisibleIds.includes(client.id) && matchesListQuery(client))
    : [];
  const displayEntries = [
    ...filteredVisibleClients.map((client) => ({ client, hidden: false })),
    ...hiddenMatchingClients.map((client, index) => ({ client, hidden: true, firstHidden: index === 0 })),
  ];
  const draftSelection = draftIds ?? automaticIds;
  const searchRef = useRef<HTMLInputElement>(null);
  const titleId = useId();
  const descriptionId = useId();

  useLayoutEffect(() => {
    const activeButton = listRef.current?.querySelector<HTMLElement>('button.active');
    activeButton?.scrollIntoView({ block: 'nearest' });
  }, [selected, visibleClients.length]);

  useEffect(() => {
    if (!busy && visibleIds && !visibleIds.includes(selected) && visibleIds.length) {
      onSelect(visibleIds[0]);
    }
  }, [busy, onSelect, selected, visibleIds]);

  const persistVisibleIds = (nextIds: Id[] | null) => {
    try {
      if (nextIds === null) window.localStorage.removeItem(VISIBLE_CLIENTS_KEY);
      else window.localStorage.setItem(VISIBLE_CLIENTS_KEY, JSON.stringify(nextIds));
    } catch {
      // Still allow a session-only preference when browser storage is unavailable.
    }
    setVisibleIds(nextIds);
  };

  const save = () => {
    if (!draftSelection.length) return;
    persistVisibleIds(draftIds);
    if (!draftSelection.includes(selected)) {
      const first = orderedClients.find((client) => draftSelection.includes(client.id));
      if (first) onSelect(first.id);
    }
    setManaging(false);
  };

  const matches = orderedClients.filter((client) => client.name.toLowerCase().includes(query.trim().toLowerCase()));

  return <>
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
        <input
          ref={listSearchRef}
          type="search"
          value={listQuery}
          disabled={busy}
          placeholder={t('agents.clients.search')}
          aria-label={t('agents.clients.search')}
          onChange={(event) => {
            setListQuery(event.currentTarget.value);
          }}
          onKeyDown={(event) => {
            if (event.key === 'Escape' && listQuery) {
              setListQuery('');
            }
          }}
        />
        {listQuery ? (
          <button
            type="button"
            className="icon-button quiet tiny-button"
            aria-label={t('quota.search.clear')}
            title={t('quota.search.clear')}
            onClick={() => {
              setListQuery('');
              listSearchRef.current?.focus();
            }}
          >
            <X size={13} aria-hidden="true" />
          </button>
        ) : null}
      </div>
      <div className="agent-list-items" ref={listRef}>
        {displayEntries.length ? displayEntries.map((entry) => {
          const { client, hidden } = entry;
          const summaryText = hidden
            ? `${t('ui.ux.agentAddAndSelectHint')} · ${client.summary}`
            : client.summary;
          return (
            <Fragment key={client.id}>
              {'firstHidden' in entry && entry.firstHidden ? (
                <div className="agent-hidden-matches-heading" role="presentation">
                  {t('ui.ux.agentHiddenMatchesLabel')}
                </div>
              ) : null}
              <button
                type="button"
                className={selected === client.id ? 'active' : ''}
                aria-pressed={selected === client.id}
                onClick={() => {
                  if (hidden) {
                    const nextIds = [...activeVisibleIds, client.id];
                    persistVisibleIds(nextIds);
                    setListQuery('');
                  }
                  onSelect(client.id);
                }}
                disabled={busy}
              >
                <span className="agent-client-icon">{client.icon}</span>
                <span><strong title={client.name}>{client.name}</strong><small title={summaryText}>{summaryText}</small></span>
                {client.installed ? <i className="agent-installed-indicator" title={t('agents.clientDetected')} aria-hidden="true" /> : null}
              </button>
            </Fragment>
          );
        }) : (
          <EmptyState variant="compact" title={t('agents.clients.noResults')} />
        )}
      </div>
      <div className="agent-client-list-footer">
        <small>{t('agents.clients.listed', { count: visibleClients.length })}</small>
        <button type="button" className="secondary-button compact-button" disabled={busy || loading}
          onClick={() => { setDraftIds(visibleIds); setQuery(''); setManaging(true); }}>
          <SlidersHorizontal size={15} aria-hidden="true" />{t('agents.clients.manage')}
        </button>
      </div>
    </aside>
    {managing ? <Dialog className="agent-client-manager" labelledBy={titleId} describedBy={descriptionId}
      initialFocusRef={searchRef} onClose={close}>
      <header>
        <h2 id={titleId}>{t('agents.clients.manage')}</h2>
        <button type="button" className="icon-button quiet" aria-label={t('common.close')} onClick={close}>
          <X size={18} aria-hidden="true" />
        </button>
      </header>
      <p id={descriptionId}>{t('agents.clients.description')}</p>
      <div className="agent-client-search search-control" data-size="default">
        <Search size={16} aria-hidden="true" />
        <input ref={searchRef} type="search" value={query} onChange={(event) => setQuery(event.currentTarget.value)}
          placeholder={t('agents.clients.search')} aria-label={t('agents.clients.search')} />
      </div>
      <div className="agent-client-catalog">
        {matches.map((client) => <label key={client.id} className="agent-client-option">
          <Checkbox aria-label={client.name} checked={draftSelection.includes(client.id)} onChange={(event) => setDraftIds(event.currentTarget.checked
              ? [...draftSelection, client.id] : draftSelection.filter((id) => id !== client.id))} />
          <span className="agent-client-icon">{client.icon}</span>
          <span className="agent-client-option-copy"><strong>{client.name}</strong><small title={client.summary}>{client.summary}</small></span>
        </label>)}
        {!matches.length ? <p role="status">{t('agents.clients.noResults')}</p> : null}
      </div>
      <div className="agent-client-manager-defaults">
        <button type="button" className="secondary-button compact-button" onClick={() => setDraftIds(null)}>
          {t('agents.clients.automatic')}
        </button>
        <small>{t('agents.clients.automaticHint')}</small>
      </div>
      <footer>
        <span role="status">{t(draftSelection.length ? 'agents.clients.selected' : 'agents.clients.minimum', { count: draftSelection.length })}</span>
        <div>
          <button type="button" className="secondary-button" onClick={() => setManaging(false)}>{t('common.cancel')}</button>
          <button type="button" className="primary-button" onClick={save} disabled={!draftSelection.length}>{t('common.save')}</button>
        </div>
      </footer>
    </Dialog> : null}
  </>;
}
