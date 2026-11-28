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
