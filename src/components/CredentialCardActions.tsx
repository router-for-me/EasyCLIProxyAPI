import { useEffect, useId, useRef, useState } from 'react';
import { Check, Copy, Ellipsis, List, RefreshCw, Settings2, SlidersHorizontal, Trash2 } from 'lucide-react';
import { useI18n } from '../i18n';
import { DropdownMenu, type DropdownMenuItem } from './DropdownMenu';
import { Switch } from './Switch';

export type CredentialCardActionsProps = {
  identity: string; disabled: boolean; busy: boolean; resettingCooldown: boolean;
  oauth: boolean; runtimeOnly: boolean; hasProvider: boolean; canRefresh: boolean;
  refreshing: boolean; copied: boolean; expanded: boolean; detailsId: string;
  onRefresh: () => void; onSettings: () => void; onExclusions: () => void; onModels: () => void;
  onCopy: () => void; onDelete: () => void; onToggle: () => void; onDetails: () => void;
};

export function CredentialCardActions(props: CredentialCardActionsProps) {
  const { t } = useI18n();
  const [open, setOpen] = useState(false);
  const [upward, setUpward] = useState(false);
  const id = useId();
  const wrap = useRef<HTMLDivElement>(null);
  const trigger = useRef<HTMLButtonElement>(null);
  const focusLast = useRef(false);
  const close = (restore = false) => { setOpen(false); if (restore) trigger.current?.focus(); };
  const show = (last = false) => {
    if (props.busy) return;
    focusLast.current = last;
    const rect = trigger.current?.getBoundingClientRect();
    setUpward(Boolean(rect && rect.top > 210 && window.innerHeight - rect.bottom < 240));
    setOpen(true);
  };
  useEffect(() => { if (props.busy) setOpen(false); }, [props.busy]);
  const settingsDisabled = props.busy || props.resettingCooldown || !props.oauth;
  const toggleTitle = t(props.oauth ? props.disabled ? 'common.enable' : 'common.disable' : 'authFiles.fileOnly');
  const CopyIcon = props.copied ? Check : Copy;
  const items: DropdownMenuItem[] = [
    { key: 'models', label: t('authFiles.action.models'), icon: <List size={14} aria-hidden="true" />, disabled: props.busy || !props.hasProvider, onSelect: props.onModels },
    { key: 'exclusions', label: t('authFiles.models.excludeButton'), icon: <SlidersHorizontal size={14} aria-hidden="true" />, disabled: settingsDisabled, onSelect: props.onExclusions },
    { key: 'copy', label: t('authFiles.copyName'), icon: <CopyIcon size={14} aria-hidden="true" />, disabled: props.busy, onSelect: props.onCopy },
    { key: 'delete', label: t('common.delete'), icon: <Trash2 size={14} aria-hidden="true" />, tone: 'danger', className: 'auth-card-menu-delete', disabled: props.busy || props.resettingCooldown || props.runtimeOnly, onSelect: props.onDelete },
  ];
  return <footer className="auth-card-actions auth-list-cell" data-label={t('authFiles.list.actions')}>
    <div className="auth-list-icon-actions">
      <button type="button" className="secondary-button small-button auth-action-refresh" onClick={props.onRefresh}
        disabled={props.busy || props.disabled || !props.canRefresh || props.refreshing} aria-label={t('authFiles.quota.refresh')} title={t('authFiles.quota.refresh')}>
        <RefreshCw size={14} className={props.refreshing ? 'spin' : ''} aria-hidden="true" />
      </button>
      <button type="button" className="secondary-button small-button auth-action-settings" aria-label={t('authFiles.action.settings')} onClick={props.onSettings} disabled={settingsDisabled}
        title={t(props.oauth ? 'authFiles.settings.title' : 'authFiles.fileOnly')}><Settings2 size={14} aria-hidden="true" /><span>{t('authFiles.action.settings')}</span></button>
      <button type="button" className="secondary-button small-button auth-list-details-button" onClick={props.onDetails}
        aria-expanded={props.expanded} aria-controls={props.detailsId}>{t(props.expanded ? 'authFiles.list.collapse' : 'authFiles.list.details')}</button>
      <div className="auth-card-more" ref={wrap}>
        <button ref={trigger} type="button" className="secondary-button small-button auth-card-more-trigger" disabled={props.busy}
          aria-haspopup="menu" aria-expanded={open} aria-controls={open ? id : undefined} onClick={() => open ? close() : show()}
          onKeyDown={event => {
            if (event.key === 'ArrowDown' || event.key === 'ArrowUp') { event.preventDefault(); show(event.key === 'ArrowUp'); }
          }}><Ellipsis size={14} aria-hidden="true" />{t('authFiles.action.more')}</button>
        <DropdownMenu
          open={open}
          onClose={close}
          triggerRef={trigger}
          containerRef={wrap}
          id={id}
          ariaLabel={t('authFiles.action.more')}
          className="auth-card-action-menu surface-panel"
          itemClassName="auth-card-menu-item"
          upward={upward}
          focusLast={focusLast.current}
          items={items}
        />
      </div>
    </div>
    <div className="auth-list-main-actions">
      <Switch size="sm" checked={!props.disabled} onChange={props.onToggle} disabled={settingsDisabled}
        aria-label={`${toggleTitle} ${props.identity}`} title={toggleTitle} />
    </div>
  </footer>;
}
