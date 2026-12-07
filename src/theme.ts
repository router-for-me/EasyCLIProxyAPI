import {
  listCustomThemes,
  detectWindowMaterial as readWindowMaterial,
  getThemeSelection,
  saveThemeSelection,
  openCustomThemesDirectory as openThemesDirectory,
  importCustomTheme as importThemeFromPath,
  detectCorePlatform,
  getLinuxSystemTheme,
  setWindowMaterial,
} from './services/desktopTheme';
import { useSyncExternalStore } from 'react';
import { hasBackend, isDesktopApp, getCurrentWebview, getCurrentWindow } from './services/platform';
import { createThemeController, type ThemePreference } from './themeController';
import { ThemePreferences } from './services/themePreferences';
import { createThemeApplicator, themeWindowMaterial } from './themes/applyTheme';
import { cacheFirstPaint, firstPaint } from './themes/firstPaint';
import type { PlatformWindowMaterial, ThemeDefinition } from './themes/types';
import { builtinThemes, createThemeRegistry, type ThemeRegistry } from './themes/registry';
import { loadAnimeWallpaper, withAnimeBackdrop, type AnimeWallpaperPreset } from './themes/anime';
import { isThemeImageDataUrl } from './themes/resources';
import { parseCustomThemes, type CustomThemeDiagnostic, type SkippedCustomTheme } from './themes/customThemes';
export type { AppTheme, ThemePreference } from './themeController';

export type CustomThemeStatus = {
  loading: boolean;
  failed: boolean;
  skipped: readonly SkippedCustomTheme[];
  diagnostics: readonly CustomThemeDiagnostic[];
  omitted: number;
};

const preferences = new ThemePreferences();
let platformMaterial: PlatformWindowMaterial | null = null;
const applyTheme = createThemeApplicator(document, () => platformMaterial);
export const detectThemePreference = (): ThemePreference => preferences.get();

const ANIME_PRESET_KEY = 'easy-cli-proxy-api.anime-backdrop-preset.v1';
const ANIME_IMAGE_KEY = 'easy-cli-proxy-api.anime-backdrop-image.v1';

const readStorage = (key: string): string | null => {
  try { return typeof window !== 'undefined' ? window.localStorage.getItem(key) : null; } catch { return null; }
};
const writeStorage = (key: string, value: string | null): boolean => {
  try {
    if (typeof window === 'undefined') return false;
    if (value === null) window.localStorage.removeItem(key);
    else window.localStorage.setItem(key, value);
    return true;
  } catch { return false; }
};

let animePreset: AnimeWallpaperPreset = (() => {
  const saved = readStorage(ANIME_PRESET_KEY);
  return saved === 'sakura-sky' || saved === 'none' || saved === 'custom' ? saved : 'starlight';
})();
let customAnimeImage: string | null = (() => {
  const saved = readStorage(ANIME_IMAGE_KEY);
  return isThemeImageDataUrl(saved) ? saved : null;
})();
const loadedAnimeWallpapers: Partial<Record<AnimeWallpaperPreset, string>> = {};
let loadedCustomThemes: ThemeDefinition[] = [];
let loadedCustomFolders = new Set<string>();

function ensureAnimeWallpaper(preset: AnimeWallpaperPreset) {
  if ((preset !== 'starlight' && preset !== 'sakura-sky') || loadedAnimeWallpapers[preset]) return;
  void loadAnimeWallpaper(preset).then((image) => {
    if (!image || loadedAnimeWallpapers[preset] === image) return;
    loadedAnimeWallpapers[preset] = image;
    if (animePreset === preset) refreshActiveRegistry();
  }).catch(() => undefined);
}

function resolveAnimeBackdropImage(defaultBackdrop?: string): string | undefined {
  if (animePreset === 'none') return undefined;
  if (animePreset === 'custom' && customAnimeImage) return customAnimeImage;
  const cached = loadedAnimeWallpapers[animePreset];
  if (cached) return cached;
  if (animePreset === 'sakura-sky') {
    ensureAnimeWallpaper('sakura-sky');
    return undefined;
  }
  return defaultBackdrop;
}

function buildActiveRegistry(): ThemeRegistry {
  const resolvedBuiltins = builtinThemes.map((theme) =>
    theme.id === 'anime-light' ? withAnimeBackdrop(resolveAnimeBackdropImage(theme.backdropImage)) : theme,
  );
  return createThemeRegistry([...resolvedBuiltins, ...loadedCustomThemes]);
}

let customRegistry = buildActiveRegistry();
let customStatus: CustomThemeStatus = { loading: false, failed: false, skipped: [], diagnostics: [], omitted: 0 };
let customLoads = 0;
const customSubscribers = new Set<() => void>();
const notifyThemeSubscribers = () => customSubscribers.forEach((listener) => listener());
const subscribeCustomThemes = (listener: () => void) => {
  customSubscribers.add(listener);
  return () => { customSubscribers.delete(listener); };
};

function refreshActiveRegistry() {
  customRegistry = buildActiveRegistry();
  controller?.setRegistry(customRegistry);
  notifyThemeSubscribers();
}

export const useAnimeBackdropState = () => useSyncExternalStore(
  subscribeCustomThemes,
  () => `${animePreset}:${customAnimeImage ? '1' : '0'}:${loadedAnimeWallpapers[animePreset] ? '1' : '0'}`,
);
export const getAnimeBackdropInfo = (): { preset: AnimeWallpaperPreset; hasCustomImage: boolean } =>
  ({ preset: animePreset, hasCustomImage: Boolean(customAnimeImage) });

export function setAnimeBackdropPreset(preset: AnimeWallpaperPreset): boolean {
  const next = preset === 'custom' && !customAnimeImage ? 'starlight' : preset;
  if (!writeStorage(ANIME_PRESET_KEY, next)) return false;
  animePreset = next;
  ensureAnimeWallpaper(next);
  refreshActiveRegistry();
  return true;
}

export function setCustomAnimeBackdropImage(dataUrl: string | null): boolean {
  if (dataUrl !== null && !isThemeImageDataUrl(dataUrl)) return false;
  const nextPreset = dataUrl !== null ? 'custom' : animePreset === 'custom' ? 'starlight' : animePreset;
  const previousImage = readStorage(ANIME_IMAGE_KEY);
  if (!writeStorage(ANIME_IMAGE_KEY, dataUrl)) return false;
  if (!writeStorage(ANIME_PRESET_KEY, nextPreset)) {
    writeStorage(ANIME_IMAGE_KEY, previousImage);
    return false;
  }
  customAnimeImage = dataUrl;
  animePreset = nextPreset;
  ensureAnimeWallpaper(nextPreset);
  refreshActiveRegistry();
  return true;
}

const reportCustomThemes = (next: CustomThemeStatus) => {
  customStatus = next;
  notifyThemeSubscribers();
};

async function loadCustomThemes(): Promise<boolean> {
  const load = ++customLoads;
  reportCustomThemes({ ...customStatus, loading: true });
  try {
    const { files, omitted } = await listCustomThemes();
    const { themes, skipped, diagnostics } = parseCustomThemes(files);
    if (load !== customLoads) return false;
    const skippedFolders = new Set(skipped.map((item) => item.folder));
    loadedCustomThemes = themes;
    loadedCustomFolders = new Set(files.map((file) => file.folder).filter((folder) => !skippedFolders.has(folder)));
    customRegistry = buildActiveRegistry();
    controller?.setRegistry(customRegistry);
    reportCustomThemes({ loading: false, failed: false, skipped, diagnostics, omitted });
    return true;
  } catch {
    if (load === customLoads) reportCustomThemes({ ...customStatus, loading: false, failed: true });
    return false;
  }
}

async function detectWindowMaterial() {
  if (!isDesktopApp()) return;
  platformMaterial = await readWindowMaterial().catch(() => null);
}

export async function initializeThemePreferences(): Promise<void> {
  if (!hasBackend()) return;
  await Promise.all([
    preferences.initialize({ load: () => getThemeSelection(), save: (selection) => saveThemeSelection({ selection }) }),
    loadCustomThemes(),
    detectWindowMaterial(),
  ]);
}

export const reloadCustomThemes = loadCustomThemes;
export const openCustomThemesDirectory = () => openThemesDirectory();

export async function importCustomTheme(
  path: string,
  overwrite = false,
): Promise<{ importedIds: string[]; existingIds: string[]; loadedThemes: ThemeDefinition[] }> {
  const { importedIds, existingIds } = await importThemeFromPath({ path, overwrite });
  if (existingIds.length) return { importedIds: [], existingIds, loadedThemes: [] };
  if (!(await loadCustomThemes())) throw new Error('reload-failed');
  const imported = new Set(importedIds.filter((id) => loadedCustomFolders.has(id)));
  return { importedIds, existingIds: [], loadedThemes: loadedCustomThemes.filter((theme) => imported.has(theme.id)) };
}

export const useCustomThemeStatus = () => useSyncExternalStore(subscribeCustomThemes, () => customStatus);
export const useThemePreferenceIssue = () => useSyncExternalStore(preferences.subscribe, preferences.getIssue);
export const retryThemeSave = preferences.retry;

let controller: ReturnType<typeof createThemeController> | undefined;

export function initializeTheme(registry: ThemeRegistry = customRegistry) {
  if (controller) return controller;
  const media = window.matchMedia?.('(prefers-color-scheme: dark)');
  controller = createThemeController({
    readPreference: detectThemePreference,
    readSystemThemes: preferences.getSystemThemes,
    savePreference: (preference, remembered) => preferences.set(preference, remembered),
    readMediaTheme: () => (media?.matches ? 'dark' : 'light'),
    listenMedia(listener) {
      if (!media) return () => {};
      if (typeof media.addEventListener === 'function') {
        media.addEventListener('change', listener);
        return () => media.removeEventListener('change', listener);
      }
      media.addListener(listener);
      return () => media.removeListener(listener);
    },
    listenResume(listener) {
      const visible = () => { if (document.visibilityState === 'visible') listener(); };
      window.addEventListener('focus', listener);
      document.addEventListener('visibilitychange', visible);
      return () => {
        window.removeEventListener('focus', listener);
        document.removeEventListener('visibilitychange', visible);
      };
    },
    applyTheme(_appearance, definition) {
      if (definition.id === 'anime-light') ensureAnimeWallpaper(animePreset);
      applyTheme(definition);
      cacheFirstPaint(
        () => window.localStorage,
        firstPaint(controller?.getRegistry() ?? registry, preferences.get(), preferences.getSystemThemes(), definition),
      );
    },
    async connectNative() {
      if (!isDesktopApp()) return null;
      const currentWindow = getCurrentWindow();
      const currentWebview = getCurrentWebview();
      const { os } = await detectCorePlatform();
      return {
        explicitSystemAppearance: os === 'linux',
        setTheme: (theme) => currentWindow.setTheme(theme),
        readTheme: () => (os === 'linux' ? getLinuxSystemTheme() : currentWindow.theme()),
        listen: (listener) => currentWindow.onThemeChanged(({ payload }) => listener(payload)),
        async setBackground(_appearance, definition) {
          const material = themeWindowMaterial(definition, platformMaterial);
          const paint = (background: string) => Promise.allSettled([
            currentWindow.setBackgroundColor(background),
            currentWebview.setBackgroundColor(background),
          ]);
          if (!platformMaterial) {
            await paint(definition.windowBackground);
            return;
          }
          const switchMaterial = () => setWindowMaterial({ material, appearance: definition.appearance });
          if (!material) {
            await paint(definition.windowBackground);
            await switchMaterial();
          } else if (await switchMaterial().then(() => true, () => false)) {
            await paint('#00000000');
          } else {
            platformMaterial = null;
            controller?.setRegistry(controller.getRegistry());
          }
        },
      };
    },
  }, registry);
  return controller;
}

export function useThemePreference() {
  const c = initializeTheme();
  return [useSyncExternalStore(c.subscribe, c.getPreference), c.setPreference] as const;
}
export const useSystemThemes = () => { const c = initializeTheme(); return useSyncExternalStore(c.subscribe, c.getSystemThemes); };
export const useResolvedThemeId = () => { const c = initializeTheme(); return useSyncExternalStore(c.subscribe, c.getResolvedThemeId); };
export const useThemeRegistry = () => { const c = initializeTheme(); return useSyncExternalStore(c.subscribe, c.getRegistry); };
export const setSystemTheme = (id: string) => initializeTheme().setSystemTheme(id);

if (import.meta.hot) import.meta.hot.dispose(() => controller?.dispose());
