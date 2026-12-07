import { remoteCpaPtBR } from '../remoteCpa';
import { routingPtBR } from './routing';
import type { MessageKey } from './zh-CN';
import { easyModePtBR } from '../easyMode';
import { homePtBR } from '../home';
import { authFileListPtBR } from '../authFileList';
import { autoUpdatePtBR } from '../autoUpdate';
import { themeDiyPtBR } from '../themeDiy';
import { acpPtBR } from '../acp';
import { agentSystemPromptsPtBR } from '../agentSystemPrompts';
import { accountSwitchPtBR } from '../accountSwitch';
import { uiPrimitivesPtBR } from '../uiPrimitives';
import { rankingPtBR } from '../ranking';
import { corePtBR } from './coreMessages';

export const ptBR: Record<MessageKey, string> = {
  ...remoteCpaPtBR,
  ...autoUpdatePtBR,
  ...acpPtBR,
  ...agentSystemPromptsPtBR,
  ...accountSwitchPtBR,
  ...uiPrimitivesPtBR,
  ...rankingPtBR,
  ...routingPtBR,
  ...themeDiyPtBR,
  ...homePtBR,
  ...authFileListPtBR,
  ...easyModePtBR,
  ...corePtBR,
};
