import { remoteCpaJa } from './remoteCpa';
import { acpJa } from './acp';
import { routingJa } from './locales/routing';
import type { MessageKey } from './locales/zh-CN';
import { easyModeJa } from './easyMode';
import { homeJa } from './home';
import { authFileListJa } from './authFileList';
import { autoUpdateJa } from './autoUpdate';
import { themeDiyJa } from './themeDiy';
import { agentSystemPromptsJa } from './agentSystemPrompts';
import { accountSwitchJa } from './accountSwitch';
import { uiPrimitivesJa } from './uiPrimitives';
import { rankingJa } from './ranking';
import { coreJa } from './locales/coreMessages';

export const jaOverrides: Record<MessageKey, string> = {
  ...acpJa,
  ...remoteCpaJa,
  ...autoUpdateJa,
  ...agentSystemPromptsJa,
  ...accountSwitchJa,
  ...uiPrimitivesJa,
  ...rankingJa,
  ...routingJa,
  ...themeDiyJa,
  ...homeJa,
  ...authFileListJa,
  ...easyModeJa,
  ...coreJa,
};
