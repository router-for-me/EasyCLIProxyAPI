import { invoke } from './platform';
import type { AgentClientId } from './agents';

export type WslUserDirectory = { name: string; directory: string; exists: boolean };
export type WslDistribution = { name: string; users: WslUserDirectory[] };
export type AgentEnvironmentOptions = { supported: boolean; defaultDirectory: string; distributions: WslDistribution[] };

export const getAgentEnvironmentOptions = (client: AgentClientId) =>
  invoke<AgentEnvironmentOptions>('get_agent_environment_options', { client });

export function parseWslDirectory(directory: string): { distro: string; user: string | null } | null {
  const match = directory.replace(/\//g, '\\').replace(/^\\\\\?\\UNC\\/i, '\\\\')
    .match(/^\\\\(?:wsl\$|wsl\.localhost)\\([^\\]+)(?:\\|$)(.*)/i);
  if (!match) return null;
  const home = match[2].match(/^home\\([^\\]+)(?:\\|$)/);
  return { distro: match[1], user: home?.[1] ?? (/^root(?:\\|$)/.test(match[2]) ? 'root' : null) };
}
