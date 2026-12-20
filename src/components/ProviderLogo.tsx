import { useEffect, useLayoutEffect, useRef, useState, type ReactNode } from 'react';
import { Puzzle } from 'lucide-react';
import { pluginsApi, type PluginListEntry } from '../services/plugins';
import { safePluginLogoUrl } from '../services/pluginLogos';
import { onConnectionTargetChange } from '../services/remoteCpa';

const PLUGIN_LIST_TTL_MS = 15_000;
const MAX_LOADED_LOGO_CACHE = 500;
let pluginLookup: Promise<PluginListEntry[]> | undefined;
let pluginCache: { list: PluginListEntry[]; expiresAt: number } | null = null;
const loadedLogoUrls = new Set<string>();
const useIsomorphicLayoutEffect = typeof window !== 'undefined' ? useLayoutEffect : useEffect;

onConnectionTargetChange(() => {
  pluginLookup = undefined;
  pluginCache = null;
});

function rememberLoadedLogo(url: string) {
  if (!url || loadedLogoUrls.has(url)) return;
  if (loadedLogoUrls.size >= MAX_LOADED_LOGO_CACHE) {
    const oldest = loadedLogoUrls.values().next().value;
    if (oldest !== undefined) loadedLogoUrls.delete(oldest);
  }
  loadedLogoUrls.add(url);
}

/** Test helper to clear the in-memory loaded logo cache. */
export function resetPluginLogoCacheForTest() {
  loadedLogoUrls.clear();
  pluginLookup = undefined;
  pluginCache = null;
}

/** Installed plugins, shared by concurrent callers with short TTL cache; failures yield no logos. */
export function usePluginList(): PluginListEntry[] {
  const [plugins, setPlugins] = useState<PluginListEntry[]>(() =>
    pluginCache && pluginCache.expiresAt > Date.now() ? pluginCache.list : [],
  );
  useEffect(() => {
    const now = Date.now();
    if (pluginCache && pluginCache.expiresAt > now) {
      setPlugins(pluginCache.list);
      return undefined;
    }
    let active = true;
    const lookup = pluginLookup ??= pluginsApi.list()
      .then((result) => {
        pluginCache = { list: result.plugins, expiresAt: Date.now() + PLUGIN_LIST_TTL_MS };
        return result.plugins;
      })
      .catch(() => [])
      .finally(() => { if (pluginLookup === lookup) pluginLookup = undefined; });
    void lookup.then((list) => { if (active) setPlugins(list); });
    return () => { active = false; };
  }, []);
  return plugins;
}

type ProviderLogoProps = { src?: string; size: number; className?: string; reloadKey?: number; fallback?: ReactNode };
export type LogoLoadStatus = 'loading' | 'loaded' | 'failed';
export type LogoLoadState = { src: string; reloadKey: number; status: LogoLoadStatus };

export function resolvePluginLogoStatus(
  safeUrl: string,
  reloadKey: number,
  state: LogoLoadState,
  cachedLoaded: ReadonlySet<string> = loadedLogoUrls,
): LogoLoadStatus {
  if (!safeUrl) return 'failed';
  if (state.src === safeUrl && (state.reloadKey === reloadKey || state.status === 'loaded')) return state.status;
  return cachedLoaded.has(safeUrl) ? 'loaded' : 'loading';
}

/** Remote plugin logo with a generic icon (the Puzzle icon unless `fallback` is given) while loading or when it is missing, unsafe or fails to load. */
export function PluginLogo({ src, size, className = 'provider-logo', reloadKey = 0, fallback }: ProviderLogoProps) {
  const safe = safePluginLogoUrl(src);
  const imgRef = useRef<HTMLImageElement | null>(null);
  const [loadState, setLoadState] = useState<LogoLoadState>(() => ({
    src: safe,
    reloadKey,
    status: safe && loadedLogoUrls.has(safe) ? 'loaded' : 'loading',
  }));
  const currentStatus = resolvePluginLogoStatus(safe, reloadKey, loadState);

  useIsomorphicLayoutEffect(() => {
    if (!safe || currentStatus === 'loaded') return;
    const img = imgRef.current;
    if (img && img.complete && img.naturalWidth > 0) {
      rememberLoadedLogo(safe);
      setLoadState({ src: safe, reloadKey, status: 'loaded' });
    }
  }, [safe, reloadKey, currentStatus]);

  const placeholder = fallback ?? <Puzzle className={className} size={size} aria-hidden="true" />;
  if (!safe || currentStatus === 'failed') return <>{placeholder}</>;
  const loaded = currentStatus === 'loaded';
  const imgKey = `${safe}#${loadState.src === safe && loadState.status === 'loaded' ? loadState.reloadKey : reloadKey}`;
  return (
    <>
      {!loaded ? placeholder : null}
      <img
        key={imgKey}
        ref={imgRef}
        src={safe}
        alt=""
        className={className}
        width={size}
        height={size}
        referrerPolicy="no-referrer"
        decoding="async"
        style={loaded ? undefined : { position: 'absolute', width: 1, height: 1, opacity: 0, pointerEvents: 'none' }}
        onLoad={() => { rememberLoadedLogo(safe); setLoadState({ src: safe, reloadKey, status: 'loaded' }); }}
        onError={() => { loadedLogoUrls.delete(safe); setLoadState({ src: safe, reloadKey, status: 'failed' }); }}
      />
    </>
  );
}
