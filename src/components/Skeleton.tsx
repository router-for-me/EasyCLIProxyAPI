import type { CSSProperties } from 'react';
import './Skeleton.css';

export type SkeletonProps = { width?: number | string; height?: number | string; variant?: 'text' | 'rect' | 'circle'; className?: string };

export function Skeleton({ width = '100%', height, variant = 'rect', className }: SkeletonProps) {
  const style: CSSProperties = height !== undefined ? { width, height } : { width };
  const classes = ['ui-skeleton', variant !== 'rect' ? `ui-skeleton-${variant}` : '', className].filter(Boolean).join(' ');
  return <span className={classes} style={style} aria-hidden="true" />;
}

const PAGE_SKELETON_CARDS: ReadonlyArray<[string, string, string]> = [
  ['42%', '65%', '88%'], ['38%', '58%', '82%'], ['46%', '60%', '76%'],
];

export function PageLoadingSkeleton({ label }: { label: string }) {
  return (
    <div className="ui-skeleton-page" aria-busy="true" aria-label={label}>
      <span className="sr-only">{label}</span>
      <div className="ui-skeleton-page-header">
        <Skeleton width={180} height={28} />
        <Skeleton width={120} height={32} />
      </div>
      <div className="ui-skeleton-page-grid">
        {PAGE_SKELETON_CARDS.map(([w1, w2, w3], index) => (
          <div className="ui-skeleton-card" key={index}>
            <Skeleton variant="text" width={w1} />
            <Skeleton height={28} width={w2} />
            <Skeleton variant="text" width={w3} />
          </div>
        ))}
      </div>
      <div className="ui-skeleton-card">
        <Skeleton variant="text" width="32%" />
        <Skeleton height={120} />
      </div>
    </div>
  );
}

export type ResourceSkeletonProps = { label: string; rows?: number; variant?: 'rows' | 'cards'; className?: string };

export function ResourceSkeleton({ label, rows = 3, variant = 'rows', className }: ResourceSkeletonProps) {
  const items = Array.from({ length: Math.max(1, rows) }, (_, i) => i);
  const classes = ['ui-skeleton-resource', `ui-skeleton-resource-${variant}`, className].filter(Boolean).join(' ');
  return (
    <div className={classes} role="status" aria-busy="true" aria-label={label}>
      <span className="sr-only">{label}</span>
      {items.map((i) => variant === 'cards' ? (
        <div className="ui-skeleton-card" key={i}>
          <div className="ui-skeleton-row-head">
            <Skeleton variant="circle" width={28} height={28} />
            <Skeleton variant="text" width={i % 2 === 0 ? '48%' : '38%'} />
          </div>
          <Skeleton height={22} width={i % 2 === 0 ? '72%' : '60%'} />
          <Skeleton variant="text" width={i % 2 === 0 ? '86%' : '78%'} />
        </div>
      ) : (
        <div className="ui-skeleton-row" key={i}>
          <Skeleton variant="circle" width={32} height={32} />
          <div className="ui-skeleton-row-main">
            <Skeleton variant="text" width={i % 2 === 0 ? '34%' : '42%'} />
            <Skeleton variant="text" width={i % 2 === 0 ? '62%' : '54%'} />
          </div>
          <div className="ui-skeleton-row-actions">
            <Skeleton width={64} height={24} />
            <Skeleton width={28} height={28} />
          </div>
        </div>
      ))}
    </div>
  );
}
