import { useId, useRef, useState } from 'react';
import { ChevronDown, Link2, Monitor, Server, Undo2 } from 'lucide-react';
import { useI18n } from '../i18n';
import { DropdownMenu, type DropdownMenuItem } from './DropdownMenu';
import './CpaTargetSwitcher.css';

type Props = { disabled?: boolean; endpoints?: string[]; onPick?: (endpoint: string) => void } & (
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
  ];

  return (
    <div className="cpa-target-switcher" ref={root}>
      <button className="cpa-target-trigger" type="button" ref={trigger} title={endpoint ?? mode}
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
        <Icon size={15} aria-hidden="true" />
        <span className="cpa-target-trigger-text">{host ? <><strong>{host}</strong><small>{mode}</small></> : mode}</span>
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
