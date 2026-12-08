import { useCallback, useEffect, useRef, useState, type FormEvent } from 'react';
import { ArrowUp, File, Folder, X } from 'lucide-react';
import { useI18n } from '../i18n';
import {
  browseServerPath, registerServerPathPicker,
  type ServerPathEntry, type ServerPathListing, type ServerPathPickerOptions,
} from '../services/platform';
import { Dialog } from './Dialog';
import { Notice } from './Notice';
import './ServerPathPickerModal.css';

type PendingRequest = { options: ServerPathPickerOptions; resolve: (value: string | null) => void };

export function ServerPathPickerHost() {
  const { t } = useI18n();
  const [request, setRequest] = useState<PendingRequest | null>(null);
  const [listing, setListing] = useState<ServerPathListing | null>(null);
  const [pathInput, setPathInput] = useState('');
  const [selectedPath, setSelectedPath] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState('');
  const pendingRef = useRef<PendingRequest | null>(null);
  const requestSeqRef = useRef(0);

  const directoriesOnly = Boolean(request?.options.directory);
  const extensions = request?.options.filters?.flatMap((f) => f.extensions) ?? [];
  const extensionsKey = extensions.join(',');

  const loadDirectory = useCallback(async (targetPath: string | null | undefined, dirsOnly: boolean, exts: string[]) => {
    const seq = ++requestSeqRef.current;
    setLoading(true); setError('');
    try {
      const result = await browseServerPath({ path: targetPath || null, directoriesOnly: dirsOnly, extensions: exts.length ? exts : undefined });
      if (seq !== requestSeqRef.current) return;
      setListing(result);
      setPathInput(result.currentPath);
      setSelectedPath(dirsOnly ? result.currentPath : null);
    } catch (cause) {
      if (seq === requestSeqRef.current) setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      if (seq === requestSeqRef.current) setLoading(false);
    }
  }, []);

  useEffect(() => {
    registerServerPathPicker((options) => new Promise<string | null>((resolve) => {
      pendingRef.current?.resolve(null);
      const next: PendingRequest = { options, resolve };
      pendingRef.current = next;
      setRequest(next);
    }));
    return () => {
      requestSeqRef.current += 1;
      registerServerPathPicker(null);
      pendingRef.current?.resolve(null);
      pendingRef.current = null;
    };
  }, []);

  useEffect(() => {
    if (!request) return;
    void loadDirectory(request.options.defaultPath, Boolean(request.options.directory), extensionsKey ? extensionsKey.split(',') : []);
  }, [request, extensionsKey, loadDirectory]);

  if (!request) return null;

  const finish = (value: string | null) => {
    requestSeqRef.current += 1;
    const active = pendingRef.current;
    pendingRef.current = null;
    setRequest(null); setListing(null); setSelectedPath(null); setError('');
    active?.resolve(value);
  };

  const title = request.options.title || t(directoriesOnly ? 'ui.pathPicker.defaultDirTitle' : 'ui.pathPicker.defaultFileTitle');
  const effectiveSelection = directoriesOnly ? (selectedPath || listing?.currentPath || pathInput.trim() || null) : (selectedPath || null);

  const handleGoSubmit = (event: FormEvent) => {
    event.preventDefault();
    const trimmed = pathInput.trim();
    if (trimmed) void loadDirectory(trimmed, directoriesOnly, extensions);
  };
  const handleEntryClick = (entry: ServerPathEntry) => {
    if (!entry.isDir) { setSelectedPath(entry.path); return; }
    if (directoriesOnly) setSelectedPath(entry.path);
    void loadDirectory(entry.path, directoriesOnly, extensions);
  };

  return (
    <Dialog className="server-path-picker-dialog" labelledBy="server-path-picker-title" onClose={() => finish(null)}>
      <div className="server-path-picker-header">
        <h2 id="server-path-picker-title" className="server-path-picker-title">{title}</h2>
        <button type="button" className="icon-button quiet ghost small-button" aria-label={t('ui.pathPicker.cancel')} onClick={() => finish(null)}>
          <X size={16} aria-hidden="true" />
        </button>
      </div>
      <form className="server-path-picker-bar" onSubmit={handleGoSubmit}>
        <button type="button" className="secondary-button compact-button" disabled={loading || !listing?.parentPath}
          title={t('ui.pathPicker.up')} aria-label={t('ui.pathPicker.up')}
          onClick={() => { if (listing?.parentPath) void loadDirectory(listing.parentPath, directoriesOnly, extensions); }}>
          <ArrowUp size={15} aria-hidden="true" />
        </button>
        <input type="text" className="server-path-picker-input" placeholder={t('ui.pathPicker.pathPlaceholder')} value={pathInput} onChange={(e) => setPathInput(e.target.value)} />
        <button type="submit" className="secondary-button compact-button" disabled={loading}>{t('ui.pathPicker.go')}</button>
      </form>
      {error ? <Notice tone="error">{error}</Notice> : null}
      <div className="server-path-picker-list" role="listbox" aria-label={title}>
        {loading ? (
          <p className="server-path-picker-empty">{t('ui.pathPicker.loading')}</p>
        ) : listing?.entries.length ? (
          listing.entries.map((entry) => {
            const isSelected = selectedPath === entry.path;
            return (
              <button key={entry.path} type="button" role="option" aria-selected={isSelected}
                className={`server-path-picker-item${isSelected ? ' selected' : ''}`}
                onClick={() => handleEntryClick(entry)}
                onDoubleClick={() => (entry.isDir ? void loadDirectory(entry.path, directoriesOnly, extensions) : finish(entry.path))}>
                {entry.isDir ? <Folder size={15} aria-hidden="true" /> : <File size={15} aria-hidden="true" />}
                <span className="server-path-picker-item-name">{entry.name}</span>
              </button>
            );
          })
        ) : (
          <p className="server-path-picker-empty">{t('ui.pathPicker.empty')}</p>
        )}
      </div>
      <div className="server-path-picker-footer">
        <span className="server-path-picker-selected" title={effectiveSelection ?? ''}>{effectiveSelection ?? ''}</span>
        <div className="server-path-picker-actions">
          <button type="button" className="secondary-button" onClick={() => finish(null)}>{t('ui.pathPicker.cancel')}</button>
          <button type="button" className="primary-button" disabled={!effectiveSelection} onClick={() => finish(effectiveSelection)}>
            {t(directoriesOnly ? 'ui.pathPicker.selectCurrentDir' : 'ui.pathPicker.selectPath')}
          </button>
        </div>
      </div>
    </Dialog>
  );
}
