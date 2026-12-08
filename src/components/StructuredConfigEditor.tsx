import { useId, useState } from 'react';
import { ArrowDown, ArrowUp, Plus, Trash2, Undo2 } from 'lucide-react';
import { useI18n } from '../i18n';
import { templateText } from '../i18n/templateConfig';
import { configRecord, defaultStructuredValue, type ConfigShape, type ConfigText } from '../services/structuredConfig';
import { SettingsHelp } from './SettingsHelp';
import { Select } from './Select';
import './StructuredConfigEditor.css';

const TXT = {
  add: { zh: '添加', en: 'Add', ptBR: 'Adicionar', ja: '追加' },
  remove: { zh: '删除', en: 'Remove', ptBR: 'Remover', ja: '削除' },
  inherit: { zh: '继承 / 未设置', en: 'Inherit / not set', ptBR: 'Herdar / não definido', ja: '継承 / 未設定' },
  emptyList: { zh: '暂无规则项', en: 'No rules added yet', ptBR: 'Nenhuma regra adicionada', ja: 'ルールはまだありません' },
  emptyMap: { zh: '暂无映射项，输入名称后按回车或点击添加', en: 'No entries yet — enter a name and press Enter or Add', ptBR: 'Nenhum item ainda — digite um nome e pressione Enter ou Adicionar', ja: '項目はまだありません。名前を入力して追加してください' },
  type: { zh: '类型', en: 'type', ptBR: 'tipo', ja: 'の型' },
  up: { zh: '上移', en: 'Move up', ptBR: 'Mover para cima', ja: '上へ' },
  down: { zh: '下移', en: 'Move down', ptBR: 'Mover para baixo', ja: '下へ' },
  set: { zh: '设置', en: 'Set', ptBR: 'Definir', ja: '設定' },
  dupKey: { zh: '名称已存在或不可使用', en: 'Name already exists or is not allowed', ptBR: 'O nome já existe ou não é permitido', ja: 'この名前は使用できません' },
  newKeyLabel: { zh: '新字段名称', en: 'New field name', ptBR: 'Novo nome do campo', ja: '新しいフィールド名' },
  newKeyPlaceholder: { zh: '字段 / 通道名称', en: 'Field / channel name', ptBR: 'Nome do campo / canal', ja: 'フィールド / チャンネル名' },
  enabled: { zh: '启用', en: 'Enabled', ptBR: 'Ativado', ja: '有効' },
  disabled: { zh: '禁用', en: 'Disabled', ptBR: 'Desativado', ja: '無効' },
} as const;

const ANY_TYPES: ReadonlyArray<readonly [string, ConfigText, unknown]> = [
  ['string', { zh: '文本', en: 'Text', ptBR: 'Texto', ja: 'テキスト' }, ''],
  ['number', { zh: '数值', en: 'Number', ptBR: 'Número', ja: '数値' }, 0],
  ['boolean', { zh: '布尔值', en: 'Boolean', ptBR: 'Booleano', ja: '真偽値' }, false],
  ['null', { zh: '空值', en: 'Null', ptBR: 'Nulo', ja: '空値' }, null],
  ['array', { zh: '列表', en: 'List', ptBR: 'Lista', ja: 'リスト' }, []],
  ['map', { zh: '对象', en: 'Object', ptBR: 'Objeto', ja: 'オブジェクト' }, {}],
];

export function useConfigText() {
  const { locale } = useI18n();
  return (value: ConfigText | undefined): string => (!value ? '' : typeof value === 'string' ? value : templateText(value, locale));
}

export function StructuredConfigEditor({ shape, value, onChange, disabled = false, id: providedId }: {
  shape: ConfigShape; value: unknown; onChange: (value: unknown) => void; disabled?: boolean; id?: string;
}) {
  const generatedId = useId();
  const id = providedId ?? generatedId;
  const tx = useConfigText();
  const [newKey, setNewKey] = useState('');
  const [keyError, setKeyError] = useState('');
  const label = tx(shape.label) || id;

  if (shape.type === 'any') {
    const current = Array.isArray(value) ? 'array' : configRecord(value) ? 'map' : value === null ? 'null' : typeof value;
    return (
      <div className="structured-any">
        <Select className="select-input" aria-label={`${label} ${tx(TXT.type)}`} value={current} disabled={disabled}
          onChange={(e) => onChange(ANY_TYPES.find(([k]) => k === e.currentTarget.value)?.[2])}>
          {ANY_TYPES.map(([type, text]) => <option key={type} value={type}>{tx(text)}</option>)}
        </Select>
        {current !== 'null' ? <StructuredConfigEditor shape={{ type: current as ConfigShape['type'], item: { type: 'any' }, label: shape.label, integer: false }} value={value} onChange={onChange} disabled={disabled} id={id} /> : null}
      </div>
    );
  }
  if (shape.type === 'array') {
    const rows = Array.isArray(value) ? value : [];
    const item = shape.item ?? { type: 'any' };
    const move = (i: number, d: number) => { const n = [...rows]; [n[i], n[i + d]] = [n[i + d], n[i]]; onChange(n); };
    const addBtn = <button type="button" className="secondary-button compact-button structured-add" disabled={disabled} onClick={() => onChange([...rows, defaultStructuredValue(item)])}><Plus size={14} />{tx(TXT.add)}</button>;
    return (
      <div className="structured-list">
        {rows.map((row, i) => (
          <div className="surface-card structured-list-item" key={i}>
            <div className="structured-list-toolbar">
              <span>{i + 1}</span>
              <div>
                <button type="button" className="icon-button quiet" disabled={disabled || i === 0} onClick={() => move(i, -1)} aria-label={tx(TXT.up)}><ArrowUp size={14} /></button>
                <button type="button" className="icon-button quiet" disabled={disabled || i === rows.length - 1} onClick={() => move(i, 1)} aria-label={tx(TXT.down)}><ArrowDown size={14} /></button>
                <button type="button" className="icon-button quiet" disabled={disabled} onClick={() => onChange(rows.filter((_, idx) => idx !== i))} aria-label={`${tx(TXT.remove)} ${i + 1}`}><Trash2 size={14} /></button>
              </div>
            </div>
            <StructuredConfigEditor shape={{ ...item, label: item.label ?? `${label} ${i + 1}` }} value={row} onChange={(next) => onChange(rows.map((r, idx) => (idx === i ? next : r)))} disabled={disabled} id={`${id}-${i}`} />
          </div>
        ))}
        {rows.length === 0 ? <div className="structured-empty-bar"><span className="structured-empty-hint">{tx(TXT.emptyList)}</span>{addBtn}</div> : addBtn}
      </div>
    );
  }
  if (shape.type === 'object') {
    const record = configRecord(value) ? value : {};
    const update = (k: string, next: unknown) => { const r = { ...record }; if (next === undefined) delete r[k]; else r[k] = next; onChange(r); };
    const inheritText = tx(TXT.inherit);
    return (
      <div className="structured-object">
        {Object.entries(shape.fields ?? {}).map(([key, field]) => {
          const fieldLabel = tx(field.label) || key;
          return (
            <div key={key} className={`structured-field${['array', 'map', 'object', 'any'].includes(field.type) ? ' structured-field-wide' : ''}`}>
              <div className="structured-label">
                <label htmlFor={`${id}-${key}`}>{fieldLabel}</label>
                {field.hint ? <SettingsHelp label={fieldLabel}>{tx(field.hint)}</SettingsHelp> : null}
                {field.optional && record[key] !== undefined ? <button type="button" className="icon-button quiet" disabled={disabled} onClick={() => update(key, undefined)} title={inheritText} aria-label={`${inheritText}: ${fieldLabel}`}><Undo2 size={13} /></button> : null}
              </div>
              {field.optional && record[key] == null
                ? <button type="button" className="secondary-button structured-unset" disabled={disabled} aria-label={`${fieldLabel}: ${inheritText}`} onClick={() => update(key, defaultStructuredValue(field))}>{inheritText} · {tx(TXT.set)}</button>
                : <StructuredConfigEditor shape={field} value={record[key]} onChange={(next) => update(key, next)} disabled={disabled} id={`${id}-${key}`} />}
            </div>
          );
        })}
      </div>
    );
  }
  if (shape.type === 'map') {
    const record = configRecord(value) ? value : {};
    const item = shape.item ?? { type: 'any' };
    const entries = Object.entries(record);
    const addMapEntry = () => {
      const k = newKey.trim();
      if (!k) return;
      if (Object.prototype.hasOwnProperty.call(record, k) || ['__proto__', 'prototype', 'constructor'].includes(k)) { setKeyError(tx(TXT.dupKey)); return; }
      onChange({ ...record, [k]: defaultStructuredValue(item) });
      setNewKey('');
    };
    return (
      <div className="structured-map">
        {entries.map(([k, entry]) => (
          <div className="surface-card structured-map-item" key={k}>
            <div className="structured-map-key">
              <strong>{k}</strong>
              <button type="button" className="icon-button quiet" disabled={disabled} aria-label={`${tx(TXT.remove)} ${k}`}
                onClick={() => { const next = { ...record }; delete next[k]; onChange(next); }}><Trash2 size={14} /></button>
            </div>
            <StructuredConfigEditor shape={{ ...item, label: item.label ?? k }} value={entry} onChange={(next) => onChange({ ...record, [k]: next })} disabled={disabled} id={`${id}-${k}`} />
          </div>
        ))}
        {entries.length === 0 ? <p className="structured-empty-hint">{tx(TXT.emptyMap)}</p> : null}
        <div className="structured-map-add">
          <input className="text-input" aria-label={tx(TXT.newKeyLabel)} value={newKey} disabled={disabled} placeholder={tx(TXT.newKeyPlaceholder)}
            onChange={(e) => { setNewKey(e.currentTarget.value); setKeyError(''); }}
            onKeyDown={(e) => { if (e.nativeEvent.isComposing || e.keyCode === 229) return; if (e.key === 'Enter') { e.preventDefault(); addMapEntry(); } }} />
          <button type="button" className="secondary-button compact-button" disabled={disabled || !newKey.trim()} onClick={addMapEntry}><Plus size={14} />{tx(TXT.add)}</button>
        </div>
        {keyError ? <p role="alert" className="structured-error">{keyError}</p> : null}
      </div>
    );
  }
  if (shape.type === 'boolean' || shape.type === 'select') {
    const options = shape.type === 'boolean' ? [true, false] : shape.options ?? [];
    return (
      <Select id={id} className="select-input" aria-label={label} disabled={disabled} value={String(value)}
        onChange={(e) => onChange(options.find((o) => String(o) === e.currentTarget.value))}>
        {!options.some((o) => o === value) ? <option value={String(value)}>{String(value ?? '')}</option> : null}
        {options.map((o) => <option value={String(o)} key={String(o)}>{o === true ? tx(TXT.enabled) : o === false ? tx(TXT.disabled) : String(o)}</option>)}
      </Select>
    );
  }
  return (
    <input id={id} aria-label={label} className="text-input" type={shape.secret ? 'password' : shape.type === 'number' ? 'number' : 'text'}
      autoComplete="off" spellCheck={false} disabled={disabled} min={shape.min} max={shape.max}
      step={shape.type === 'number' ? (shape.integer === false ? 'any' : 1) : undefined}
      value={typeof value === 'string' || typeof value === 'number' ? value : ''}
      onChange={(e) => { const text = e.currentTarget.value; onChange(shape.type === 'number' && text !== '' && Number.isFinite(Number(text)) ? Number(text) : text); }} />
  );
}
