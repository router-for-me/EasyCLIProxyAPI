import { useEffect, useId, useMemo, useRef, useState } from 'react';
import { useTranslation } from '../translation';
import { Input } from '../primitives';
import { IconSearch } from '../icons';
import { searchConfigFields, type ConfigFieldSearchEntry } from '../searchIndex';
import styles from './ConfigSearch.module.scss';

export function ConfigSearch({ disabled = false, onJump }: { disabled?: boolean; onJump: (entry: ConfigFieldSearchEntry) => void }) {
  const { t } = useTranslation();
  const [query, setQuery] = useState('');
  const [open, setOpen] = useState(false);
  const [activeIdx, setActiveIdx] = useState(0);
  const listboxId = useId();
  const resultsRef = useRef<HTMLDivElement | null>(null);
  const boxRef = useRef<HTMLDivElement | null>(null);

  const results = useMemo(() => searchConfigFields(query, t), [query, t]);
  const isOpen = open && Boolean(query.trim());
  const effectiveIdx = results.length > 0 ? Math.min(Math.max(activeIdx, 0), results.length - 1) : -1;

  const jump = (entry: ConfigFieldSearchEntry) => { setOpen(false); onJump(entry); };

  useEffect(() => {
    if (!open) return;
    const onDown = (e: MouseEvent) => { if (boxRef.current && !boxRef.current.contains(e.target as Node)) setOpen(false); };
    document.addEventListener('mousedown', onDown);
    return () => document.removeEventListener('mousedown', onDown);
  }, [open]);

  useEffect(() => {
    if (!isOpen || effectiveIdx < 0) return;
    resultsRef.current?.querySelector<HTMLElement>(`[data-result-index="${effectiveIdx}"]`)?.scrollIntoView({ block: 'nearest' });
  }, [effectiveIdx, isOpen]);

  const placeholder = t('config_management.visual.search.placeholder');
  return (
    <div className={styles.searchBox} ref={boxRef}>
      <Input
        className={styles.searchControl}
        placeholder={placeholder}
        aria-label={placeholder}
        role="combobox"
        aria-autocomplete="list"
        aria-expanded={isOpen}
        aria-controls={isOpen ? listboxId : undefined}
        aria-activedescendant={isOpen && effectiveIdx >= 0 ? `${listboxId}-opt-${effectiveIdx}` : undefined}
        value={query}
        disabled={disabled}
        onChange={(e) => { setQuery(e.target.value); setOpen(true); setActiveIdx(0); }}
        onFocus={() => setOpen(true)}
        onKeyDown={(e) => {
          if (e.nativeEvent.isComposing) return;
          if (e.key === 'Escape') { setOpen(false); return; }
          if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
            e.preventDefault();
            if (!isOpen) { setOpen(true); return; }
            if (!results.length) return;
            setActiveIdx(e.key === 'ArrowDown' ? (effectiveIdx + 1) % results.length : effectiveIdx <= 0 ? results.length - 1 : effectiveIdx - 1);
          } else if (e.key === 'Enter' && isOpen && results.length) {
            e.preventDefault();
            jump(results[effectiveIdx] ?? results[0]);
          }
        }}
        rightElement={<span className={styles.searchIcon} aria-hidden="true"><IconSearch size={16} /></span>}
      />
      {isOpen ? (
        <div className={styles.searchResults} role="listbox" id={listboxId} aria-label={placeholder} ref={resultsRef}>
          {results.length > 0 ? (
            results.map((entry, idx) => (
              <button
                key={entry.fieldId}
                type="button"
                role="option"
                id={`${listboxId}-opt-${idx}`}
                data-result-index={idx}
                tabIndex={-1}
                aria-selected={idx === effectiveIdx}
                className={`${styles.searchResultItem} ${idx === effectiveIdx ? styles.searchResultItemActive : ''}`}
                onMouseEnter={() => setActiveIdx(idx)}
                onClick={() => jump(entry)}
              >
                <span className={styles.searchResultLabel}>
                  {t(entry.labelKey)}
                  {entry.qualifierKey ? <span className={styles.searchResultQualifier}>{t(entry.qualifierKey)}</span> : null}
                </span>
                <span className={styles.searchResultSection}>{t(`config_management.visual.sections.${entry.sectionId}.title`)}</span>
              </button>
            ))
          ) : (
            <div className={styles.searchEmpty}>{t('config_management.visual.search.no_results')}</div>
          )}
        </div>
      ) : null}
    </div>
  );
}
