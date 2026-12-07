import { invoke } from './platform';

export const getLanIpv4 = async (): Promise<string | null> => {
  const detected = await invoke<unknown>('get_lan_ipv4');
  const candidate = typeof detected === 'string'
    ? detected
    : Array.isArray(detected)
      ? detected.find((item): item is string => typeof item === 'string')
      : null;
  const value = candidate?.trim();
  return value ? value : null;
};
