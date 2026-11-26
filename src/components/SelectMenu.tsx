import {
  Fragment,
  useCallback,
  useEffect,
  useId,
  useLayoutEffect,
  useRef,
  useState,
  type AriaAttributes,
  type KeyboardEvent,
} from 'react';
import { createPortal } from 'react-dom';
import { Check, ChevronDown } from 'lucide-react';
import { getCurrentLocale, translate } from '../i18n';
import { registerOverlay } from './overlayStack';
import './SelectMenu.css';

export type SelectMenuOption = {
  value: string;
  label: string;
  group?: string;
  disabled?: boolean;
};

type MenuLayout = {
  top: number;
  left: number;
  width: number;
  height: number;
};

const measureMenu = (menu: HTMLDivElement) => {
  const list = menu.querySelector<HTMLDivElement>('.select-menu-list');
  const scrollTop = list?.scrollTop ?? 0;
  const scrollLeft = list?.scrollLeft ?? 0;
  const menuStyle = menu.getAttribute('style');
  const optionButtons = [...menu.querySelectorAll<HTMLButtonElement>('.select-menu-option')];
  const optionStyles = optionButtons.map((option) => option.getAttribute('style'));
  menu.style.width = 'max-content';
  menu.style.maxWidth = 'none';
  menu.style.height = 'auto';
  menu.style.maxHeight = 'none';
  menu.style.visibility = 'hidden';
  optionButtons.forEach((option) => {
    option.style.width = 'max-content';
    option.style.maxWidth = 'none';
    option.style.gridTemplateColumns = 'max-content 16px';
  });
  const rect = menu.getBoundingClientRect();
  if (menuStyle === null) menu.removeAttribute('style');
  else menu.setAttribute('style', menuStyle);
  optionButtons.forEach((option, index) => {
    const style = optionStyles[index];
    if (style === null) option.removeAttribute('style');
    else option.setAttribute('style', style);
  });
  // Measuring the unconstrained list can clamp its scroll offsets to zero.
  if (list) {
    list.scrollTop = scrollTop;
    list.scrollLeft = scrollLeft;
  }
  return { width: Math.ceil(rect.width), height: Math.ceil(rect.height) };
};

function findFirstEnabledIndex(options: readonly SelectMenuOption[]): number {
  return options.findIndex((option) => !option.disabled);
}

function findLastEnabledIndex(options: readonly SelectMenuOption[]): number {
  for (let index = options.length - 1; index >= 0; index -= 1) {
    if (!options[index]?.disabled) return index;
  }
  return -1;
}

export function SelectMenu({
  value,
  options,
  onChange,
  id,
  ariaLabel,
  ariaLabelledBy,
  ariaDescribedBy,
  ariaInvalid,
  disabled = false,
  className,
  placeholder,
  emptyText,
  maxDropdownHeight = 280,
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
  const typeaheadRef = useRef<{ buffer: string; timer: number }>({ buffer: '', timer: 0 });
  const listboxId = useId();
  const selected = options.find((option) => option.value === value) ?? (placeholder ? undefined : options[0]);
  const triggerLabel = selected?.label ?? placeholder ?? '';
  const isPlaceholder = !selected && Boolean(placeholder);
  const resolvedEmptyText = emptyText ?? translate(getCurrentLocale(), 'ui.select.empty');

  const syncThemeTokens = useCallback(() => {
    const root = rootRef.current;
    const themeScope = themeScopeRef.current;
    if (!root || !themeScope) return;
    // Inherit scoped variables without overriding the overlay's opaque material palette.
    // Replace the snapshot so tokens removed by the next theme cannot linger.
    themeScope.style.cssText = '';
    const style = getComputedStyle(root);
    for (const name of style) {
      if (name.startsWith('--')) themeScope.style.setProperty(name, style.getPropertyValue(name));
    }
  }, []);

  const updateLayout = useCallback((remeasure = true) => {
    const root = rootRef.current;
    const menu = menuRef.current;
    if (!root) return;
    const rect = root.getBoundingClientRect();
    const edgeGap = 12;
    const triggerGap = 6;
    if (remeasure || !measuredRef.current) {
      const measured = menu ? measureMenu(menu) : null;
      if (measured && measured.width > 0 && measured.height > 0) {
        measuredRef.current = measured;
      }
    }
    const measured = measuredRef.current;
    const contentWidth = Math.max(rect.width, measured && measured.width > 0 ? measured.width : 0);
    const measuredHeight = measured && measured.height > 0
      ? measured.height
      : Math.max(options.length, 1) * 36 + 12;
    const contentHeight = Math.min(measuredHeight, maxDropdownHeight);
    const spaceBelow = Math.max(0, window.innerHeight - edgeGap - rect.bottom - triggerGap);
    const spaceAbove = Math.max(0, rect.top - triggerGap - edgeGap);
    const placeAbove = spaceBelow < contentHeight && spaceAbove > spaceBelow;
    const available = placeAbove ? spaceAbove : spaceBelow;
    const maxWidth = Math.max(edgeGap, window.innerWidth - edgeGap * 2);
    const width = Math.min(maxWidth, Math.max(rect.width, Math.min(360, contentWidth)));
    const height = Math.max(36, Math.min(contentHeight, available));
    const maxLeft = Math.max(edgeGap, window.innerWidth - edgeGap - width);
    const left = Math.min(Math.max(edgeGap, rect.left), maxLeft);
    const desiredTop = placeAbove ? rect.top - triggerGap - height : rect.bottom + triggerGap;
    const top = Math.min(Math.max(edgeGap, desiredTop), Math.max(edgeGap, window.innerHeight - edgeGap - height));
    setLayout((prev) =>
      prev && prev.top === top && prev.left === left && prev.width === width && prev.height === height
        ? prev
        : { top, left, width, height },
    );
  }, [options.length, maxDropdownHeight]);

  useLayoutEffect(() => {
    if (!open) {
      setLayout(null);
      measuredRef.current = null;
      return undefined;
    }
    syncThemeTokens();
    updateLayout(true);
    let scrollFrame = 0;
    const handleScroll = (event: Event) => {
      if (event.target instanceof Node && menuRef.current?.contains(event.target)) return;
      if (scrollFrame) return;
      scrollFrame = window.requestAnimationFrame(() => {
        scrollFrame = 0;
        updateLayout(false);
      });
    };
    const handleResize = () => updateLayout(true);
    const themeObserver = new MutationObserver(() => {
      syncThemeTokens();
      updateLayout(true);
    });
    themeObserver.observe(document.documentElement, {
      attributes: true,
      attributeFilter: ['style', 'data-theme', 'data-theme-id'],
    });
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
      onEscape: () => {
        setOpen(false);
        triggerRef.current?.focus();
      },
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

  useEffect(() => {
    return () => {
      if (typeaheadRef.current.timer) window.clearTimeout(typeaheadRef.current.timer);
    };
  }, []);

  useEffect(() => {
    const previous = previousMenu.current;
    previousMenu.current = open ? { options, value } : null;
    if (!open) return;
    setActiveIndex((current) => {
      // Keep the option being browsed across live updates, including insertions and reordering.
      const target = previous?.value === value ? previous.options[current]?.value ?? value : value;
      const option = options[current];
      if (option && option.value === target && !option.disabled) return current;
      const index = options.findIndex((candidate) => candidate.value === target && !candidate.disabled);
      return index >= 0 ? index : findFirstEnabledIndex(options);
    });
  }, [open, options, value]);

  useEffect(() => {
    if (!open || activeIndex < 0) return;
    const option = menuRef.current?.querySelector<HTMLElement>(`#${CSS.escape(`${listboxId}-option-${activeIndex}`)}`);
    option?.scrollIntoView({ block: 'nearest' });
  }, [open, activeIndex, listboxId]);

  const choose = (next: string) => {
    const target = options.find((opt) => opt.value === next);
    if (target?.disabled) return;
    onChange(next);
    setOpen(false);
    triggerRef.current?.focus();
  };

  const moveActive = (offset: number) => {
    if (!options.length) return;
    let nextIndex = activeIndex < 0 ? (offset > 0 ? -1 : 0) : activeIndex;
    for (let step = 0; step < options.length; step += 1) {
      nextIndex = (nextIndex + offset + options.length) % options.length;
      if (!options[nextIndex]?.disabled) {
        setActiveIndex(nextIndex);
        return;
      }
    }
  };

  const handleTypeahead = (char: string) => {
    if (!options.length) return;
    if (typeaheadRef.current.timer) window.clearTimeout(typeaheadRef.current.timer);
    typeaheadRef.current.buffer = (typeaheadRef.current.buffer + char).toLocaleLowerCase();
    typeaheadRef.current.timer = window.setTimeout(() => {
      typeaheadRef.current.buffer = '';
      typeaheadRef.current.timer = 0;
    }, 500);
    const query = typeaheadRef.current.buffer;
    const start = activeIndex >= 0 ? (activeIndex + (query.length === 1 ? 1 : 0)) % options.length : 0;
    for (let step = 0; step < options.length; step += 1) {
      const idx = (start + step) % options.length;
      const opt = options[idx];
      if (!opt?.disabled && opt.label.toLocaleLowerCase().startsWith(query)) {
        setActiveIndex(idx);
        return;
      }
    }
  };

  const handleKeyDown = (event: KeyboardEvent<HTMLButtonElement>) => {
    if (!open && ['ArrowDown', 'ArrowUp', 'Enter', ' '].includes(event.key)) {
      event.preventDefault();
      setOpen(true);
      return;
    }
    if (!open) return;
    if (event.key === 'Tab') {
      setOpen(false);
      return;
    }
    if (event.key === 'ArrowDown') {
      event.preventDefault();
      moveActive(1);
    } else if (event.key === 'ArrowUp') {
      event.preventDefault();
      moveActive(-1);
    } else if (event.key === 'Home') {
      event.preventDefault();
      const first = findFirstEnabledIndex(options);
      if (first >= 0) setActiveIndex(first);
    } else if (event.key === 'End') {
      event.preventDefault();
      const last = findLastEnabledIndex(options);
      if (last >= 0) setActiveIndex(last);
    } else if ((event.key === 'Enter' || event.key === ' ') && activeIndex >= 0 && options[activeIndex] && !options[activeIndex].disabled) {
      event.preventDefault();
      choose(options[activeIndex].value);
    } else if (event.key === 'Escape') {
      event.preventDefault();
      event.stopPropagation();
      setOpen(false);
    } else if (event.key.length === 1 && !event.ctrlKey && !event.metaKey && !event.altKey) {
      handleTypeahead(event.key);
    }
  };

  const activeOptionId = open && activeIndex >= 0 && options[activeIndex]
    ? `${listboxId}-option-${activeIndex}`
    : undefined;

  return (
    <div className={`select-menu ${open ? 'open' : ''}${className ? ` ${className}` : ''}`} ref={rootRef}>
      <button
        ref={triggerRef}
        id={id}
        type="button"
        className="select-menu-trigger"
        role="combobox"
        aria-label={ariaLabel}
        aria-labelledby={ariaLabelledBy}
        aria-describedby={ariaDescribedBy}
        aria-invalid={ariaInvalid}
        aria-haspopup="listbox"
        aria-expanded={open}
        aria-controls={open ? listboxId : undefined}
        aria-activedescendant={activeOptionId}
        disabled={disabled}
        onClick={() => setOpen((current) => !current)}
        onKeyDown={handleKeyDown}
      >
        <strong className={isPlaceholder ? 'is-placeholder' : undefined} title={triggerLabel || undefined}>{triggerLabel}</strong>
        <ChevronDown size={16} aria-hidden />
      </button>
      {open ? createPortal(
        <div className="select-menu-theme-scope" ref={themeScopeRef}>
          <div
            ref={menuRef}
            className={`select-menu-dropdown${className ? ` ${className}-dropdown` : ''}`}
            data-theme-surface="overlay"
            style={layout
              ? { top: layout.top, left: layout.left, width: layout.width, height: layout.height }
              : { top: 0, left: 0, width: 0, height: 0, visibility: 'hidden' }}
          >
            <div className="select-menu-list" id={listboxId} role="listbox" aria-label={ariaLabel} aria-labelledby={ariaLabelledBy}>
              {options.length === 0 ? (
                <div className="select-menu-no-options" role="presentation">{resolvedEmptyText}</div>
              ) : options.map((option, index) => {
                const isSelected = option.value === value;
                return (
                  <Fragment key={`${option.group ?? ''}\0${option.value}\0${index}`}>
                    {option.group && option.group !== options[index - 1]?.group ? (
                      <div className="select-menu-group-label" role="presentation">{option.group}</div>
                    ) : null}
                    <button
                      type="button"
                      role="option"
                      tabIndex={-1}
                      id={`${listboxId}-option-${index}`}
                      aria-selected={isSelected}
                      aria-disabled={option.disabled}
                      disabled={option.disabled}
                      aria-label={option.group ? `${option.group}: ${option.label}` : undefined}
                      className={`select-menu-option${isSelected ? ' selected' : ''}${index === activeIndex ? ' active' : ''}${option.disabled ? ' disabled' : ''}`}
                      onMouseDown={(event) => event.preventDefault()}
                      onMouseEnter={() => !option.disabled && setActiveIndex(index)}
                      onClick={() => !option.disabled && choose(option.value)}
                    >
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
