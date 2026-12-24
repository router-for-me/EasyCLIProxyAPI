import { Fragment, useCallback, useEffect, useId, useLayoutEffect, useRef, useState, type AriaAttributes, type KeyboardEvent } from 'react';
import { createPortal } from 'react-dom';
import { Check, ChevronDown } from 'lucide-react';
import { getCurrentLocale, translate } from '../i18n';
import { registerOverlay } from './overlayStack';
import './SelectMenu.css';

export type SelectMenuOption = { value: string; label: string; group?: string; disabled?: boolean };
type MenuLayout = { top: number; left: number; width: number; height: number };

const measureMenu = (menu: HTMLDivElement) => {
  if (menu.hasAttribute('data-measuring')) {
    const rect = menu.getBoundingClientRect();
    return { width: Math.ceil(rect.width), height: Math.ceil(rect.height) };
  }
  const list = menu.querySelector<HTMLDivElement>('.select-menu-list');
  const [scrollTop, scrollLeft] = [list?.scrollTop ?? 0, list?.scrollLeft ?? 0];
  const menuStyle = menu.getAttribute('style');
  menu.setAttribute('data-measuring', '');
  Object.assign(menu.style, { width: 'max-content', maxWidth: 'none', height: 'auto', maxHeight: 'none', visibility: 'hidden' });
  const rect = menu.getBoundingClientRect();
  if (menuStyle === null) menu.removeAttribute('style'); else menu.setAttribute('style', menuStyle);
  menu.removeAttribute('data-measuring');
  if (list) { list.scrollTop = scrollTop; list.scrollLeft = scrollLeft; }
  return { width: Math.ceil(rect.width), height: Math.ceil(rect.height) };
};

const findEnabledIndex = (options: readonly SelectMenuOption[], reverse = false): number => {
  if (!reverse) return options.findIndex((o) => !o.disabled);
  for (let i = options.length - 1; i >= 0; i -= 1) if (!options[i]?.disabled) return i;
  return -1;
};

export function SelectMenu({
  value, options, onChange, id, ariaLabel, ariaLabelledBy, ariaDescribedBy, ariaInvalid,
  disabled = false, inheritDocumentTheme = false, className, placeholder, emptyText, maxDropdownHeight = 280,
}: {
  value: string;
  options: readonly SelectMenuOption[];
  onChange: (value: string) => void;
  id?: string;
  ariaLabel?: string;
  ariaLabelledBy?: string;
  ariaDescribedBy?: string;
  ariaInvalid?: AriaAttributes['aria-invalid'];
  disabled?: boolean;
  /** Use the portal's inherited theme when the trigger has no scoped theme overrides. */
  inheritDocumentTheme?: boolean;
  className?: string;
  placeholder?: string;
  emptyText?: string;
  maxDropdownHeight?: number;
}) {
  const [open, setOpen] = useState(false);
  const [activeIndex, setActiveIndex] = useState(-1);
  const previousMenu = useRef<{ options: readonly SelectMenuOption[]; value: string } | null>(null);
  const [layout, setLayout] = useState<MenuLayout | null>(null);
  const rootRef = useRef<HTMLDivElement>(null);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const themeScopeRef = useRef<HTMLDivElement>(null);
  const menuRef = useRef<HTMLDivElement>(null);
  const measuredRef = useRef<{ width: number; height: number } | null>(null);
  const typeaheadRef = useRef({ buffer: '', timer: 0 });
  const listboxId = useId();
  const selected = options.find((o) => o.value === value) ?? (placeholder ? undefined : options[0]);
  const triggerLabel = selected?.label ?? placeholder ?? '';
  const isPlaceholder = !selected && Boolean(placeholder);
  const resolvedEmptyText = emptyText ?? translate(getCurrentLocale(), 'ui.select.empty');

  const syncThemeTokens = useCallback(() => {
    const [root, themeScope] = [rootRef.current, themeScopeRef.current];
    if (!root || !themeScope) return;
    if (inheritDocumentTheme) {
      if (themeScope.style.length) themeScope.removeAttribute('style');
      return;
    }
    // Snapshot the live computed style before any portal writes to avoid repeated style recalculation.
    const style = getComputedStyle(root);
    const tokens: [string, string][] = [];
    for (const name of style) if (name.startsWith('--')) tokens.push([name, style.getPropertyValue(name)]);
    themeScope.style.cssText = '';
    for (const [name, value] of tokens) themeScope.style.setProperty(name, value);
  }, [inheritDocumentTheme]);

  const updateLayout = useCallback((remeasure = true) => {
    const root = rootRef.current;
    if (!root) return;
    const rect = root.getBoundingClientRect();
    const edgeGap = 12;
    const triggerGap = 6;
    if (remeasure || !measuredRef.current) {
      const measured = menuRef.current ? measureMenu(menuRef.current) : null;
      if (measured && measured.width > 0 && measured.height > 0) measuredRef.current = measured;
    }
    const measured = measuredRef.current;
    const contentWidth = Math.max(rect.width, measured?.width ?? 0);
    const contentHeight = Math.min(measured && measured.height > 0 ? measured.height : Math.max(options.length, 1) * 36 + 12, maxDropdownHeight);
    const spaceBelow = Math.max(0, window.innerHeight - edgeGap - rect.bottom - triggerGap);
    const spaceAbove = Math.max(0, rect.top - triggerGap - edgeGap);
    const placeAbove = spaceBelow < contentHeight && spaceAbove > spaceBelow;
    const width = Math.min(Math.max(edgeGap, window.innerWidth - edgeGap * 2), Math.max(rect.width, Math.min(360, contentWidth)));
    const height = Math.max(36, Math.min(contentHeight, placeAbove ? spaceAbove : spaceBelow));
    const left = Math.min(Math.max(edgeGap, rect.left), Math.max(edgeGap, window.innerWidth - edgeGap - width));
    const desiredTop = placeAbove ? rect.top - triggerGap - height : rect.bottom + triggerGap;
    const top = Math.min(Math.max(edgeGap, desiredTop), Math.max(edgeGap, window.innerHeight - edgeGap - height));
    setLayout((prev) => (prev && prev.top === top && prev.left === left && prev.width === width && prev.height === height ? prev : { top, left, width, height }));
  }, [options.length, maxDropdownHeight]);

  useLayoutEffect(() => {
    if (!open) { setLayout(null); measuredRef.current = null; return undefined; }
    syncThemeTokens();
    updateLayout(true);
    let scrollFrame = 0;
    const handleScroll = (event: Event) => {
      if ((event.target instanceof Node && menuRef.current?.contains(event.target)) || scrollFrame) return;
      scrollFrame = window.requestAnimationFrame(() => { scrollFrame = 0; updateLayout(false); });
    };
    const handleResize = () => updateLayout(true);
    const themeObserver = new MutationObserver(() => { syncThemeTokens(); updateLayout(true); });
    themeObserver.observe(document.documentElement, { attributes: true, attributeFilter: ['style', 'data-theme', 'data-theme-id'] });
    window.addEventListener('resize', handleResize);
    window.addEventListener('scroll', handleScroll, true);
    return () => {
      if (scrollFrame) window.cancelAnimationFrame(scrollFrame);
      themeObserver.disconnect();
      window.removeEventListener('resize', handleResize);
      window.removeEventListener('scroll', handleScroll, true);
    };
  }, [open, syncThemeTokens, updateLayout]);

  useEffect(() => {
    if (!open) return undefined;
    const unregisterOverlay = registerOverlay({
      kind: 'listbox',
      element: () => menuRef.current,
      onEscape: () => { setOpen(false); triggerRef.current?.focus(); },
    });
    const close = (event: Event) => {
      const target = event.target as Node;
      if (!rootRef.current?.contains(target) && !menuRef.current?.contains(target)) setOpen(false);
    };
    document.addEventListener('mousedown', close);
    document.addEventListener('focusin', close);
    return () => {
      unregisterOverlay();
      document.removeEventListener('mousedown', close);
      document.removeEventListener('focusin', close);
    };
  }, [open]);

  useEffect(() => () => { if (typeaheadRef.current.timer) window.clearTimeout(typeaheadRef.current.timer); }, []);

  useEffect(() => {
    const previous = previousMenu.current;
    previousMenu.current = open ? { options, value } : null;
    if (!open) return;
    setActiveIndex((cur) => {
      const target = previous?.value === value ? previous.options[cur]?.value ?? value : value;
      const option = options[cur];
      if (option && option.value === target && !option.disabled) return cur;
      const idx = options.findIndex((c) => c.value === target && !c.disabled);
      return idx >= 0 ? idx : findEnabledIndex(options);
    });
  }, [open, options, value]);

  useEffect(() => {
    if (open && activeIndex >= 0) {
      menuRef.current?.querySelector<HTMLElement>(`#${CSS.escape(`${listboxId}-option-${activeIndex}`)}`)?.scrollIntoView({ block: 'nearest' });
    }
  }, [open, activeIndex, listboxId]);

  const choose = (next: string) => {
    if (options.find((o) => o.value === next)?.disabled) return;
    onChange(next);
    setOpen(false);
    triggerRef.current?.focus();
  };

  const moveActive = (offset: number) => {
    if (!options.length) return;
    let next = activeIndex < 0 ? (offset > 0 ? -1 : 0) : activeIndex;
    for (let step = 0; step < options.length; step += 1) {
      next = (next + offset + options.length) % options.length;
      if (!options[next]?.disabled) { setActiveIndex(next); return; }
    }
  };

  const handleTypeahead = (char: string) => {
    if (!options.length) return;
    if (typeaheadRef.current.timer) window.clearTimeout(typeaheadRef.current.timer);
    typeaheadRef.current.buffer = (typeaheadRef.current.buffer + char).toLocaleLowerCase();
    typeaheadRef.current.timer = window.setTimeout(() => { typeaheadRef.current.buffer = ''; typeaheadRef.current.timer = 0; }, 500);
    const query = typeaheadRef.current.buffer;
    const start = activeIndex >= 0 ? (activeIndex + (query.length === 1 ? 1 : 0)) % options.length : 0;
    for (let step = 0; step < options.length; step += 1) {
      const idx = (start + step) % options.length;
      if (!options[idx]?.disabled && options[idx].label.toLocaleLowerCase().startsWith(query)) { setActiveIndex(idx); return; }
    }
  };

  const handleKeyDown = (event: KeyboardEvent<HTMLButtonElement>) => {
    if (!open) {
      if (['ArrowDown', 'ArrowUp', 'Enter', ' '].includes(event.key)) { event.preventDefault(); setOpen(true); }
      return;
    }
    if (event.key === 'Tab') { setOpen(false); return; }
    if (event.key === 'ArrowDown' || event.key === 'ArrowUp') { event.preventDefault(); moveActive(event.key === 'ArrowDown' ? 1 : -1); }
    else if (event.key === 'Home' || event.key === 'End') { event.preventDefault(); const idx = findEnabledIndex(options, event.key === 'End'); if (idx >= 0) setActiveIndex(idx); }
    else if ((event.key === 'Enter' || event.key === ' ') && activeIndex >= 0 && options[activeIndex] && !options[activeIndex].disabled) { event.preventDefault(); choose(options[activeIndex].value); }
    else if (event.key === 'Escape') { event.preventDefault(); event.stopPropagation(); setOpen(false); }
    else if (event.key.length === 1 && !event.ctrlKey && !event.metaKey && !event.altKey) handleTypeahead(event.key);
  };

  const activeOptionId = open && activeIndex >= 0 && options[activeIndex] ? `${listboxId}-option-${activeIndex}` : undefined;

  return (
    <div className={`select-menu ${open ? 'open' : ''}${className ? ` ${className}` : ''}`} ref={rootRef}>
      <button ref={triggerRef} id={id} type="button" className="select-menu-trigger" role="combobox"
        aria-label={ariaLabel} aria-labelledby={ariaLabelledBy} aria-describedby={ariaDescribedBy} aria-invalid={ariaInvalid}
        aria-haspopup="listbox" aria-expanded={open} aria-controls={open ? listboxId : undefined} aria-activedescendant={activeOptionId}
        disabled={disabled} onClick={() => setOpen((c) => !c)} onKeyDown={handleKeyDown}>
        <strong className={isPlaceholder ? 'is-placeholder' : undefined} title={triggerLabel || undefined}>{triggerLabel}</strong>
        <ChevronDown size={16} aria-hidden />
      </button>
      {open ? createPortal(
        <div className="select-menu-theme-scope" ref={themeScopeRef}>
          <div ref={menuRef} className={`select-menu-dropdown${className ? ` ${className}-dropdown` : ''}`} data-theme-surface="overlay"
            data-measuring={layout ? undefined : ''}
            style={layout ? { top: layout.top, left: layout.left, width: layout.width, height: layout.height } : { top: 0, left: 0, maxWidth: 'none', visibility: 'hidden' }}>
            <div className="select-menu-list" id={listboxId} role="listbox" aria-label={ariaLabel} aria-labelledby={ariaLabelledBy}>
              {!options.length ? (
                <div className="select-menu-no-options" role="presentation">{resolvedEmptyText}</div>
              ) : options.map((option, index) => {
                const isSelected = option.value === value;
                return (
                  <Fragment key={`${option.group ?? ''}\0${option.value}\0${index}`}>
                    {option.group && option.group !== options[index - 1]?.group ? <div className="select-menu-group-label" role="presentation">{option.group}</div> : null}
                    <button type="button" role="option" tabIndex={-1} id={`${listboxId}-option-${index}`}
                      aria-selected={isSelected} aria-disabled={option.disabled} disabled={option.disabled}
                      aria-label={option.group ? `${option.group}: ${option.label}` : undefined}
                      className={`select-menu-option${isSelected ? ' selected' : ''}${index === activeIndex ? ' active' : ''}${option.disabled ? ' disabled' : ''}`}
                      onMouseDown={(e) => e.preventDefault()} onMouseEnter={() => !option.disabled && setActiveIndex(index)} onClick={() => !option.disabled && choose(option.value)}>
                      <span title={option.label}>{option.label}</span>
                      {isSelected ? <Check size={15} aria-hidden /> : null}
                    </button>
                  </Fragment>
                );
              })}
            </div>
          </div>
        </div>,
        document.body,
      ) : null}
    </div>
  );
}
