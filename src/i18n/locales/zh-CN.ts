import { remoteCpaZhCN } from '../remoteCpa';
import { routingZhCN } from './routing';
import { easyModeZhCN } from '../easyMode';
import { homeZhCN } from '../home';
import { authFileListZhCN } from '../authFileList';
import { autoUpdateZhCN } from '../autoUpdate';
import { themeDiyZhCN } from '../themeDiy';
import { acpZhCN } from '../acp';
import { agentSystemPromptsZhCN } from '../agentSystemPrompts';
import { accountSwitchZhCN } from '../accountSwitch';
import { uiPrimitivesZhCN } from '../uiPrimitives';
import { rankingZhCN } from '../ranking';
import { coreZhCN } from './coreMessages';

export const zhCN: Record<string, string> = {
  ...remoteCpaZhCN,
  ...autoUpdateZhCN,
  ...acpZhCN,
  ...agentSystemPromptsZhCN,
  ...accountSwitchZhCN,
  ...uiPrimitivesZhCN,
  ...rankingZhCN,
  ...routingZhCN,
  ...themeDiyZhCN,
  ...homeZhCN,
  ...authFileListZhCN,
  ...easyModeZhCN,
  ...coreZhCN,
};

export type MessageKey = string;
