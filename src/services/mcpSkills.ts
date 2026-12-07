import { invoke } from './platform';

export type McpTransport = 'stdio' | 'sse' | 'http';
export type SkillSource = 'openclaw' | 'project' | 'workshop' | 'custom';
export type ImportResult = { added: number; updated: number; skipped: number; errors: string[] };

export type McpServer = {
  id: string; name: string; transport: McpTransport; command: string | null; args: string[];
  env: Record<string, string>; url: string | null; headers: Record<string, string>;
  enabled: boolean; description: string | null;
};

export type SkillEntry = {
  id: string; name: string; description: string; path: string; root: string;
  source: SkillSource; enabled: boolean; fileCount: number;
};

const MISSING_CMD_PATTERNS = ['not implemented', 'unknown command', 'cannot find command'] as const;

export const errorMessage = (error: unknown): string => (error instanceof Error ? error.message : String(error));
export const isPreviewCommandMissing = (error: unknown): boolean => {
  const lower = errorMessage(error).toLowerCase();
  return MISSING_CMD_PATTERNS.some((p) => lower.includes(p));
};
export const isBackendMissingError = (error: unknown): boolean =>
  isPreviewCommandMissing(error) || errorMessage(error).toLowerCase().includes('not found');

export const createEmptyMcpServer = (): McpServer => ({
  id: '', name: '', transport: 'stdio', command: '', args: [], env: {}, url: '', headers: {}, enabled: true, description: '',
});

export const listMcpServers = () => invoke<McpServer[]>('list_mcp_servers');
export const saveMcpServer = (server: McpServer) => invoke<void>('save_mcp_server', { server });
export const deleteMcpServer = (id: string) => invoke<void>('delete_mcp_server', { id });
export const setMcpServerEnabled = (id: string, enabled: boolean) => invoke<void>('set_mcp_server_enabled', { id, enabled });
export const importMcpServersJson = (raw: string) => invoke<ImportResult>('import_mcp_servers_json', { raw });
export const exportMcpServersJson = () => invoke<string>('export_mcp_servers_json');
export const listSkills = () => invoke<SkillEntry[]>('list_skills');
export const setSkillEnabled = (path: string, enabled: boolean) => invoke<void>('set_skill_enabled', { path, enabled });
export const openMcpSkillsDirectory = () => invoke<void>('open_mcp_skills_directory');

export async function getSkillDetail(path: string): Promise<string> {
  const res = await invoke<string | { content?: string; markdown?: string; body?: string }>('get_skill_detail', { path });
  return typeof res === 'string' ? res : res?.content ?? res?.markdown ?? res?.body ?? '';
}
