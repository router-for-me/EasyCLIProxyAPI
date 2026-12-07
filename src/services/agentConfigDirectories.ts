import type { AgentClientId } from './agents';
import { readJsonStorage, writeJsonStorage } from './storage';

export type AgentConfigDirectories = Partial<Record<AgentClientId, string>>;
const STORAGE_KEY = 'cpa-gui.agent-config-directory-overrides.v1';

export function readAgentConfigDirectories(): AgentConfigDirectories {
  const value = readJsonStorage<unknown>(STORAGE_KEY, null);
  if (!value || typeof value !== 'object' || Array.isArray(value)) return {};
  return Object.fromEntries(
    Object.entries(value)
      .filter((entry): entry is [string, string] => typeof entry[1] === 'string' && Boolean(entry[1].trim()))
      .map(([key, directory]) => [key, directory.trim()]),
  );
}

export const writeAgentConfigDirectories = (directories: AgentConfigDirectories): void => {
  writeJsonStorage(STORAGE_KEY, directories);
};
