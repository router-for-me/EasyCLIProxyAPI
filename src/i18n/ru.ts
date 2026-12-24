import { homeRu } from './home';
import { remoteCpaRu } from './remoteCpa';
import { acpRu } from './acp';
import type { MessageKey } from './locales/zh-CN';
import { routingRu } from './locales/routing';
import { autoUpdateRu } from './autoUpdate';
import { agentSystemPromptsRu } from './agentSystemPrompts';
import { accountSwitchRu } from './accountSwitch';
import { uiPrimitivesRu } from './uiPrimitives';
import { rankingRu } from './ranking';
import { coreRu } from './locales/coreMessages';

export const ru: Record<MessageKey, string> = {
  ...acpRu,
  ...remoteCpaRu,
  ...homeRu,
  ...autoUpdateRu,
  ...agentSystemPromptsRu,
  ...accountSwitchRu,
  ...uiPrimitivesRu,
  ...rankingRu,
  ...routingRu,
  ...coreRu,
};
