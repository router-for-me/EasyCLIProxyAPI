import { memo, useEffect, useLayoutEffect, useRef, useState, type CSSProperties } from 'react';
import { computeRoutingLayout, laneBetween, routingMetrics } from './routingLayout';

const useIsomorphicLayoutEffect = typeof window !== 'undefined' ? useLayoutEffect : useEffect;

const COLUMNS = {
  client: ['client:a', 'client:b'],
  model: ['model:a', 'model:b', 'model:c'],
  target: ['auth:a', 'auth:b', 'auth:c'],
} as const;

const LINKS: ReadonlyArray<readonly [string, string]> = [
  ['client:a', 'model:a'],
  ['client:a', 'model:b'],
  ['client:b', 'model:c'],
  ['model:a', 'auth:a'],
  ['model:b', 'auth:b'],
  ['model:c', 'auth:c'],
  ['model:c', 'auth:b'],
];

const NAME_WIDTHS = [96, 120, 84, 108];
const SSR_FALLBACK_WIDTH = 960;

/**
 * Loading skeleton for the live routing map: laid out by the exact same
 * `computeRoutingLayout` geometry so the loaded topology lands where it stood
 * without shifting the panel height.
 */
export const RoutingMapSkeleton = memo(function RoutingMapSkeleton() {
  const planeRef = useRef<HTMLDivElement>(null);
  const [width, setWidth] = useState(() => (typeof window === 'undefined' ? SSR_FALLBACK_WIDTH : 0));

  useIsomorphicLayoutEffect(() => {
    const plane = planeRef.current;
    if (!plane) return undefined;
    const measure = () => {
      const next = Math.round(plane.getBoundingClientRect().width || plane.clientWidth || 0);
      if (next > 0) setWidth(next);
    };
    measure();
    if (typeof ResizeObserver === 'undefined') return undefined;
    const observer = new ResizeObserver((entries) => {
      const entryWidth = Math.round(entries[0]?.contentRect.width ?? plane.clientWidth ?? 0);
      if (entryWidth > 0) setWidth(entryWidth);
    });
    observer.observe(plane);
    return () => observer.disconnect();
  }, []);

  const effectiveWidth = width > 0 ? width : SSR_FALLBACK_WIDTH;
  const metrics = routingMetrics(effectiveWidth);
  const layout = computeRoutingLayout({ width: effectiveWidth, columns: COLUMNS, links: LINKS });

  return (
    <div
      className="live-routing-wire live-routing-map"
      data-testid="routing-skeleton"
      aria-hidden="true"
    >
      <div
        ref={planeRef}
        className={`live-routing-plane${metrics.isCompact ? ' live-routing-plane-compact' : ''}`}
        style={
          {
            height: metrics.planeHeight,
            '--tile-size': `${metrics.tile}px`,
            '--card-width': `${metrics.cardWidth}px`,
            '--card-height': `${metrics.cardHeight}px`,
          } as CSSProperties
        }
      >
        {width > 0 ? (
          <>
            <svg className="live-routing-lanes" aria-hidden="true">
              {LINKS.map(([from, to], index) => (
                <path
                  key={`${from}>${to}`}
                  className="live-routing-edge live-routing-lane-placeholder"
                  d={laneBetween(layout.get(from)!, layout.get(to)!, metrics)}
                  style={{ '--placeholder-row': index % 3 } as CSSProperties}
                />
              ))}
            </svg>
            {(['client', 'model', 'target'] as const).flatMap((stage) =>
              COLUMNS[stage].map((id, index) => {
                const point = layout.get(id)!;
                const lineWidth = Math.max(
                  36,
                  Math.min(NAME_WIDTHS[index % NAME_WIDTHS.length], metrics.cardWidth - metrics.tile - 32),
                );
                return (
                  <div
                    key={id}
                    className="live-routing-node live-routing-node-skeleton"
                    style={{ transform: `translate3d(${point.x}px, ${point.y}px, 0)` }}
                    aria-hidden="true"
                  >
                    <span
                      className="live-routing-skeleton-block live-routing-skeleton-tile"
                      style={{ '--placeholder-row': index + 1 } as CSSProperties}
                    />
                    <span className="live-routing-row-text">
                      <span
                        className="live-routing-skeleton-block live-routing-skeleton-line"
                        style={{ width: lineWidth, '--placeholder-row': index + 1 } as CSSProperties}
                      />
                      {!metrics.isCompact ? (
                        <span
                          className="live-routing-skeleton-block live-routing-skeleton-meta"
                          style={{ width: 48, '--placeholder-row': index + 1 } as CSSProperties}
                        />
                      ) : null}
                    </span>
                  </div>
                );
              }),
            )}
          </>
        ) : null}
      </div>
    </div>
  );
});
