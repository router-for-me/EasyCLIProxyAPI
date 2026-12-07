import { invoke, isWebUi } from './platform';

export type WebviewBounds = { x: number; y: number; width: number; height: number; viewportHeight: number };
export const EMPTY_BOUNDS: WebviewBounds = { x: 0, y: 0, width: 0, height: 0, viewportHeight: 0 };

const clampRound = (n: number) => Math.max(0, Math.round(n));
export const roundBounds = ({ left, top, width, height }: Pick<DOMRect, 'left' | 'top' | 'width' | 'height'>, viewportHeight: number): WebviewBounds => ({
  x: clampRound(left), y: clampRound(top), width: clampRound(width), height: clampRound(height), viewportHeight: clampRound(viewportHeight),
});
export const hasArea = (b: WebviewBounds): boolean => b.width > 0 && b.height > 0;
export const sameBounds = (a: WebviewBounds, b: WebviewBounds): boolean =>
  a.x === b.x && a.y === b.y && a.width === b.width && a.height === b.height && a.viewportHeight === b.viewportHeight;
export const effectiveBounds = ({ active, overlay, bounds }: { active: boolean; overlay: boolean; bounds: WebviewBounds }): WebviewBounds =>
  active && !overlay && hasArea(bounds) ? bounds : EMPTY_BOUNDS;

let lastToken = 0;
export const newWebviewToken = (): number => (lastToken = Math.max(lastToken + 1, Date.now() * 1000));

const desktopOnly = <A,>(cmd: string) => (args?: A): Promise<void> =>
  isWebUi() ? Promise.resolve() : invoke<void>(cmd, args as Record<string, unknown> | undefined);

export const hidePluginWebview = desktopOnly<{ token: number }>('hide_plugin_webview');
export const setPluginWebviewBounds = desktopOnly<{ bounds: WebviewBounds; token: number }>('set_plugin_webview_bounds');
export const closePluginWebview = desktopOnly<undefined>('close_plugin_webview');
export const showPluginWebview = (args: {
  pluginId: string; menuIndex: number; bounds: WebviewBounds;
  labels: { back: string; reload: string; openExternal: string; move: string }; reload: boolean; token: number;
}): Promise<string> => invoke<string>('show_plugin_webview', args);
export const resolvePluginEntryPath = (args: { pluginId: string; menuIndex: number }): Promise<string> =>
  invoke<string>('resolve_plugin_entry_path', args);
