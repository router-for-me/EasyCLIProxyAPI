import { memo, useContext, useId, useMemo, useState } from 'react';
import { useTranslation } from '../../translation';
import { Button, FieldLabel, Input, Modal } from '../../primitives';
import { copyToClipboard, isValidApiKeyCharset, maskApiKey } from '../../utilities';
import { makeClientId } from '../../visualConfig';
import { generateSecureApiKey } from '../../apiKey';
import { ApiKeyStrengthMeter } from './ApiKeyStrengthMeter';
import { KeyRemarksContext } from '../../keyRemarks';
import styles from './Blocks.module.scss';

const K = (key: string) => `config_management.visual.api_keys.${key}`;

export const ApiKeysCardEditor = memo(function ApiKeysCardEditor({
  value, disabled, onChange,
}: { value: string; disabled?: boolean; onChange: (nextValue: string) => void }) {
  const remarks = useContext(KeyRemarksContext);
  const { t } = useTranslation();
  const [nameValue, setNameValue] = useState('');
  const [copyStatus, setCopyStatus] = useState('');
  const apiKeys = useMemo(() => value.split('\n').map((k) => k.trim()).filter(Boolean), [value]);
  const [apiKeyIds, setApiKeyIds] = useState(() => apiKeys.map(() => makeClientId()));
  const renderApiKeyIds = useMemo(() => {
    if (apiKeyIds.length === apiKeys.length) return apiKeyIds;
    if (apiKeyIds.length > apiKeys.length) return apiKeyIds.slice(0, apiKeys.length);
    return [...apiKeyIds, ...Array.from({ length: apiKeys.length - apiKeyIds.length }, () => makeClientId())];
  }, [apiKeyIds, apiKeys.length]);

  const apiKeyInputId = useId();
  const apiKeyHintId = `${apiKeyInputId}-hint`;
  const apiKeyErrorId = `${apiKeyInputId}-error`;
  const [modalOpen, setModalOpen] = useState(false);
  const [editingApiKeyId, setEditingApiKeyId] = useState<string | null>(null);
  const [inputValue, setInputValue] = useState('');
  const [formError, setFormError] = useState('');

  const openModal = (apiKeyId: string | null) => {
    const idx = apiKeyId ? renderApiKeyIds.indexOf(apiKeyId) : -1;
    setEditingApiKeyId(apiKeyId);
    setInputValue(idx >= 0 ? (apiKeys[idx] ?? '') : '');
    setNameValue(idx >= 0 ? (remarks?.get(apiKeys[idx]) ?? '') : '');
    setFormError('');
    setModalOpen(true);
  };
  const closeModal = () => { setModalOpen(false); setInputValue(''); setEditingApiKeyId(null); setFormError(''); };

  const handleDelete = (apiKeyId: string) => {
    const idx = renderApiKeyIds.indexOf(apiKeyId);
    if (idx < 0) return;
    setApiKeyIds(renderApiKeyIds.filter((id) => id !== apiKeyId));
    onChange(apiKeys.filter((_, i) => i !== idx).join('\n'));
  };

  const handleSave = () => {
    const trimmed = inputValue.trim();
    if (!trimmed) { setFormError(t(K('error_empty'))); return; }
    if (!isValidApiKeyCharset(trimmed)) { setFormError(t(K('error_invalid'))); return; }
    const idx = editingApiKeyId ? renderApiKeyIds.indexOf(editingApiKeyId) : -1;
    const nextKeys = editingApiKeyId === null ? [...apiKeys, trimmed] : apiKeys.map((k, i) => (i === idx ? trimmed : k));
    if (nameValue.trim() !== (remarks?.get(trimmed) ?? '')) remarks?.set(trimmed, nameValue.trim());
    if (editingApiKeyId === null) setApiKeyIds([...renderApiKeyIds, makeClientId()]);
    const joined = nextKeys.join('\n');
    if (joined !== apiKeys.join('\n')) onChange(joined);
    closeModal();
  };

  const handleCopy = async (apiKey: string) => {
    const copied = await copyToClipboard(apiKey);
    setCopyStatus(t(copied ? 'notification.link_copied' : 'notification.copy_failed'));
  };

  return (
    <div className={styles.apiKeys}>
      <span role="status" className="visually-hidden-focusable">{copyStatus}</span>
      <div className={styles.apiKeysHeader}>
        <span className={styles.apiKeysTitle}>{t(K('label'))}</span>
        <Button size="sm" onClick={() => openModal(null)} disabled={disabled}>{t(K('add'))}</Button>
      </div>
      {apiKeys.length === 0 ? (
        <div className={styles.emptyState}>{t(K('empty'))}</div>
      ) : (
        <ol className={styles.apiKeyList}>
          {apiKeys.map((key, index) => (
            <li key={renderApiKeyIds[index] ?? `${key}-${index}`} className={styles.apiKeyRow}>
              <span className={styles.apiKeyIndex}>#{index + 1}</span>
              <span className={styles.apiKeyMeta}>
                <span className={styles.apiKeyName}>{remarks?.get(key) || t(K('input_label'))}</span>
                <span className={styles.apiKeyValue}>{maskApiKey(String(key || ''))}</span>
              </span>
              <span className={styles.apiKeyActions}>
                <Button variant="ghost" size="sm" onClick={() => handleCopy(key)} disabled={disabled}>{t('common.copy')}</Button>
                <Button variant="ghost" size="sm" onClick={() => openModal(renderApiKeyIds[index] ?? '')} disabled={disabled}>{t('config_management.visual.common.edit')}</Button>
                <Button variant="ghost" size="sm" className={styles.apiKeyDelete} onClick={() => handleDelete(renderApiKeyIds[index] ?? '')} disabled={disabled}>{t('config_management.visual.common.delete')}</Button>
              </span>
            </li>
          ))}
        </ol>
      )}
      <Modal
        open={modalOpen}
        onClose={closeModal}
        title={t(K(editingApiKeyId !== null ? 'edit_title' : 'add_title'))}
        footer={
          <>
            <Button variant="secondary" onClick={closeModal} disabled={disabled}>{t('config_management.visual.common.cancel')}</Button>
            <Button onClick={handleSave} disabled={disabled}>{t(`config_management.visual.common.${editingApiKeyId !== null ? 'update' : 'add'}`)}</Button>
          </>
        }
      >
        <Input label={t(K('name_label'))} hint={t(K('name_hint'))} value={nameValue} onChange={(e) => setNameValue(e.target.value)} placeholder={t(K('name_placeholder'))} disabled={disabled} />
        <div className="form-group">
          <FieldLabel htmlFor={apiKeyInputId} label={t(K('input_label'))} hint={t(K('input_hint'))} hintId={apiKeyHintId} />
          <div className={styles.apiKeyModalInputRow}>
            <input
              id={apiKeyInputId}
              className="input"
              placeholder={t(K('input_placeholder'))}
              value={inputValue}
              onChange={(e) => setInputValue(e.target.value)}
              disabled={disabled}
              aria-describedby={formError ? `${apiKeyErrorId} ${apiKeyHintId}` : apiKeyHintId}
              aria-invalid={Boolean(formError)}
            />
            <Button type="button" variant="secondary" size="sm" onClick={() => { setInputValue(generateSecureApiKey()); setFormError(''); }} disabled={disabled}>
              {t(K('generate'))}
            </Button>
          </div>
          <ApiKeyStrengthMeter value={inputValue} />
          {formError && <div id={apiKeyErrorId} className="error-box">{formError}</div>}
        </div>
      </Modal>
    </div>
  );
});
