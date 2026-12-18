import { useEffect, useId, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { useI18n } from '../../i18n';
import { validSensitivePattern, type SensitivePattern as Pattern } from '../../services/sensitivePatterns';
import { useTranslation } from './translation';
import { IconChevronDown, IconChevronUp, IconPlus, IconTrash2 } from './icons';
import { prefersReducedMotion } from './utilities';
import styles from './SensitiveReplacementEditor.module.scss';

type LiteralRow = { id: string; key: string; value: string; fresh?: boolean };
type PatternRow = Pattern & { id: string; fresh?: boolean };
type Kind = 'literal' | 'pattern';
type ViewRow = { id: string; match: string; replacement: string; fresh?: boolean };
type Field = 'match' | 'replacement';
type Direction = -1 | 1;

export interface HostStyleProps {
  disabled?: boolean;
  describedBy?: string;
  inputClassName?: string;
  addButtonClassName?: string;
  addButtonIcon?: boolean;
}
export interface LiteralReplacementEditorProps extends HostStyleProps {
  value: Record<string, string>;
  onChange(value: Record<string, string>): void;
}
export interface PatternReplacementEditorProps extends HostStyleProps {
  value: Pattern[];
  onChange(value: Pattern[]): void;
}

const cx = (...classes: Array<string | false | undefined>) => classes.filter(Boolean).join(' ');

function serializeLiteralDraft(rows: { key: string; value: string }[]): Record<string, string> | null {
  const out: Record<string, string> = {};
  for (const row of rows) {
    if (row.key === '') continue;
    if (Object.prototype.hasOwnProperty.call(out, row.key)) return null;
    out[row.key] = row.value;
  }
  return out;
}

function areRecordsEqual(a: Record<string, string>, b: Record<string, string>): boolean {
  if (a === b) return true;
  const keys = Object.keys(a);
  if (keys.length !== Object.keys(b).length) return false;
  for (const k of keys) {
    if (!Object.prototype.hasOwnProperty.call(b, k) || a[k] !== b[k]) return false;
  }
  return true;
}

function arePatternsEqual(a: Pattern[], b: Pattern[]): boolean {
  if (a === b) return true;
  if (a.length !== b.length) return false;
  for (let i = 0; i < a.length; i += 1) {
    if (a[i].pattern !== b[i].pattern || a[i].replacement !== b[i].replacement) return false;
  }
  return true;
}

const toLiteralRows = (words: Record<string, string>): LiteralRow[] =>
  Object.entries(words).map(([key, value], i) => ({ id: `l${i}`, key, value }));
const toPatternRows = (patterns: Pattern[]): PatternRow[] =>
  patterns.map((rule, i) => ({ ...rule, id: `p${i}` }));

const COPY: Record<Kind, { header: string; matchRow: string; valueRow: string; remove: string; add: string; empty: string; placeholder: string }> = {
  literal: { header: 'literal_key', matchRow: 'literal_key_row', valueRow: 'literal_value_row', remove: 'remove_literal', add: 'add_literal', empty: 'empty_literal', placeholder: 'Claude Code' },
  pattern: { header: 'pattern', matchRow: 'pattern_row', valueRow: 'pattern_value_row', remove: 'remove_pattern', add: 'add_pattern', empty: 'empty_pattern', placeholder: '(?m)^You are omp[^\\n]*\\n?' },
};

function RuleList({
  kind, rows, invalidIds, onEdit, onAdd, onRemove, onMove,
  disabled = false, describedBy, inputClassName = 'input', addButtonClassName = 'btn btn-secondary btn-sm', addButtonIcon = false,
}: HostStyleProps & {
  kind: Kind; rows: ViewRow[]; invalidIds?: ReadonlySet<string>;
  onEdit(id: string, field: Field, value: string): void;
  onAdd(): string; onRemove(id: string): void; onMove?(index: number, direction: Direction): void;
}) {
  const { t } = useTranslation();
  const { t: appText } = useI18n();
  const uid = useId();
  const root = useRef<HTMLDivElement>(null);
  const pendingFocus = useRef<string[] | null>(null);
  const flip = useRef<{ id: string; top: number }[] | null>(null);
  const copy = COPY[kind];
  const ordered = Boolean(onMove);
  const addId = `${uid}-add`;
  const ids = {
    row: (id: string) => `${uid}-${id}-row`,
    match: (id: string) => `${uid}-${id}-match`,
    error: (id: string) => `${uid}-${id}-error`,
    move: (id: string, dir: Direction) => `${uid}-${id}-${dir === -1 ? 'up' : 'down'}`,
  };

  useLayoutEffect(() => {
    const moved = flip.current;
    flip.current = null;
    if (!moved || prefersReducedMotion()) return;
    for (const { id, top } of moved) {
      const el = document.getElementById(`${uid}-${id}-row`);
      if (!el || typeof el.animate !== 'function') continue;
      const delta = top - el.getBoundingClientRect().top;
      if (delta) el.animate([{ transform: `translateY(${delta}px)` }, { transform: 'none' }], { duration: 200, easing: 'cubic-bezier(0.23, 1, 0.32, 1)' });
    }
  });

  useEffect(() => {
    const candidates = pendingFocus.current;
    pendingFocus.current = null;
    if (!candidates) return;
    for (const id of candidates) {
      const target = document.getElementById(id);
      if (!target || !root.current?.contains(target) || (target instanceof HTMLButtonElement && target.disabled)) continue;
      target.focus();
      return;
    }
  });

  const handleMove = (index: number, direction: Direction) => {
    const row = rows[index];
    flip.current = [row, rows[index + direction]].map((item) => ({
      id: item.id,
      top: document.getElementById(ids.row(item.id))?.getBoundingClientRect().top ?? 0,
    }));
    pendingFocus.current = [ids.move(row.id, direction), ids.move(row.id, -direction as Direction)];
    onMove?.(index, direction);
  };

  const field = cx(inputClassName, styles.codeInput);

  return (
    <div ref={root} className={cx(styles.editor, ordered ? styles.ordered : styles.unordered)}>
      {rows.length === 0 ? (
        <p className={styles.empty}>{t(`sensitive_replacements.${copy.empty}`)}</p>
      ) : (
        <div className={styles.list}>
          <div className={styles.header} aria-hidden="true">
            <span className={styles.cellMatch}>{t(`sensitive_replacements.${copy.header}`)}</span>
            <span className={styles.cellValue}>{t('sensitive_replacements.replacement')}</span>
          </div>
          {rows.map((row, index) => {
            const invalid = invalidIds?.has(row.id) ?? false;
            const pos = index + 1;
            const text = (k: string) => t(`sensitive_replacements.${k}`, { row: pos });
            const removeLabel = text(copy.remove);
            return (
              <div key={row.id} id={ids.row(row.id)} className={cx(styles.row, invalid && styles.rowInvalid)} data-new={row.fresh ? '' : undefined}>
                {ordered ? <span className={cx(styles.cellIndex, styles.index)} aria-hidden="true">{pos}</span> : null}
                <textarea
                  id={ids.match(row.id)}
                  className={cx(field, styles.cellMatch)}
                  rows={1}
                  spellCheck={false}
                  disabled={disabled}
                  aria-label={text(copy.matchRow)}
                  aria-invalid={invalid || undefined}
                  aria-describedby={cx(describedBy, invalid && ids.error(row.id)) || undefined}
                  placeholder={copy.placeholder}
                  value={row.match}
                  onChange={(e) => onEdit(row.id, 'match', e.target.value)}
                />
                <span className={cx(styles.cellArrow, styles.arrow)} aria-hidden="true">
                  <span className={styles.arrowWide}>→</span>
                  <span className={styles.arrowNarrow}>↳</span>
                </span>
                <textarea
                  className={cx(field, styles.cellValue)}
                  rows={1}
                  spellCheck={false}
                  disabled={disabled}
                  aria-label={text(copy.valueRow)}
                  placeholder={text('replacement_placeholder')}
                  value={row.replacement}
                  onChange={(e) => onEdit(row.id, 'replacement', e.target.value)}
                />
                <div className={cx(styles.cellActions, styles.actions)}>
                  {ordered && ([-1, 1] as const).map((dir) => {
                    const label = text(dir === -1 ? 'move_up' : 'move_down');
                    return (
                      <button
                        key={dir}
                        type="button"
                        id={ids.move(row.id, dir)}
                        className={styles.iconBtn}
                        disabled={disabled || (dir === -1 ? index === 0 : index === rows.length - 1)}
                        aria-label={label}
                        title={label}
                        onClick={() => handleMove(index, dir)}
                      >
                        {dir === -1 ? <IconChevronUp size={16} /> : <IconChevronDown size={16} />}
                      </button>
                    );
                  })}
                  <button
                    type="button"
                    className={cx(styles.iconBtn, styles.deleteBtn)}
                    disabled={disabled}
                    aria-label={removeLabel}
                    title={removeLabel}
                    onClick={() => {
                      const neighbor = rows[index + 1] ?? rows[index - 1];
                      pendingFocus.current = [neighbor ? ids.match(neighbor.id) : addId];
                      onRemove(row.id);
                    }}
                  >
                    <IconTrash2 size={16} />
                  </button>
                </div>
                {invalid ? <p id={ids.error(row.id)} className={cx(styles.cellError, styles.error)} role="status">{kind === 'pattern' ? appText('config.sensitiveWords.invalidPattern', { row: pos }) : text('duplicate_key')}</p> : null}
              </div>
            );
          })}
        </div>
      )}
      <div className={styles.addRow}>
        <button type="button" id={addId} className={addButtonClassName} disabled={disabled} onClick={() => { pendingFocus.current = [ids.match(onAdd())]; }}>
          {addButtonIcon ? <IconPlus size={14} /> : null}
          <span>{t(`sensitive_replacements.${copy.add}`)}</span>
        </button>
      </div>
    </div>
  );
}

export function LiteralReplacementEditor({ value, onChange, ...host }: LiteralReplacementEditorProps) {
  const seq = useRef(0);
  const [draft, setDraft] = useState(() => ({ source: value, rows: toLiteralRows(value) }));
  if (!areRecordsEqual(draft.source, value)) setDraft({ source: value, rows: toLiteralRows(value) });

  const update = (rows: LiteralRow[]) => {
    const next = serializeLiteralDraft(rows);
    setDraft({ source: next === null ? draft.source : next, rows });
    if (next !== null) onChange(next);
  };

  // O(N) duplicate detection via frequency map.
  const invalidIds = useMemo(() => {
    const counts = new Map<string, number>();
    for (const r of draft.rows) if (r.key !== '') counts.set(r.key, (counts.get(r.key) ?? 0) + 1);
    const ids = new Set<string>();
    for (const r of draft.rows) if (r.key !== '' && (counts.get(r.key) ?? 0) > 1) ids.add(r.id);
    return ids;
  }, [draft.rows]);

  return (
    <RuleList
      {...host}
      kind="literal"
      rows={draft.rows.map(({ id, key, value: replacement, fresh }) => ({ id, match: key, replacement, fresh }))}
      invalidIds={invalidIds}
      onEdit={(id, field, text) => update(draft.rows.map((r) => (r.id === id ? { ...r, [field === 'match' ? 'key' : 'value']: text } : r)))}
      onAdd={() => { const id = `new-l${seq.current++}`; update([...draft.rows, { id, key: '', value: '', fresh: true }]); return id; }}
      onRemove={(id) => update(draft.rows.filter((r) => r.id !== id))}
    />
  );
}

export function PatternReplacementEditor({ value, onChange, ...host }: PatternReplacementEditorProps) {
  const seq = useRef(0);
  const [draft, setDraft] = useState(() => ({ source: value, rows: toPatternRows(value) }));
  if (!arePatternsEqual(draft.source, value)) setDraft({ source: value, rows: toPatternRows(value) });

  const invalidIds = useMemo(() => new Set(draft.rows.filter(row => !validSensitivePattern(row.pattern)).map(row => row.id)), [draft.rows]);

  const update = (rows: PatternRow[]) => {
    const next = rows.map(({ pattern, replacement }) => ({ pattern, replacement }));
    setDraft({ source: next, rows });
    onChange(next);
  };

  return (
    <RuleList
      {...host}
      kind="pattern"
      invalidIds={invalidIds}
      rows={draft.rows.map(({ id, pattern, replacement, fresh }) => ({ id, match: pattern, replacement, fresh }))}
      onEdit={(id, field, text) => update(draft.rows.map((r) => (r.id === id ? { ...r, [field === 'match' ? 'pattern' : 'replacement']: text } : r)))}
      onAdd={() => { const id = `new-p${seq.current++}`; update([...draft.rows, { id, pattern: '', replacement: '', fresh: true }]); return id; }}
      onRemove={(id) => update(draft.rows.filter((r) => r.id !== id))}
      onMove={(index, direction) => {
        const rows = [...draft.rows];
        [rows[index], rows[index + direction]] = [
          { ...rows[index + direction], fresh: false },
          { ...rows[index], fresh: false },
        ];
        update(rows);
      }}
    />
  );
}
