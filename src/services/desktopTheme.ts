import { invoke } from './platform';
import type { CustomThemeList } from '../themes/customThemes';
import type { PlatformWindowMaterial, ThemeSelection, ThemeAppearance } from '../themes/types';
import type { AppTheme } from '../themeController';

export type ImportCustomThemeResult = { importedIds: string[]; existingIds: string[] };

export const listCustomThemes = () => invoke<CustomThemeList>('list_custom_themes');
export const detectWindowMaterial = () => invoke<PlatformWindowMaterial | null>('detect_window_material');
export const getThemeSelection = () => invoke<ThemeSelection | null>('get_theme_selection');
export const saveThemeSelection = (args: { selection: ThemeSelection }) => invoke<void>('save_theme_selection', args);
export const openCustomThemesDirectory = () => invoke<void>('open_custom_themes_directory');
export const importCustomTheme = (args: { path: string; overwrite?: boolean }) => invoke<ImportCustomThemeResult>('import_custom_theme', args);
export const detectCorePlatform = () => invoke<{ os: string }>('detect_core_platform');
export const getLinuxSystemTheme = () => invoke<AppTheme | null>('get_linux_system_theme');
export const setWindowMaterial = (args: { material: PlatformWindowMaterial | null; appearance: ThemeAppearance }) =>
  invoke<void>('set_window_material', args);
