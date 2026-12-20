import { AppWindow } from 'lucide-react';
import { PluginLogo } from './ProviderLogo';

export function PluginNavIcon({ logo, size, locked }: { logo?: string; size: number; locked: boolean }) {
  const fallback = <AppWindow size={size} strokeWidth={1.75} aria-hidden="true" />;
  // Cached navigation entries may still contain remote URLs after the core stops.
  if (locked) return fallback;
  return <PluginLogo src={logo} size={size} className="nav-plugin-logo" fallback={fallback} />;
}
