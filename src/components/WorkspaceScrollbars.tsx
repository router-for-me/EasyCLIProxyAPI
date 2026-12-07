import { useLayoutEffect, useRef, useState, type KeyboardEvent, type PointerEvent, type RefObject } from 'react';
import { createPortal } from 'react-dom';
import { useI18n } from '../i18n';
import { useOverlayOpen } from './useOverlayOpen';
import './WorkspaceScrollbars.css';

type Axis = 'vertical' | 'horizontal';
type ScrollMetrics = { top: number; left: number; width: number; height: number; scrollTop: number; scrollLeft: number; maxTop: number; maxLeft: number };

const EDGE = 12;
const MIN_THUMB = 24;
const LINE_STEP = 40;
const clamp = (value: number, max: number) => Math.min(Math.max(value, 0), max);

function readMetrics(viewport: HTMLElement): ScrollMetrics {
  const bounds = viewport.getBoundingClientRect();
  const style = getComputedStyle(viewport);
  const { clientWidth: width, clientHeight: height } = viewport;
  const maxTop = /^(auto|scroll)$/.test(style.overflowY) ? Math.max(0, viewport.scrollHeight - height) : 0;
  const maxLeft = /^(auto|scroll)$/.test(style.overflowX) ? Math.max(0, viewport.scrollWidth - width) : 0;
  return {
    top: bounds.top + viewport.clientTop, left: bounds.left + viewport.clientLeft, width, height,
    scrollTop: clamp(viewport.scrollTop, maxTop), scrollLeft: clamp(viewport.scrollLeft, maxLeft), maxTop, maxLeft,
  };
}

function useScrollMetrics(viewportRef: RefObject<HTMLDivElement | null>) {
  const [metrics, setMetrics] = useState<ScrollMetrics | null>(null);
  useLayoutEffect(() => {
    const viewport = viewportRef.current;
    if (!viewport) return;
    let frame = 0;
    let content: Element | null = null;
    const measure = () => {
      frame = 0;
      const next = readMetrics(viewport);
      setMetrics((prev) => (prev && (Object.keys(next) as (keyof ScrollMetrics)[]).every((k) => prev[k] === next[k]) ? prev : next));
    };
    const schedule = () => { if (!frame) frame = window.requestAnimationFrame(measure); };
    const resize = new ResizeObserver(schedule);
    const observeContent = () => {
      const next = viewport.firstElementChild;
      if (content === next) return;
      if (content) resize.unobserve(content);
      content = next;
      if (content) resize.observe(content);
    };
    const changes = new MutationObserver(() => { observeContent(); schedule(); });
    changes.observe(viewport, { subtree: true, childList: true, attributes: true, attributeFilter: ['style', 'open', 'hidden'] });
    resize.observe(viewport);
    observeContent();
    viewport.addEventListener('scroll', schedule, { passive: true });
    viewport.addEventListener('load', schedule, true);
    window.addEventListener('resize', schedule);
    window.addEventListener('scroll', schedule, { passive: true });
    measure();
    return () => {
      changes.disconnect(); resize.disconnect();
      viewport.removeEventListener('scroll', schedule);
      viewport.removeEventListener('load', schedule, true);
      window.removeEventListener('resize', schedule);
      window.removeEventListener('scroll', schedule);
      if (frame) window.cancelAnimationFrame(frame);
    };
  }, [viewportRef]);
  return metrics;
}

function ScrollTrack({ axis, label, viewportRef, viewportId, viewportSize, trackSize, position, range }: {
  axis: Axis; label: string; viewportRef: RefObject<HTMLDivElement | null>; viewportId: string;
  viewportSize: number; trackSize: number; position: number; range: number;
}) {
  const vertical = axis === 'vertical';
  const thumbSize = Math.min(trackSize, Math.max(MIN_THUMB, (trackSize * viewportSize) / (viewportSize + range)));
  const travel = trackSize - thumbSize;
  const offset = (position / range) * travel;
  const drag = useRef<{ pointerId: number; offset: number } | null>(null);
  const [dragging, setDragging] = useState(false);

  const pointerPos = (e: PointerEvent<HTMLDivElement>) => {
    const b = e.currentTarget.getBoundingClientRect();
    return vertical ? e.clientY - b.top : e.clientX - b.left;
  };
  const currentPos = () => (vertical ? viewportRef.current?.scrollTop : viewportRef.current?.scrollLeft) ?? 0;
  const scrollTo = (val: number) => {
    const next = clamp(val, range);
    viewportRef.current?.scrollTo(vertical ? { top: next, behavior: 'instant' } : { left: next, behavior: 'instant' });
  };
  const startDrag = (e: PointerEvent<HTMLDivElement>) => {
    if (e.button !== 0 || !e.isPrimary) return;
    e.preventDefault(); e.currentTarget.focus({ preventScroll: true });
    const ptr = pointerPos(e);
    if (ptr < offset || ptr > offset + thumbSize) { scrollTo(currentPos() + (ptr < offset ? -viewportSize : viewportSize)); return; }
    if (!travel) return;
    e.currentTarget.setPointerCapture(e.pointerId);
    drag.current = { pointerId: e.pointerId, offset: ptr - offset };
    setDragging(true);
  };
  const endDrag = (e: PointerEvent<HTMLDivElement>) => {
    if (drag.current?.pointerId !== e.pointerId) return;
    drag.current = null; setDragging(false);
    if (e.currentTarget.hasPointerCapture(e.pointerId)) e.currentTarget.releasePointerCapture(e.pointerId);
  };
  const keyScroll = (e: KeyboardEvent<HTMLDivElement>) => {
    const cur = currentPos();
    const next = e.key === 'Home' ? 0 : e.key === 'End' ? range : e.key === 'PageUp' ? cur - viewportSize
      : e.key === 'PageDown' ? cur + viewportSize
      : e.key === (vertical ? 'ArrowUp' : 'ArrowLeft') ? cur - LINE_STEP
      : e.key === (vertical ? 'ArrowDown' : 'ArrowRight') ? cur + LINE_STEP : null;
    if (next !== null) { e.preventDefault(); scrollTo(next); }
  };

  return (
    <div
      className={`workspace-scrollbar workspace-scrollbar-${axis}`} role="scrollbar" tabIndex={0}
      aria-controls={viewportId} aria-label={label} aria-orientation={axis} aria-valuemin={0} aria-valuemax={range} aria-valuenow={Math.round(position)}
      data-dragging={dragging || undefined} style={vertical ? { height: trackSize, width: EDGE } : { width: trackSize, height: EDGE }}
      onPointerDown={startDrag} onPointerMove={(e) => { if (drag.current?.pointerId === e.pointerId && travel) scrollTo(((pointerPos(e) - drag.current.offset) / travel) * range); }}
      onPointerUp={endDrag} onPointerCancel={endDrag} onLostPointerCapture={endDrag} onKeyDown={keyScroll}
    >
      <div className="workspace-scrollbar-thumb" style={vertical ? { height: thumbSize, transform: `translateY(${offset}px)` } : { width: thumbSize, transform: `translateX(${offset}px)` }} />
    </div>
  );
}

export function WorkspaceScrollbars({ viewportRef, viewportId }: { viewportRef: RefObject<HTMLDivElement | null>; viewportId: string }) {
  const { t } = useI18n();
  const modalOpen = useOverlayOpen('modal');
  const metrics = useScrollMetrics(viewportRef);
  const layerRef = useRef<HTMLDivElement>(null);
  const vertical = Boolean(metrics && metrics.width && metrics.height && metrics.maxTop);
  const horizontal = Boolean(metrics && metrics.width && metrics.height && metrics.maxLeft);

  useLayoutEffect(() => {
    const layer = layerRef.current;
    if (!layer) return;
    const wheel = (event: WheelEvent) => {
      const viewport = viewportRef.current;
      if (!viewport || event.ctrlKey) return;
      const line = event.deltaMode === WheelEvent.DOM_DELTA_LINE;
      const page = event.deltaMode === WheelEvent.DOM_DELTA_PAGE;
      const deltaX = event.deltaX || (event.shiftKey ? event.deltaY : 0);
      event.preventDefault();
      viewport.scrollBy({
        left: deltaX * (line ? LINE_STEP : page ? viewport.clientWidth : 1),
        top: (event.shiftKey && !event.deltaX ? 0 : event.deltaY) * (line ? LINE_STEP : page ? viewport.clientHeight : 1),
        behavior: 'instant',
      });
    };
    layer.addEventListener('wheel', wheel, { passive: false });
    return () => layer.removeEventListener('wheel', wheel);
  }, [viewportRef]);

  return createPortal(
    <div ref={layerRef} className="workspace-scrollbar-layer" hidden={modalOpen || (!vertical && !horizontal)}
      style={metrics ? { top: metrics.top, left: metrics.left, width: metrics.width, height: metrics.height } : undefined}>
      {!modalOpen && metrics ? (
        <>
          {vertical ? <ScrollTrack axis="vertical" label={t('app.workspace.scrollVertical')} viewportId={viewportId} viewportRef={viewportRef}
            viewportSize={metrics.height} trackSize={Math.max(0, metrics.height - (horizontal ? EDGE : 0))} position={metrics.scrollTop} range={metrics.maxTop} /> : null}
          {horizontal ? <ScrollTrack axis="horizontal" label={t('app.workspace.scrollHorizontal')} viewportId={viewportId} viewportRef={viewportRef}
            viewportSize={metrics.width} trackSize={Math.max(0, metrics.width - (vertical ? EDGE : 0))} position={metrics.scrollLeft} range={metrics.maxLeft} /> : null}
        </>
      ) : null}
    </div>,
    document.body,
  );
}
