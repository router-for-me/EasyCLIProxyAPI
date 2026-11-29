import { useEffect, useId, useMemo, useRef, useState, type KeyboardEvent as ReactKeyboardEvent } from 'react';
import {
  CornerDownLeft,
  Eye,
  EyeOff,
  Lock,
  Play,
  Puzzle,
  RotateCw,
  ServerCog,
  Settings,
  Sprout,
  Square,
  type LucideIcon,
} from 'lucide-react';
import { Badge } from './Badge';
import { Dialog } from './Dialog';
import { SearchInput } from './SearchInput';
import { useI18n } from '../i18n';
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
  id: string;
  group: CommandGroup;
  title: string;
  subtitle?: string;
  keywords: string;
  icon: LucideIcon;
  disabled?: boolean;
  locked?: boolean;
  current?: boolean;
  run: () => void;
}

export function CommandPalette({
  open,
  onClose,
  pages,
  pluginEntries,
  activeRoute,
  coreReady,
  coreRunning,
  coreBusy,
  remoteActive,
  privacyEnabled,
  onSelectRoute,
  onOpenSettingsCategory,
  onStartCore,
  onRestartCore,
  onStopCore,
  onTogglePrivacy,
  onOpenTargetModal,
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
    const items: CommandItem[] = [];

    for (const page of pages) {
      items.push({
        id: `page-${page.id}`,
        group: 'pages',
        title: page.label,
        subtitle: page.hubLabel && page.hubLabel !== page.label ? page.hubLabel : undefined,
        keywords: [page.label, page.hubLabel ?? '', page.id, page.keywords ?? ''].join(' ').toLowerCase(),
        icon: page.icon,
        disabled: page.locked,
        locked: page.locked,
        current: page.active,
        run: () => onSelectRoute(page.id),
      });
    }

    for (const plugin of pluginEntries) {
      items.push({
        id: `plugin-${plugin.route}`,
        group: 'plugins',
        title: plugin.label,
        subtitle: plugin.pluginID,
        keywords: [plugin.label, plugin.pluginID, plugin.route, 'plugin'].join(' ').toLowerCase(),
        icon: Puzzle,
        disabled: !coreReady,
        locked: !coreReady,
        current: activeRoute === plugin.route,
        run: () => onSelectRoute(plugin.route),
      });
    }

    const configPageLabel = pages.find((entry) => entry.id === 'config')?.label ?? '';
    for (const category of settingsCategories) {
      const categoryLabel = templateText(category.title, locale);
      items.push({
        id: `setting-${category.id}`,
        group: 'settings',
        title: categoryLabel,
        subtitle: configPageLabel,
        keywords: [
          categoryLabel,
          configPageLabel,
          category.id,
          templateText(category.title, 'en'),
          templateText(category.title, 'zh-CN'),
        ]
          .join(' ')
          .toLowerCase(),
        icon: Settings,
        run: () => onOpenSettingsCategory(category.id),
      });
    }

    if (!remoteActive) {
      if (!coreRunning) {
        items.push({
          id: 'action-start-core',
          group: 'actions',
          title: t('ui.palette.actionStartCore'),
          keywords: `${t('ui.palette.actionStartCore')} start core run launch 启动 内核`.toLowerCase(),
          icon: Play,
          disabled: coreBusy,
          run: onStartCore,
        });
      } else {
        items.push({
          id: 'action-restart-core',
          group: 'actions',
          title: t('ui.palette.actionRestartCore'),
          keywords: `${t('ui.palette.actionRestartCore')} restart core reload 重启 内核`.toLowerCase(),
          icon: RotateCw,
          disabled: coreBusy,
          run: onRestartCore,
        });
        items.push({
          id: 'action-stop-core',
          group: 'actions',
          title: t('ui.palette.actionStopCore'),
          keywords: `${t('ui.palette.actionStopCore')} stop core halt 停止 内核`.toLowerCase(),
          icon: Square,
          disabled: coreBusy,
          run: onStopCore,
        });
      }
    }

    if (onOpenTargetModal) {
      items.push({
        id: 'action-switch-target',
        group: 'actions',
        title: t('ui.palette.actionSwitchTarget'),
        keywords: `${t('ui.palette.actionSwitchTarget')} remote local endpoint instance 远端 本地 实例`.toLowerCase(),
        icon: ServerCog,
        run: onOpenTargetModal,
      });
    }

    items.push({
      id: 'action-toggle-privacy',
      group: 'actions',
      title: t(privacyEnabled ? 'privacy.toggleShow' : 'privacy.toggleHide'),
      keywords: `${t('privacy.toggleShow')} ${t('privacy.toggleHide')} privacy mask hide 隐私 打码`.toLowerCase(),
      icon: privacyEnabled ? Eye : EyeOff,
      run: onTogglePrivacy,
    });

    items.push({
      id: 'action-easy-mode',
      group: 'actions',
      title: t('ui.palette.actionEasyMode'),
      keywords: `${t('ui.palette.actionEasyMode')} ${t('app.nav.easy')} easy wizard onboarding 新手 向导`.toLowerCase(),
      icon: Sprout,
      run: () => onSelectRoute('easy'),
    });

    return items;
  }, [
    activeRoute,
    coreBusy,
    coreReady,
    coreRunning,
    locale,
    onOpenSettingsCategory,
    onOpenTargetModal,
    onRestartCore,
    onSelectRoute,
    onStartCore,
    onStopCore,
    onTogglePrivacy,
    pages,
    pluginEntries,
    privacyEnabled,
    remoteActive,
    t,
  ]);

  const filteredItems = useMemo(() => {
    const tokens = query
      .trim()
      .toLowerCase()
      .split(/\s+/)
      .filter(Boolean);
    if (tokens.length === 0) return allItems;
    return allItems.filter((item) => tokens.every((token) => item.keywords.includes(token)));
  }, [allItems, query]);

  const safeActiveIndex = filteredItems.length === 0
    ? -1
    : Math.min(Math.max(activeIndex, 0), filteredItems.length - 1);
  const activeItem = safeActiveIndex >= 0 ? filteredItems[safeActiveIndex] : null;

  useEffect(() => {
    if (!open || !activeItem || !listRef.current) return;
    const option = document.getElementById(`${listboxId}-${activeItem.id}`);
    option?.scrollIntoView({ block: 'nearest' });
  }, [activeItem, listboxId, open]);

  if (!open) return null;

  const groupLabels: Record<CommandGroup, string> = {
    pages: t('ui.palette.groupPages'),
    plugins: t('ui.palette.groupPlugins'),
    settings: t('ui.palette.groupSettings'),
    actions: t('ui.palette.groupActions'),
  };

  const triggerItem = (item: CommandItem) => {
    if (item.disabled) return;
    onClose();
    item.run();
  };

  const handleKeyDown = (event: ReactKeyboardEvent<HTMLInputElement>) => {
    if (event.key === 'ArrowDown') {
      event.preventDefault();
      if (filteredItems.length > 0) {
        setActiveIndex((safeActiveIndex + 1) % filteredItems.length);
      }
      return;
    }
    if (event.key === 'ArrowUp') {
      event.preventDefault();
      if (filteredItems.length > 0) {
        setActiveIndex((safeActiveIndex - 1 + filteredItems.length) % filteredItems.length);
      }
      return;
    }
    if (event.key === 'Home') {
      event.preventDefault();
      if (filteredItems.length > 0) setActiveIndex(0);
      return;
    }
    if (event.key === 'End') {
      event.preventDefault();
      if (filteredItems.length > 0) setActiveIndex(filteredItems.length - 1);
      return;
    }
    if (event.key === 'Enter' && activeItem) {
      event.preventDefault();
      triggerItem(activeItem);
    }
  };

  let previousGroup: CommandGroup | null = null;

  return (
    <Dialog
      className="config-dialog command-palette-dialog"
      backdropClassName="command-palette-backdrop"
      label={t('ui.palette.title')}
      onClose={onClose}
      dismissOnBackdrop
      initialFocusRef={inputRef}
    >
      <div className="command-palette-header">
        <SearchInput
          ref={inputRef}
          containerClassName="command-palette-search"
          role="combobox"
          aria-expanded="true"
          aria-controls={listboxId}
          aria-activedescendant={activeItem ? `${listboxId}-${activeItem.id}` : undefined}
          aria-autocomplete="list"
          aria-label={t('ui.palette.title')}
          placeholder={t('ui.palette.placeholder')}
          clearLabel={t('common.clear')}
          value={query}
          onChange={(value) => {
            setQuery(value);
            setActiveIndex(0);
          }}
          onClear={() => setActiveIndex(0)}
          onKeyDown={handleKeyDown}
        />
      </div>

      {filteredItems.length > 0 ? (
        <div
          id={listboxId}
          ref={listRef}
          className="command-palette-list"
          role="listbox"
          aria-label={t('ui.palette.title')}
        >
          {filteredItems.map((item, index) => {
            const Icon = item.icon;
            const showGroupHeader = item.group !== previousGroup;
            previousGroup = item.group;
            return (
              <div key={item.id} role="presentation">
                {showGroupHeader ? (
                  <div className="command-palette-group-label" aria-hidden="true">
                    {groupLabels[item.group]}
                  </div>
                ) : null}
                <div
                  id={`${listboxId}-${item.id}`}
                  role="option"
                  tabIndex={-1}
                  aria-selected={index === safeActiveIndex}
                  aria-disabled={item.disabled || undefined}
                  className={[
                    'command-palette-item',
                    index === safeActiveIndex ? 'is-active' : '',
                    item.disabled ? 'is-disabled' : '',
                  ]
                    .filter(Boolean)
                    .join(' ')}
                  onMouseEnter={() => setActiveIndex(index)}
                  onClick={() => triggerItem(item)}
                >
                  <Icon size={16} strokeWidth={1.8} aria-hidden="true" />
                  <span className="command-palette-item-copy">
                    <span className="command-palette-item-title">{item.title}</span>
                    {item.subtitle ? (
                      <span className="command-palette-item-subtitle">{item.subtitle}</span>
                    ) : null}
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
        <div className="command-palette-empty" role="status">
          {t('ui.palette.empty')}
        </div>
      )}

      <footer className="command-palette-footer" aria-hidden="true">
        <span>{t('ui.palette.hintNavigate')}</span>
        <span>{t('ui.palette.hintOpen')}</span>
        <span>{t('ui.palette.hintClose')}</span>
      </footer>
    </Dialog>
  );
}
