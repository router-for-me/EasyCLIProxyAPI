import { List, RefreshCw, Settings2, Trash2 } from 'lucide-react';
import { useI18n } from '../i18n';
import { Switch } from './Switch';

export type CredentialCardActionsProps = {
  identity: string; disabled: boolean; busy: boolean; resettingCooldown: boolean;
  oauth: boolean; runtimeOnly: boolean; hasProvider: boolean; canRefresh: boolean;
  refreshing: boolean; expanded: boolean; detailsId: string;
  onRefresh: () => void; onSettings: () => void; onModels: () => void;
  onDelete: () => void; onToggle: () => void; onDetails: () => void;
};

export function CredentialCardActions(props: CredentialCardActionsProps) {
  const { t } = useI18n();
  const settingsDisabled = props.busy || props.resettingCooldown || !props.oauth;
  const modelsDisabled = props.busy || (!props.hasProvider && !props.oauth);
  const deleteDisabled = props.busy || props.resettingCooldown || props.runtimeOnly;
  const toggleTitle = t(props.oauth ? props.disabled ? 'common.enable' : 'common.disable' : 'authFiles.fileOnly');

  return <footer className="auth-card-actions auth-list-cell" data-label={t('authFiles.list.actions')}>
    <div className="auth-list-icon-actions">
      <button type="button" className="secondary-button small-button auth-action-refresh" onClick={props.onRefresh}
        disabled={props.busy || props.disabled || !props.canRefresh || props.refreshing} aria-label={t('authFiles.quota.refresh')} title={t('authFiles.quota.refresh')}>
        <RefreshCw size={14} className={props.refreshing ? 'spin' : ''} aria-hidden="true" />
      </button>
      <button type="button" className="secondary-button small-button auth-action-settings" aria-label={t('authFiles.action.settings')} onClick={props.onSettings} disabled={settingsDisabled}
        title={t(props.oauth ? 'authFiles.settings.title' : 'authFiles.fileOnly')}><Settings2 size={14} aria-hidden="true" /><span>{t('authFiles.action.settings')}</span></button>
      <button type="button" className="secondary-button small-button auth-action-models" aria-label={t('authFiles.action.models')} onClick={props.onModels} disabled={modelsDisabled}
        title={t('authFiles.action.models')}><List size={14} aria-hidden="true" /><span>{t('authFiles.action.models')}</span></button>
      <button type="button" className="secondary-button small-button auth-list-details-button" onClick={props.onDetails}
        aria-expanded={props.expanded} aria-controls={props.detailsId}>{t(props.expanded ? 'authFiles.list.collapse' : 'authFiles.list.details')}</button>
      <button type="button" className="secondary-button small-button auth-action-delete" aria-label={t('common.delete')} onClick={props.onDelete} disabled={deleteDisabled}
        title={t('common.delete')}><Trash2 size={14} aria-hidden="true" /><span>{t('common.delete')}</span></button>
    </div>
    <div className="auth-list-main-actions">
      <Switch size="sm" checked={!props.disabled} onChange={props.onToggle} disabled={settingsDisabled}
        aria-label={`${toggleTitle} ${props.identity}`} title={toggleTitle} />
    </div>
  </footer>;
}
