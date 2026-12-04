import { hasBackend, invoke } from './platform';

type Preferences = Record<string, string>;
type Backend = {
  load: () => Promise<Preferences>;
  save: (values: Preferences) => Promise<unknown>;
};
const isUsageKey = (key: string) => key.startsWith('cpa-gui.usage-') || key === 'cpa-gui.pricing-sync-source.v1';

export class UsagePreferences {
  private values: Preferences = {};
  private backend?: Backend;
  private pending = Promise.resolve();
  private listeners = new Set<(key?: string) => void>();

  constructor(private storage: () => Storage) {}

  subscribe(listener: (key?: string) => void): () => void {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  }

  private notify(key?: string) {
    for (const listener of [...this.listeners]) {
      try {
        listener(key);
      } catch {
      }
    }
  }

  async initialize(backend: Backend) {
    // A failed read must not be followed by writing defaults over the saved file.
    const saved = await backend.load();
    const legacy: Preferences = {};
    try {
      const storage = this.storage();
      for (let i = 0; i < storage.length; i++) {
        const key = storage.key(i);
        if (key && isUsageKey(key)) {
          const value = storage.getItem(key);
          if (value !== null) legacy[key] = value;
        }
      }
    } catch {}
    this.values = { ...legacy, ...saved };
    this.backend = backend;
    this.notify();
    if (Object.keys(legacy).some((key) => !(key in saved))) await this.persist();
  }

  getItem(key: string): string | null {
    if (key in this.values) return this.values[key];
    try { return this.storage().getItem(key); } catch { return null; }
  }

  setItem(key: string, value: string) {
    if (!isUsageKey(key)) throw new Error('Unsupported usage preference');
    const changed = this.values[key] !== value;
    this.values[key] = value;
    try { this.storage().setItem(key, value); } catch {}
    if (changed) {
      this.notify(key);
      if (this.backend) void this.persist();
    }
  }

  /** 响应跨标签页 storage 事件，将浏览器存储中的最新值同步回内存缓存 */
  syncFromStorage(key?: string | null) {
    try {
      const storage = this.storage();
      if (key) {
        if (!isUsageKey(key)) return;
        const next = storage.getItem(key);
        if (next === null) {
          // 后端持久化模式下磁盘文件为权威源，不因清理浏览器存储而抹除已持久化的偏好
          if (!this.backend && key in this.values) {
            delete this.values[key];
            this.notify(key);
          }
        } else if (this.values[key] !== next) {
          this.values[key] = next;
          this.notify(key);
        }
        return;
      }
      let changed = false;
      if (!this.backend) {
        for (const existing of Object.keys(this.values)) {
          if (storage.getItem(existing) === null) {
            delete this.values[existing];
            changed = true;
          }
        }
      }
      for (let i = 0; i < storage.length; i++) {
        const storageKey = storage.key(i);
        if (!storageKey || !isUsageKey(storageKey)) continue;
        const next = storage.getItem(storageKey);
        if (next !== null && this.values[storageKey] !== next) {
          this.values[storageKey] = next;
          changed = true;
        }
      }
      if (changed) this.notify();
    } catch {
    }
  }

  flush() { return this.pending; }

  private persist() {
    const values = { ...this.values };
    this.pending = this.pending.then(() => this.backend!.save(values)).then(() => {}, (error) => {
      console.error('Failed to save usage preferences', error);
    });
    return this.pending;
  }
}

export const usagePreferences = new UsagePreferences(() => localStorage);

export async function initializeUsagePreferences() {
  if (!hasBackend()) return;
  try {
    await usagePreferences.initialize({
      load: () => invoke<Preferences>('get_usage_view_preferences'),
      save: (values) => invoke('save_usage_view_preferences', { values }),
    });
  } catch (error) {
    console.error('Failed to load usage preferences; using browser preferences', error);
  }
}
