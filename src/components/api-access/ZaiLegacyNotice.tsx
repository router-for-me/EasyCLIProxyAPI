import { memo, useState } from 'react';
import { FloatingNotice } from '../../appNotice';
import { selectedRemoteEndpoint } from '../../services/remoteCpa';
import { isLegacyZaiCodingPlan } from '../../services/zaiQuota';

export const ZaiLegacyNotice = memo(function ZaiLegacyNotice({ groups }: { groups: Record<string, unknown>[] }) {
  const key = `ecpa.zai-responses-notice.v1:${selectedRemoteEndpoint() ?? 'local'}`;
  const [dismissed, setDismissed] = useState(() => {
    try { return localStorage.getItem(key) === 'dismissed'; } catch { return false; }
  });

  if (dismissed || !groups.some(isLegacyZaiCodingPlan)) return null;
  return <FloatingNotice
    notice={{ owner: 'zai-responses', tone: 'info', message: { key: 'apiAccess.zai.legacyNotice' } }}
    duration={0}
    onDismissStart={() => {
      try { localStorage.setItem(key, 'dismissed'); } catch {}
    }}
    onDismiss={() => setDismissed(true)}
  />;
});
