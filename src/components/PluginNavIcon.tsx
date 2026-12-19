import { AppWindow } from 'lucide-react';
import { PluginLogo } from './ProviderLogo';

/** Sidebar icon for a plugin page: the plugin's own logo, or the generic window icon if it has none or it fails to load. */
export function PluginNavIcon({ logo, size }: { logo?: string; size: number }) {
  return <PluginLogo src={logo} size={size} className="nav-plugin-logo"
    fallback={<AppWindow size={size} strokeWidth={1.75} aria-hidden="true" />} />;
}
