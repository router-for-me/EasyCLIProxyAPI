import type { ReactNode } from 'react';
import { PluginLogo } from './ProviderLogo';
import { findPluginLogo, resolveProviderIcon } from '../services/pluginLogos';
import type { PluginListEntry } from '../services/plugins';
import antigravityIcon from '../assets/icons/antigravity.svg';
import claudeIcon from '../assets/icons/claude.svg';
import codexIcon from '../assets/icons/codex.svg';
import copilotIcon from '../assets/icons/copilot.svg';
import devinIcon from '../assets/icons/devin.svg';
import geminiIcon from '../assets/icons/gemini.svg';
import grokIcon from '../assets/icons/grok.svg';
import kimiIcon from '../assets/icons/kimi-light.svg';
import metaIcon from '../assets/icons/meta.svg';
import vertexIcon from '../assets/icons/vertex.svg';
import zaiIcon from '../assets/icons/zai.svg';
import './ProviderPillStrip.css';

/** Built-in provider logos; plugin providers use the logo of the plugin that owns the credential. */
export const providerPillIcons: Record<string, string> = {
  antigravity: antigravityIcon,
  claude: claudeIcon,
  codex: codexIcon,
  copilot: copilotIcon,
  devin: devinIcon,
  gemini: geminiIcon,
  kimi: kimiIcon,
  meta: metaIcon,
  vertex: vertexIcon,
  xai: grokIcon,
  zai: zaiIcon,
};

/** Logos that must stay monochrome so they stay legible on dark surfaces. */
const monochromeIcons = new Set(['copilot', 'kimi', 'openai', 'xai']);

/** Logo of a provider tab: the built-in logo, else the owning plugin logo, else the generic plugin mark. */
export const providerPillIcon = (
  providerKey: string,
  pluginHint: string | undefined,
  plugins: readonly PluginListEntry[],
): ReactNode => {
  const resolved = resolveProviderIcon(providerKey, providerPillIcons, findPluginLogo(plugins, providerKey, pluginHint ?? ''));
  if (resolved.kind === 'builtin') {
    return <img
      src={resolved.src}
      alt=""
      data-provider={providerKey}
      data-monochrome={monochromeIcons.has(providerKey) ? 'true' : undefined}
      className={providerKey === 'devin' ? 'provider-pill-logo devin-logo' : 'provider-pill-logo'}
    />;
  }
  return <PluginLogo src={resolved.kind === 'plugin' ? resolved.src : ''} size={14} className="provider-pill-logo" />;
};

export type ProviderPillItem = {
  key: string;
  label: string;
  count: number;
  icon?: ReactNode;
  title?: string;
};

/**
 * Provider filter tabs shared by the credential and quota pages.
 * Selecting the active provider again returns to the "all" tab.
 */
export function ProviderPillStrip({
  items,
  value,
  onChange,
  allLabel,
  allCount,
  ariaLabel,
  className,
}: {
  items: readonly ProviderPillItem[];
  value: string;
  onChange: (key: string) => void;
  allLabel: string;
  allCount: number;
  ariaLabel: string;
  className?: string;
}) {
  return (
    <div className={['provider-pill-strip', className].filter(Boolean).join(' ')} role="group" aria-label={ariaLabel}>
      <button
        type="button"
        className="provider-pill"
        aria-pressed={value === 'all'}
        onClick={() => onChange('all')}
      >
        <span>{allLabel}</span>
        <span className="provider-pill-count">{allCount}</span>
      </button>
      {items.map((item) => (
        <button
          key={item.key}
          type="button"
          className="provider-pill"
          aria-pressed={value === item.key}
          title={item.title ?? item.label}
          onClick={() => onChange(value === item.key ? 'all' : item.key)}
        >
          {item.icon}
          <span>{item.label}</span>
          <span className="provider-pill-count">{item.count}</span>
        </button>
      ))}
    </div>
  );
}
