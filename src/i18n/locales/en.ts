import { remoteCpaEn } from '../remoteCpa';
import { routingEn } from './routing';
import type { MessageKey } from './zh-CN';
import { easyModeEn } from '../easyMode';
import { homeEn } from '../home';
import { authFileListEn } from '../authFileList';
import { autoUpdateEn } from '../autoUpdate';
import { themeDiyEn } from '../themeDiy';
import { acpEn } from '../acp';
import { agentSystemPromptsEn } from '../agentSystemPrompts';
import { accountSwitchEn } from '../accountSwitch';
import { uiPrimitivesEn } from '../uiPrimitives';
import { rankingEn } from '../ranking';
import { coreEn } from './coreMessages';

export const en: Record<MessageKey, string> = {
  ...remoteCpaEn,
  ...autoUpdateEn,
  ...acpEn,
  ...agentSystemPromptsEn,
  ...accountSwitchEn,
  ...uiPrimitivesEn,
  ...rankingEn,
  ...routingEn,
  ...themeDiyEn,
  ...homeEn,
  ...authFileListEn,
  ...easyModeEn,
  ...coreEn,
};
