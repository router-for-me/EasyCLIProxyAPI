import { useEffect, useId, useMemo, useRef, useState, type KeyboardEvent as ReactKeyboardEvent } from 'react';
import {
  CornerDownLeft, Eye, EyeOff, Lock, Play, Puzzle, RotateCw, ServerCog, Settings, Sprout, Square, type LucideIcon,
} from 'lucide-react';
import { Badge } from './Badge';
import { Dialog } from './Dialog';
import { SearchInput } from './SearchInput';
import { useI18n } from '../i18n';
import type { MessageKey } from '../i18n/resources';
import { templateText } from '../i18n/templateConfig';
import { settingsCategories, type SettingsCategory } from '../services/settingsNavigation';
import type { PluginNavEntry } from '../services/pluginNavigation';
import './CommandPalette.css';

export interface CommandPalettePageEntry {
  id: string;
  label: string;
  hubLabel?: string;
  icon: LucideIcon;
  locked: boolean;
  active: boolean;
  keywords?: string;
}

export interface CommandPaletteProps {
  open: boolean;
  onClose: () => void;
  pages: CommandPalettePageEntry[];
  pluginEntries: PluginNavEntry[];
  activeRoute: string;
  coreReady: boolean;
  coreRunning: boolean;
  coreBusy: boolean;
  remoteActive: boolean;
  privacyEnabled: boolean;
  onSelectRoute: (route: string) => void;
  onOpenSettingsCategory: (category: SettingsCategory) => void;
  onStartCore: () => void;
  onRestartCore: () => void;
  onStopCore: () => void;
  onTogglePrivacy: () => void;
  onOpenTargetModal?: () => void;
}

type CommandGroup = 'pages' | 'plugins' | 'settings' | 'actions';
interface CommandItem {
  id: string; group: CommandGroup; title: string; subtitle?: string; keywords: string;
  icon: LucideIcon; disabled?: boolean; locked?: boolean; current?: boolean; run: () => void;
}

const GROUP_LABEL_KEYS: Record<CommandGroup, MessageKey> = {
  pages: 'ui.palette.groupPages',
  plugins: 'ui.palette.groupPlugins',
  settings: 'ui.palette.groupSettings',
  actions: 'ui.palette.groupActions',
};

export function CommandPalette({
  open, onClose, pages, pluginEntries, activeRoute, coreReady, coreRunning, coreBusy,
  remoteActive, privacyEnabled, onSelectRoute, onOpenSettingsCategory, onStartCore,
  onRestartCore, onStopCore, onTogglePrivacy, onOpenTargetModal,
}: CommandPaletteProps) {
  const { t, locale } = useI18n();
  const listboxId = useId();
  const inputRef = useRef<HTMLInputElement>(null);
  const listRef = useRef<HTMLDivElement>(null);
  const [query, setQuery] = useState('');
  const [activeIndex, setActiveIndex] = useState(0);

  useEffect(() => {
    if (!open) return;
    setQuery('');
    setActiveIndex(0);
  }, [open]);

  const allItems = useMemo<CommandItem[]>(() => {
    const configLabel = pages.find((e) => e.id === 'config')?.label ?? '';
    const act = (id: string, title: string, extra: string, icon: LucideIcon, run: () => void, disabled?: boolean): CommandItem => ({
      id, group: 'actions', title, keywords: `${title} ${extra}`.toLowerCase(), icon, disabled, run,
    });
    return [
      ...pages.map((p): CommandItem => ({
        id: `page-${p.id}`, group: 'pages', title: p.label,
        subtitle: p.hubLabel && p.hubLabel !== p.label ? p.hubLabel : undefined,
        keywords: [p.label, p.hubLabel ?? '', p.id, p.keywords ?? ''].join(' ').toLowerCase(),
        icon: p.icon, disabled: p.locked, locked: p.locked, current: p.active, run: () => onSelectRoute(p.id),
      })),
      ...pluginEntries.map((p): CommandItem => ({
        id: `plugin-${p.route}`, group: 'plugins', title: p.label, subtitle: p.pluginID,
        keywords: [p.label, p.pluginID, p.route, 'plugin'].join(' ').toLowerCase(),
        icon: Puzzle, disabled: !coreReady, locked: !coreReady, current: activeRoute === p.route, run: () => onSelectRoute(p.route),
      })),
      ...settingsCategories.map((c): CommandItem => {
        const label = templateText(c.title, locale);
        return {
          id: `setting-${c.id}`, group: 'settings', title: label, subtitle: configLabel,
          keywords: [label, configLabel, c.id, templateText(c.title, 'en'), templateText(c.title, 'zh-CN')].join(' ').toLowerCase(),
          icon: Settings, run: () => onOpenSettingsCategory(c.id),
        };
      }),
      ...(!remoteActive
        ? (!coreRunning
          ? [act('action-start-core', t('ui.palette.actionStartCore'), 'start core run launch 启动 内核', Play, onStartCore, coreBusy)]
          : [
              act('action-restart-core', t('ui.palette.actionRestartCore'), 'restart core reload 重启 内核', RotateCw, onRestartCore, coreBusy),
              act('action-stop-core', t('ui.palette.actionStopCore'), 'stop core halt 停止 内核', Square, onStopCore, coreBusy),
            ])
        : []),
      ...(onOpenTargetModal ? [act('action-switch-target', t('ui.palette.actionSwitchTarget'), 'remote local endpoint instance 远端 本地 实例', ServerCog, onOpenTargetModal)] : []),
      act('action-toggle-privacy', t(privacyEnabled ? 'privacy.toggleShow' : 'privacy.toggleHide'),
        `${t('privacy.toggleShow')} ${t('privacy.toggleHide')} privacy mask hide 隐私 打码`, privacyEnabled ? Eye : EyeOff, onTogglePrivacy),
      act('action-easy-mode', t('ui.palette.actionEasyMode'), `${t('app.nav.easy')} easy wizard onboarding 新手 向导`, Sprout, () => onSelectRoute('easy')),
    ];
  }, [
    activeRoute, coreBusy, coreReady, coreRunning, locale, onOpenSettingsCategory, onOpenTargetModal,
    onRestartCore, onSelectRoute, onStartCore, onStopCore, onTogglePrivacy, pages, pluginEntries,
    privacyEnabled, remoteActive, t,
  ]);

  const filteredItems = useMemo(() => {
    const tokens = query.trim().toLowerCase().split(/\s+/).filter(Boolean);
    return tokens.length === 0 ? allItems : allItems.filter((item) => tokens.every((tok) => item.keywords.includes(tok)));
  }, [allItems, query]);

  const safeActiveIndex = filteredItems.length === 0 ? -1 : Math.min(Math.max(activeIndex, 0), filteredItems.length - 1);
  const activeItem = safeActiveIndex >= 0 ? filteredItems[safeActiveIndex] : null;

  useEffect(() => {
    if (open && activeItem && listRef.current) {
      document.getElementById(`${listboxId}-${activeItem.id}`)?.scrollIntoView({ block: 'nearest' });
    }
  }, [activeItem, listboxId, open]);

  if (!open) return null;

  const triggerItem = (item: CommandItem) => {
    if (item.disabled) return;
    onClose();
    item.run();
  };

  const handleKeyDown = (event: ReactKeyboardEvent<HTMLInputElement>) => {
    if (event.nativeEvent.isComposing || event.keyCode === 229) return;
    const len = filteredItems.length;
    if (event.key === 'Enter' && activeItem) { event.preventDefault(); triggerItem(activeItem); return; }
    const next = event.key === 'ArrowDown' ? (safeActiveIndex + 1) % len
      : event.key === 'ArrowUp' ? (safeActiveIndex - 1 + len) % len
      : event.key === 'Home' ? 0
      : event.key === 'End' ? len - 1
      : -1;
    if (next >= 0 && len > 0) { event.preventDefault(); setActiveIndex(next); }
  };

  let previousGroup: CommandGroup | null = null;
  return (
    <Dialog className="config-dialog command-palette-dialog" backdropClassName="command-palette-backdrop"
      label={t('ui.palette.title')} onClose={onClose} dismissOnBackdrop initialFocusRef={inputRef}>
      <div className="command-palette-header">
        <SearchInput
          ref={inputRef} containerClassName="command-palette-search" role="combobox" aria-expanded="true"
          aria-controls={listboxId} aria-activedescendant={activeItem ? `${listboxId}-${activeItem.id}` : undefined}
          aria-autocomplete="list" aria-label={t('ui.palette.title')} placeholder={t('ui.palette.placeholder')}
          clearLabel={t('common.clear')} value={query}
          onChange={(value) => { setQuery(value); setActiveIndex(0); }} onClear={() => setActiveIndex(0)} onKeyDown={handleKeyDown}
        />
      </div>
      {filteredItems.length > 0 ? (
        <div id={listboxId} ref={listRef} className="command-palette-list" role="listbox" aria-label={t('ui.palette.title')}>
          {filteredItems.map((item, index) => {
            const Icon = item.icon;
            const showGroupHeader = item.group !== previousGroup;
            previousGroup = item.group;
            return (
              <div key={item.id} role="presentation">
                {showGroupHeader ? <div className="command-palette-group-label" aria-hidden="true">{t(GROUP_LABEL_KEYS[item.group])}</div> : null}
                <div
                  id={`${listboxId}-${item.id}`} role="option" tabIndex={-1} aria-selected={index === safeActiveIndex}
                  aria-disabled={item.disabled || undefined}
                  className={['command-palette-item', index === safeActiveIndex ? 'is-active' : '', item.disabled ? 'is-disabled' : ''].filter(Boolean).join(' ')}
                  onMouseEnter={() => setActiveIndex(index)} onClick={() => triggerItem(item)}
                >
                  <Icon size={16} strokeWidth={1.8} aria-hidden="true" />
                  <span className="command-palette-item-copy">
                    <span className="command-palette-item-title">{item.title}</span>
                    {item.subtitle ? <span className="command-palette-item-subtitle">{item.subtitle}</span> : null}
                  </span>
                  {item.locked ? (
                    <Badge size="sm" className="command-palette-badge" icon={<Lock size={11} strokeWidth={1.8} aria-hidden="true" />}>
                      <span>{t('ui.palette.lockedBadge')}</span>
                    </Badge>
                  ) : item.current ? (
                    <Badge tone="accent" size="sm" className="command-palette-badge is-current">
                      <span>{t('ui.palette.currentBadge')}</span>
                    </Badge>
                  ) : (
                    <CornerDownLeft size={14} className="command-palette-item-enter" aria-hidden="true" />
                  )}
                </div>
              </div>
            );
          })}
        </div>
      ) : (
        <div className="command-palette-empty" role="status">{t('ui.palette.empty')}</div>
      )}
      <footer className="command-palette-footer" aria-hidden="true">
        <span>{t('ui.palette.hintNavigate')}</span>
        <span>{t('ui.palette.hintOpen')}</span>
        <span>{t('ui.palette.hintClose')}</span>
      </footer>
    </Dialog>
  );
}
