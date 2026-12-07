export type AgentLaunchDirectoryHistory = Record<string, string[]>;
export const MAX_AGENT_LAUNCH_DIRECTORY_HISTORY = 8;

const validDirectory = (value: unknown): value is string =>
  typeof value === 'string' && Boolean(value.trim()) && value.length <= 4096 && !/[\u0000-\u001f\u007f]/u.test(value);

export const parseAgentLaunchDirectoryHistory = (
  payload: string | null,
  clients: readonly string[],
): AgentLaunchDirectoryHistory => {
  if (!payload) return {};
  try {
    const parsed = JSON.parse(payload) as unknown;
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) return {};
    const source = parsed as Record<string, unknown>;
    const history: AgentLaunchDirectoryHistory = {};
    for (const client of clients) {
      const entries = source[client];
      if (!Array.isArray(entries)) continue;
      const normalized = [...new Set(entries.filter(validDirectory).map((dir) => dir.trim()))]
        .slice(0, MAX_AGENT_LAUNCH_DIRECTORY_HISTORY);
      if (normalized.length) history[client] = normalized;
    }
    return history;
  } catch {
    return {};
  }
};

export const rememberAgentLaunchDirectory = (
  history: AgentLaunchDirectoryHistory,
  client: string,
  directory: string,
): AgentLaunchDirectoryHistory => {
  const normalized = directory.trim();
  if (!validDirectory(normalized)) return history;
  const previous = history[client] ?? [];
  return {
    ...history,
    [client]: [normalized, ...previous.filter((item) => item !== normalized)].slice(0, MAX_AGENT_LAUNCH_DIRECTORY_HISTORY),
  };
};
