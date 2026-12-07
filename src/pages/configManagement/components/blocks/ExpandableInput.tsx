import { useLayoutEffect, useRef, useState } from 'react';
import { useTranslation } from '../../translation';
import styles from './Blocks.module.scss';

export function ExpandableInput({
  value, placeholder, ariaLabel, disabled, className, onChange,
}: { value: string; placeholder?: string; ariaLabel?: string; disabled?: boolean; className?: string; onChange: (nextValue: string) => void }) {
  const { t } = useTranslation();
  const [collapsed, setCollapsed] = useState(true);
  const textareaRef = useRef<HTMLTextAreaElement>(null);
  const stripNewlines = (s: string) => s.replace(/[\r\n]/g, '');

  useLayoutEffect(() => {
    const el = textareaRef.current;
    if (!collapsed && el) { el.style.height = 'auto'; el.style.height = `${el.scrollHeight}px`; }
  }, [collapsed, value]);

  if (collapsed) {
    return (
      <div className={styles.expandableInputWrapper}>
        <input className={`input ${className ?? ''}`} placeholder={placeholder} aria-label={ariaLabel} value={value} onChange={(e) => onChange(stripNewlines(e.target.value))} disabled={disabled} />
        {value.length > 30 && (
          <button type="button" className={styles.expandableToggle} disabled={disabled} onClick={() => { setCollapsed(false); requestAnimationFrame(() => textareaRef.current?.focus()); }} title={t('common.expand')} aria-label={t('common.expand')}>
            ▼
          </button>
        )}
      </div>
    );
  }

  return (
    <div className={`${styles.expandableInputWrapper} ${styles.expandableInputExpanded}`}>
      <textarea ref={textareaRef} className={`input ${styles.expandableTextarea} ${className ?? ''}`} placeholder={placeholder} aria-label={ariaLabel} value={value} onChange={(e) => onChange(stripNewlines(e.target.value))} disabled={disabled} rows={2} />
      <button type="button" className={styles.expandableToggle} disabled={disabled} onClick={() => setCollapsed(true)} title={t('common.collapse')} aria-label={t('common.collapse')}>
        ▲
      </button>
    </div>
  );
}
