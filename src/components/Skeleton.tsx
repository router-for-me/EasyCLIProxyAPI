import type { CSSProperties } from 'react';
import './Skeleton.css';

export type SkeletonProps = {
  width?: number | string;
  height?: number | string;
  variant?: 'text' | 'rect' | 'circle';
  className?: string;
};

export function Skeleton({ width = '100%', height, variant = 'rect', className }: SkeletonProps) {
  const style: CSSProperties = {
    width,
    ...(height !== undefined ? { height } : {}),
  };
  const classes = [
    'ui-skeleton',
    variant === 'text' ? 'ui-skeleton-text' : '',
    variant === 'circle' ? 'ui-skeleton-circle' : '',
    className,
  ].filter(Boolean).join(' ');
  return <span className={classes} style={style} aria-hidden="true" />;
}

export function PageLoadingSkeleton({ label }: { label: string }) {
  return (
    <div className="ui-skeleton-page" aria-busy="true" aria-label={label}>
      <span className="sr-only">{label}</span>
      <div className="ui-skeleton-page-header">
        <Skeleton width={180} height={28} />
        <Skeleton width={120} height={32} />
      </div>
      <div className="ui-skeleton-page-grid">
        <div className="ui-skeleton-card">
          <Skeleton variant="text" width="42%" />
          <Skeleton height={28} width="65%" />
          <Skeleton variant="text" width="88%" />
        </div>
        <div className="ui-skeleton-card">
          <Skeleton variant="text" width="38%" />
          <Skeleton height={28} width="58%" />
          <Skeleton variant="text" width="82%" />
        </div>
        <div className="ui-skeleton-card">
          <Skeleton variant="text" width="46%" />
          <Skeleton height={28} width="60%" />
          <Skeleton variant="text" width="76%" />
        </div>
      </div>
      <div className="ui-skeleton-card">
        <Skeleton variant="text" width="32%" />
        <Skeleton height={120} />
      </div>
    </div>
  );
}

export type ResourceSkeletonProps = {
  label: string;
  rows?: number;
  variant?: 'rows' | 'cards';
  className?: string;
};

export function ResourceSkeleton({
  label,
  rows = 3,
  variant = 'rows',
  className,
}: ResourceSkeletonProps) {
  const items = Array.from({ length: Math.max(1, rows) }, (_, index) => index);
  const classes = [
    'ui-skeleton-resource',
    variant === 'cards' ? 'ui-skeleton-resource-cards' : 'ui-skeleton-resource-rows',
    className,
  ].filter(Boolean).join(' ');

  return (
    <div className={classes} role="status" aria-busy="true" aria-label={label}>
      <span className="sr-only">{label}</span>
      {items.map((index) =>
        variant === 'cards' ? (
          <div className="ui-skeleton-card" key={index}>
            <div className="ui-skeleton-row-head">
              <Skeleton variant="circle" width={28} height={28} />
              <Skeleton variant="text" width={index % 2 === 0 ? '48%' : '38%'} />
            </div>
            <Skeleton height={22} width={index % 2 === 0 ? '72%' : '60%'} />
            <Skeleton variant="text" width={index % 2 === 0 ? '86%' : '78%'} />
          </div>
        ) : (
          <div className="ui-skeleton-row" key={index}>
            <Skeleton variant="circle" width={32} height={32} />
            <div className="ui-skeleton-row-main">
              <Skeleton variant="text" width={index % 2 === 0 ? '34%' : '42%'} />
              <Skeleton variant="text" width={index % 2 === 0 ? '62%' : '54%'} />
            </div>
            <div className="ui-skeleton-row-actions">
              <Skeleton width={64} height={24} />
              <Skeleton width={28} height={28} />
            </div>
          </div>
        ),
      )}
    </div>
  );
}
