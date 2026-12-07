import type { ThemeDefinition } from './types';
import { ANIME_STARLIGHT_WALLPAPER } from './animeWallpapers';
export { ANIME_STARLIGHT_WALLPAPER, ANIME_SAKURA_SKY_WALLPAPER } from './animeWallpapers';

export type AnimeWallpaperPreset = 'starlight' | 'sakura-sky' | 'none' | 'custom';

export const anime: ThemeDefinition = {
  schemaVersion: 1,
  id: 'anime-light',
  nameKey: 'app.theme.anime.name',
  descriptionKey: 'app.theme.anime.description',
  appearance: 'light',
  order: 50,
  windowBackground: '#F5EEFC',
  assets: {
    backdropImage: 'assets/anime-starlight.webp',
  },
  backdropImage: ANIME_STARLIGHT_WALLPAPER,
  backdrop: {
    layers: [
      {
        kind: 'linear',
        angle: 132,
        stops: [
          { color: '#FCE4F428', at: 0 },
          { color: '#EFE6FC20', at: 42 },
          { color: '#E8F0FF20', at: 78 },
          { color: '#FAF0F828', at: 100 },
        ],
      },
    ],
    sidebar: '#FFFFFF78',
    panel: '#FFFFFF96',
    inset: '#FFFFFF68',
    hover: '#FFFFFFAD',
    imagePosition: [50, 35],
  },
  tokens: {
    workspaceBackground: '#F5EEFC',
    surface: '#FDF9FF',
    softSurface: '#F4ECFA',
    hoverBackground: '#EDE2F7',
    textPrimary: '#231A34',
    textSecondary: '#45385B',
    textTertiary: '#56476E',
    textMuted: '#5D4E75',
    border: '#5E3B8C20',
    borderSubtle: '#5E3B8C12',
    borderStrong: '#5E3B8C38',
    borderHover: '#7434A852',
    panelShadow: '#3D1E6D12',
    accent: '#7434A8',
    accentStrong: '#5E258E',
    accentSoft: '#F3E5FA',
    accentContrast: '#FDF9FF',
    accentShadow: '#7434A814',
    primaryButtonBackground: '#F3E5FA',
    primaryButtonHoverBackground: '#E9D6F5',
    primaryButtonText: '#5E258E',
    primaryButtonBorder: '#D8BBEF',
    primaryButtonHoverBorder: '#C59CE6',
    controlActiveBackground: '#9E6BC8',
    controlThumb: '#FDF9FF',
    focusRing: '#7434A8',
    sidebarBackground: '#F6EEFC',
    sidebarText: '#45385B',
    sidebarTextStrong: '#231A34',
    sidebarTextMuted: '#5B4C73',
    sidebarBorder: '#5E3B8C16',
    sidebarHover: '#ECDEF7',
    sidebarSelected: '#E5D4F3',
    sidebarSelectedBorder: '#7434A822',
    sidebarSelectedShadow: '#3D1E6D10',
    popoverBackground: '#F5EAFB',
    overlaySoftSurface: '#EFE1F8',
    overlayHoverBackground: '#E9D8F5',
  },
};

export function withAnimeBackdrop(backdropImage: string | undefined): ThemeDefinition {
  if (!backdropImage) {
    const { assets: _assets, backdropImage: _image, ...rest } = anime;
    return rest;
  }
  return {
    ...anime,
    assets: { backdropImage: 'assets/anime-custom.webp' },
    backdropImage,
  };
}

export async function loadAnimeWallpaper(preset: AnimeWallpaperPreset): Promise<string | undefined> {
  if (preset === 'none' || preset === 'custom') return undefined;
  const mod = await import('./animeWallpapers');
  return preset === 'sakura-sky' ? mod.ANIME_SAKURA_SKY_WALLPAPER : mod.ANIME_STARLIGHT_WALLPAPER;
}
