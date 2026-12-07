import { invokeAgentCommand as invoke } from './agents';

export interface ZCodeSubagentItem { name: string; description: string; filePath: string; model: string | null; thoughtLevel: string | null; tools: string[]; systemPrompt?: string | null; }
export interface ZCodeSubagentConfigSnapshot { defaultSubagentModel: string | null; defaultThoughtLevel: string | null; subagents: ZCodeSubagentItem[]; }
export type ZCodeSubagentConfigSaveRequest = ZCodeSubagentConfigSnapshot;

export const getZCodeSubagentConfig = (): Promise<ZCodeSubagentConfigSnapshot> => invoke('get_zcode_subagent_config');
export const saveZCodeSubagentConfig = (request: ZCodeSubagentConfigSaveRequest): Promise<ZCodeSubagentConfigSnapshot> => invoke('save_zcode_subagent_config', { request });
