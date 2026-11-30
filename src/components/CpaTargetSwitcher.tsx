import { useId, useRef, useState } from 'react';
import { Activity, ChevronDown, Link2, Monitor, Play, RotateCw, Server, Undo2 } from 'lucide-react';
import { useI18n } from '../i18n';
import { DropdownMenu, type DropdownMenuItem } from './DropdownMenu';
import './CpaTargetSwitcher.css';

export type CpaTargetRuntimeTone = 'running' | 'busy' | 'error' | 'stopped';

type Props = {
  disabled?: boolean;
  endpoints?: string[];
  onPick?: (endpoint: string) => void;
  runtimeTone?: CpaTargetRuntimeTone;
  runtimeBadge?: string;
  runtimeStatusHint?: string;
  onOpenRuntime?: () => void;
  onStartCore?: () => void;
  onRestartCore?: () => void;
} & (
  | { remote?: false; onConnect: () => void }
  | { remote: true; endpoint: string | null; onChangeServer: () => void; onReturnLocal: () => void }
);

export function CpaTargetSwitcher(props: Props) {
  const { t } = useI18n();
  const [open, setOpen] = useState(false);
  const root = useRef<HTMLDivElement>(null);
  const trigger = useRef<HTMLButtonElement>(null);
  const startAtEnd = useRef(false);
  const menuId = useId();
  const mode = t(props.remote ? 'remote.remote' : 'remote.localLabel');
  const endpoint = props.remote ? props.endpoint : null;
  const host = endpoint ? new URL(endpoint).host : undefined;

  const close = (restoreFocus = false) => {
    setOpen(false);
    if (restoreFocus) trigger.current?.focus();
  };

  const Icon = props.remote ? Server : Monitor;
  const items: DropdownMenuItem[] = [
    {
      key: '__current__',
      role: 'menuitemradio',
      checked: true,
      title: endpoint ?? undefined,
      icon: <Icon size={15} aria-hidden="true" />,
      label: <span className="cpa-target-option-text">{host ?? mode}</span>,
      onSelect: () => undefined,
    },
    ...(props.endpoints?.filter(saved => saved !== endpoint).map((saved): DropdownMenuItem => ({
      key: saved,
      role: 'menuitemradio',
      checked: false,
      title: saved,
      icon: <Server size={15} aria-hidden="true" />,
      label: <span className="cpa-target-option-text">{saved.replace(/\/$/, '')}</span>,
      onSelect: () => props.onPick?.(saved),
    })) ?? []),
    ...(props.remote
      ? [
          {
            key: '__change__',
            icon: <Link2 size={15} aria-hidden="true" />,
            label: t('remote.connect'),
            onSelect: props.onChangeServer,
          },
          {
            key: '__local__',
            icon: <Undo2 size={15} aria-hidden="true" />,
            label: t('remote.returnLocal'),
            onSelect: props.onReturnLocal,
          },
        ]
      : [
          {
            key: '__connect__',
            icon: <Link2 size={15} aria-hidden="true" />,
            label: t('remote.connect'),
            onSelect: props.onConnect,
          },
        ]),
    ...(props.onStartCore
      ? [
          {
            key: '__start_core__',
            icon: <Play size={15} aria-hidden="true" />,
            label: t('ui.ux.targetStartCore'),
            onSelect: props.onStartCore,
          },
        ]
      : []),
    ...(props.onRestartCore
      ? [
          {
            key: '__restart_core__',
            icon: <RotateCw size={15} aria-hidden="true" />,
            label: t('ui.ux.targetRestartCore'),
            onSelect: props.onRestartCore,
          },
        ]
      : []),
    ...(props.onOpenRuntime
      ? [
          {
            key: '__open_runtime__',
            icon: <Activity size={15} aria-hidden="true" />,
            label: t('ui.ux.targetOpenRuntime'),
            onSelect: props.onOpenRuntime,
          },
        ]
      : []),
  ];

  const baseTitle = endpoint ?? mode;
  const triggerTitle = props.runtimeStatusHint ? `${baseTitle} · ${props.runtimeStatusHint}` : baseTitle;

  return (
    <div className="cpa-target-switcher" ref={root}>
      <button className="cpa-target-trigger" type="button" ref={trigger} title={triggerTitle}
        aria-label={host ? `${mode}: ${host}` : mode} aria-haspopup="menu" aria-expanded={open}
        aria-controls={open ? menuId : undefined} disabled={props.disabled}
        onClick={() => { startAtEnd.current = false; setOpen(value => !value); }}
        onKeyDown={event => {
          if (!open && (event.key === 'ArrowDown' || event.key === 'ArrowUp')) {
            event.preventDefault();
            event.stopPropagation();
            startAtEnd.current = event.key === 'ArrowUp';
            setOpen(true);
          }
        }}>
        <span className="cpa-target-icon-wrap" aria-hidden="true">
          <Icon size={15} aria-hidden="true" />
          {props.runtimeTone ? <i className={`cpa-target-status-dot ${props.runtimeTone}`} /> : null}
        </span>
        <span className="cpa-target-trigger-text">{host ? <><strong>{host}</strong><small>{mode}</small></> : mode}</span>
        {props.runtimeBadge ? (
          <span className={`cpa-target-runtime-badge ${props.runtimeTone ?? 'stopped'}`} aria-hidden="true">
            {props.runtimeBadge}
          </span>
        ) : null}
        <ChevronDown size={13} aria-hidden="true" />
      </button>
      <DropdownMenu
        open={open}
        onClose={close}
        triggerRef={trigger}
        containerRef={root}
        id={menuId}
        ariaLabel={t('remote.targetMenu')}
        className="cpa-target-menu"
        focusLast={startAtEnd.current}
        items={items}
      />
    </div>
  );
}
