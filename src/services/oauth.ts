import { remoteTargetRevision } from './remoteCpa';
import { invoke } from './platform';
import { openInBrowserIfWeb } from './appSettings';
import { readStorage, writeStorage } from './storage';

export type OAuthStatusResult = { status: string; error?: string | null };
export type OAuthStartResult = {
  url: string; state?: string | null; userCode?: string | null; flow?: string | null;
  expiresIn?: number | null; opened: boolean; openError?: string | null;
};
export type OAuthBrowserOption = { id: string; label: string };

export const getOAuthStatus = (args: { state: string }) => invoke<OAuthStatusResult>('get_oauth_status', { ...args, targetRevision: remoteTargetRevision() });
export const startOAuthLogin = (args: { provider: string; browser: string; pluginProvider?: boolean }) =>
  invoke<OAuthStartResult>('start_oauth_login', { ...args, targetRevision: remoteTargetRevision() });
export const openOAuthUrl = async (args: { url: string; browser: string }) => {
  if (!openInBrowserIfWeb(args.url)) await invoke<void>('open_oauth_url', args);
};
export const submitOAuthCallback = (args: { provider: string; redirectUrl: string; pluginProvider?: boolean }) =>
  invoke<void>('submit_oauth_callback', { ...args, targetRevision: remoteTargetRevision() });
export const listOAuthBrowsers = () => invoke<OAuthBrowserOption[]>('list_oauth_browsers');
export const checkCodexOAuthLogin = () => invoke<void>('check_codex_oauth_login');

const OAUTH_BROWSER_STORAGE_KEY = 'easy-cli-proxy-api.oauth-browser.v3';
export const NO_AUTO_OPEN_BROWSER_ID = 'none';
export const loadOAuthBrowserPreference = (): string => readStorage(OAUTH_BROWSER_STORAGE_KEY)?.trim() || '';
export const saveOAuthBrowserPreference = (browser: string): void => { writeStorage(OAUTH_BROWSER_STORAGE_KEY, browser); };
export const resolveWebOAuthBrowser = (preferred: string): string =>
  preferred === NO_AUTO_OPEN_BROWSER_ID ? NO_AUTO_OPEN_BROWSER_ID : 'default';
export const shouldAutoOpenWebOAuth = (canOpenLocalBrowser: boolean, browser: string, url?: string | null): boolean =>
  !canOpenLocalBrowser && Boolean(url?.trim()) && browser !== NO_AUTO_OPEN_BROWSER_ID;
