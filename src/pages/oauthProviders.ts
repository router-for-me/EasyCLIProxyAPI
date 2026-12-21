import antigravityIcon from '../assets/icons/antigravity.svg';
import claudeIcon from '../assets/icons/claude.svg';
import codexIcon from '../assets/icons/codex.svg';
import copilotIcon from '../assets/icons/copilot.svg';
import devinIcon from '../assets/icons/devin.svg';
import grokIcon from '../assets/icons/grok.svg';
import kimiIcon from '../assets/icons/kimi-light.svg';
import metaIcon from '../assets/icons/meta.svg';
import type { MessageKey } from '../i18n/resources';

export type OAuthProviderId = 'codex' | 'claude' | 'antigravity' | 'kimi' | 'xai' | 'devin' | 'copilot' | 'meta';
export const oauthProviders: readonly {
  id: OAuthProviderId; name: string; icon: string; monochrome?: boolean; devinLogo?: boolean; supportsCallback?: boolean; flowHintKey?: MessageKey;
}[] = [
  { id: 'codex', name: 'Codex OAuth', icon: codexIcon, supportsCallback: true },
  { id: 'claude', name: 'Claude OAuth', icon: claudeIcon, supportsCallback: true },
  { id: 'antigravity', name: 'Antigravity OAuth', icon: antigravityIcon, supportsCallback: true },
  { id: 'kimi', name: 'Kimi OAuth', icon: kimiIcon, monochrome: true },
  { id: 'xai', name: 'xAI OAuth', icon: grokIcon, monochrome: true, supportsCallback: true },
  { id: 'devin', name: 'Devin OAuth', icon: devinIcon, devinLogo: true, supportsCallback: true, flowHintKey: 'oauth.devinHint' },
  { id: 'copilot', name: 'GitHub Copilot OAuth', icon: copilotIcon, monochrome: true, flowHintKey: 'oauth.copilotHint' },
  { id: 'meta', name: 'Muse (Meta) OAuth', icon: metaIcon, flowHintKey: 'oauth.metaHint' },
];
