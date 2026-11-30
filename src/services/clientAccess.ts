import { selectedRemoteEndpoint } from './remoteCpa';
import { getCurrentLocale, translate } from '../i18n';

export type ClientApiProfile = {
  id: 'openai' | 'claude' | 'gemini';
  name: string;
  description: string;
  baseUrl: string;
  lanBaseUrl?: string;
  wildcardListen?: boolean;
};

const safeLocalPort = (port: number) =>
  Number.isInteger(port) && port >= 1 && port <= 65535 ? port : 8317;

const unwrapHost = (listenHost: string) =>
  listenHost.trim().replace(/^\[|\]$/g, '');

export function isWildcardListenHost(listenHost: string): boolean {
  const host = unwrapHost(listenHost);
  return !host || host === '0.0.0.0' || host === '::';
}

export function formatListenAddress(listenHost: string, port: number): string {
  const safePort = safeLocalPort(port);
  const host = unwrapHost(listenHost);
  const displayHost = host || '0.0.0.0';
  return `${urlHost(displayHost)}:${safePort}`;
}

const normalizedConnectHost = (listenHost: string) => {
  const host = unwrapHost(listenHost);
  if (!host || host === '0.0.0.0') return '127.0.0.1';
  if (host === '::') return '::1';
  return host;
};

const urlHost = (host: string) => host.includes(':') ? `[${host}]` : host;

export function webUiManagementUrl(
  port: number,
  tlsEnabled = false,
  listenHost = '127.0.0.1',
): string {
  const external = selectedRemoteEndpoint();
  if (external) return `${external.replace(/\/$/, '')}/management.html#/login`;
  const scheme = tlsEnabled ? 'https' : 'http';
  const host = urlHost(normalizedConnectHost(listenHost));
  return `${scheme}://${host}:${safeLocalPort(port)}/management.html#/login`;
}

export function clientApiProfiles(
  port: number,
  tlsEnabled = false,
  listenHost = '127.0.0.1',
  lanHost: string | null = null,
): ClientApiProfile[] {
  const safePort = safeLocalPort(port);
  const scheme = tlsEnabled ? 'https' : 'http';
  const external = selectedRemoteEndpoint()?.replace(/\/$/, '');
  const wildcardListen = !external && isWildcardListenHost(listenHost);
  const connectHost = normalizedConnectHost(listenHost);
  const origin = external ?? `${scheme}://${urlHost(connectHost)}:${safePort}`;
  const cleanLanHost = wildcardListen ? unwrapHost(lanHost ?? '') : '';
  const lanOrigin = cleanLanHost ? `${scheme}://${urlHost(cleanLanHost)}:${safePort}` : undefined;

  return [
    {
      id: 'openai',
      name: 'OpenAI',
      description: translate(getCurrentLocale(), 'kernel.access.openaiDescription'),
      baseUrl: `${origin}/v1`,
      lanBaseUrl: lanOrigin ? `${lanOrigin}/v1` : undefined,
      wildcardListen,
    },
    {
      id: 'claude',
      name: 'Claude',
      description: translate(getCurrentLocale(), 'kernel.access.claudeDescription'),
      baseUrl: origin,
      lanBaseUrl: lanOrigin,
      wildcardListen,
    },
    {
      id: 'gemini',
      name: 'Gemini',
      description: translate(getCurrentLocale(), 'kernel.access.geminiDescription'),
      baseUrl: origin,
      lanBaseUrl: lanOrigin,
      wildcardListen,
    },
  ];
}
