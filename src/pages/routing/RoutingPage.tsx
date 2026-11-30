import { useCallback, useEffect, useState } from 'react';
import { Eye, EyeOff, GitBranch, RefreshCw, Save } from 'lucide-react';
import { useConfirmation } from '../../components/ConfirmationDialog';
import { Badge } from '../../components/Badge';
import { Button } from '../../components/Button';
import { Dialog } from '../../components/Dialog';
import { PageHeader } from '../../components/PageHeader';
import { useI18n } from '../../i18n';
import { APP_NAVIGATION_REQUEST_EVENT, type AppNavigationRequest } from '../../navigation';
import { applyRoutingPlan, readRoutingBoard, validateRoutingPlan, type RoutingBoard } from '../../services/routing';
import { diffPlan, draftFromBoard, resolveRoute, type RoutingDraft } from './routingPlan';
import { PolicyStrip } from './PolicyStrip';
import { TierLadder } from './TierLadder';
import './RoutingPage.css';

const ROUTING_HIDE_DISABLED_KEY = 'cpa-gui.routing-hide-disabled';

export function RoutingPage() {
  const { t } = useI18n();
  const [board, setBoard] = useState<RoutingBoard | null>(null);
  const [plan, setPlan] = useState<RoutingDraft | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const [saved, setSaved] = useState(false);
  const [needsRefresh, setNeedsRefresh] = useState(false);
  const [pendingConfirm, setPendingConfirm] = useState(false);
  const { askConfirmation, confirmationDialog } = useConfirmation();
  const [hideDisabled, setHideDisabled] = useState(() => {
    try {
      return typeof window !== "undefined" && window.localStorage.getItem(ROUTING_HIDE_DISABLED_KEY) === "true";
    } catch {
      return false;
    }
  });
  const toggleHideDisabled = () => {
    setHideDisabled(prev => {
      const next = !prev;
      try {
        if (typeof window !== "undefined") window.localStorage.setItem(ROUTING_HIDE_DISABLED_KEY, String(next));
      } catch { /* storage preference */ }
      return next;
    });
  };
  const diff = board && plan ? diffPlan(board, plan) : null;
  const dirty = !!diff?.changes.length;
  const accept = (value: RoutingBoard) => { setBoard(value); setPlan(draftFromBoard(value)); setNeedsRefresh(false); };
  const refresh = useCallback(async () => {
    setBusy(true); setError(''); setSaved(false);
    try { accept(await readRoutingBoard()); } catch (failure) { setError(String(failure)); } finally { setBusy(false); }
  }, []);
  useEffect(() => { void refresh(); }, [refresh]);
  useEffect(() => {
    const navigate = (event: Event) => {
      if (!busy && !dirty) return;
      const navigation = event as AppNavigationRequest;
      navigation.preventDefault();
      if (busy) return;
      void askConfirmation({ title: t('routing.title'), message: t('routing.leave') }).then((confirmed) => {
        if (confirmed) navigation.detail();
      });
    };
    const unload = (event: BeforeUnloadEvent) => { if (dirty || busy) { event.preventDefault(); event.returnValue = ''; } };
    window.addEventListener(APP_NAVIGATION_REQUEST_EVENT, navigate);
    window.addEventListener('beforeunload', unload);
    return () => { window.removeEventListener(APP_NAVIGATION_REQUEST_EVENT, navigate); window.removeEventListener('beforeunload', unload); };
  }, [askConfirmation, busy, dirty, t]);
  let invalidReason = '';
  if (board && diff) {
    try { validateRoutingPlan(board, diff.plan); }
    catch (failure) { invalidReason = failure instanceof Error ? failure.message : String(failure); }
  }
  const apply = async () => {
    if (!diff || busy) return;
    setBusy(true); setError(''); setSaved(false);
    try { accept(await applyRoutingPlan(diff.plan)); setSaved(true); }
    catch (failure) { setError(String(failure)); setNeedsRefresh(true); }
    finally { setBusy(false); }
  };
  const disabled = busy || needsRefresh || !!board?.partial.length;
  const describeChange = (change: NonNullable<typeof diff>['changes'][number]) => {
    const member = board?.members.find(item => item.key === change.key);
      const name = change.kind === 'setting' ? t(`routing.${change.field as keyof RoutingBoard['settings']}`) : (member?.remark || member?.name);
    const field = change.kind === 'priority' ? t('routing.priority') : change.kind === 'weight' ? t('routing.weightIndex', { index: Number(change.field) + 1 }) : '';
    const display = (value: unknown) => typeof value === 'boolean' ? t(value ? 'routing.on' : 'routing.off') : value === null || value === '' ? t('routing.inherited') : value === 'round-robin' || value === 'weighted-round-robin' || value === 'fill-first' ? t(`routing.${value}`) : String(value);
    return { name, field, detail: t('routing.changeDetail', { from: display(change.from), to: display(change.to) }) };
  };
  return <section className="page routing-page" aria-busy={busy}>
    <PageHeader
      className="routing-heading"
      actionsClassName="routing-actions"
      icon={<GitBranch size={20} aria-hidden="true" />}
      title={t('routing.title')}
      subtitle={t('routing.description')}
      actions={<>
        {diff && dirty && <details className="routing-changes"><summary className="routing-summary-pill">{t('routing.changeCount', { count: diff.changes.length })}</summary><div className="routing-change-list routing-change-list--popover">{diff.changes.map((change, index) => { const described = describeChange(change); return <div key={index}><strong>{described.name || t('routing.title')}</strong><span>{described.field}</span><span>{described.detail}</span></div>; })}</div></details>}
        <Button variant="secondary" className={hideDisabled ? 'active' : undefined} disabled={busy} onClick={toggleHideDisabled} title={t(hideDisabled ? 'routing.showDisabled' : 'routing.hideDisabled')} icon={hideDisabled ? <Eye size={15} /> : <EyeOff size={15} />}><span>{t(hideDisabled ? 'routing.showDisabled' : 'routing.hideDisabled')}</span></Button>
        <Button variant="secondary" disabled={busy} icon={<RefreshCw size={15} />} onClick={() => {
          if (!dirty) { void refresh(); return; }
          void askConfirmation({ title: t('routing.title'), message: t('routing.leave') }).then((confirmed) => {
            if (confirmed) void refresh();
          });
        }}>{t('routing.refresh')}</Button>
        <Button variant="secondary" disabled={!dirty || busy} onClick={() => { if (board) { setPlan(draftFromBoard(board)); setSaved(false); } }}>{t('routing.reset')}</Button>
        <Button variant="primary" disabled={disabled || !dirty || !!invalidReason} icon={<Save size={15} />} onClick={() => setPendingConfirm(true)}>{t(busy ? 'routing.saving' : 'routing.apply')}</Button>
        {dirty && invalidReason && <p className="routing-action-hint" role="status">{invalidReason}</p>}
      </>}
    />
    {pendingConfirm && <Dialog alert className="close-dialog routing-confirm-dialog" backdropClassName="close-dialog-backdrop" tabIndex={-1} labelledBy="routing-confirm-title" describedBy="routing-confirm-description" onClose={() => setPendingConfirm(false)} closeDisabled={busy}>
      <div className="close-dialog-heading"><h2 id="routing-confirm-title">{t('routing.reviewTitle')}</h2></div>
      <p id="routing-confirm-description">{t('routing.reviewHint', { count: diff?.changes.length ?? 0 })}</p>
      {diff && diff.changes.length > 0 ? (
        <div className="routing-confirm-changes" role="list" aria-label={t('ui.phase3.routingChangesLabel')}>
          {diff.changes.map((change, index) => {
            const described = describeChange(change);
            return (
              <div className="routing-confirm-change-row" role="listitem" key={index}>
                <div className="routing-confirm-change-target">
                  <strong>{described.name || t('routing.title')}</strong>
                  {described.field ? <Badge size="sm" className="routing-confirm-change-field">{described.field}</Badge> : null}
                </div>
                <code className="routing-confirm-change-diff">{described.detail}</code>
              </div>
            );
          })}
        </div>
      ) : null}
      <div className="close-dialog-actions">
        <button type="button" className="close-choice-button secondary-button" disabled={busy} onClick={() => setPendingConfirm(false)}><span>{t('common.cancel')}</span></button>
        <button type="button" className="close-choice-button primary-button" disabled={busy} onClick={() => { setPendingConfirm(false); void apply(); }}><span>{busy ? t('routing.saving') : t('routing.apply')}</span></button>
      </div></Dialog>}
    {error && <p role="alert" className="routing-error">{error}</p>}
    {board?.partial.length ? <p role="alert" className="routing-error">{t('routing.partial')} ({board.partial.join(', ')})</p> : null}
    <div role="status" className="routing-status">{saved ? t('routing.saved') : dirty ? t('routing.dirty') : busy ? t('routing.loading') : ''}</div>
    {board && plan && diff && <div className="routing-workspace"><div className="routing-board"><TierLadder board={board} draft={plan} tierPriorities={diff.tierPriorities} preview={resolveRoute(board, plan)} disabled={disabled} hideDisabled={hideDisabled} onChange={next => { if (diffPlan(board, next)) { setPlan(next); setSaved(false); setError(''); } else setError(t('routing.fixedConflict')); }} /></div>
      <aside className="routing-aside"><PolicyStrip settings={plan.settings} disabled={disabled} onChange={settings => { setPlan({ ...plan, settings }); setSaved(false); }} /></aside>
    </div>}
    {confirmationDialog}
  </section>;
}
