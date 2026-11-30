import { useEffect, useLayoutEffect, useRef, useState, type RefObject } from 'react';
import type { PresencePhase } from './usePresence';

const useIsomorphicLayoutEffect = typeof window !== 'undefined' ? useLayoutEffect : useEffect;

export const ROUTE_ENTER_MS = 220;
export const ROUTE_EXIT_MS = 160;
export const ROUTE_PRESENCE_MS = 240;
const EASE_OUT = 'cubic-bezier(0.16, 1, 0.3, 1)';
const EASE_IN = 'cubic-bezier(0.4, 0, 1, 1)';

export function prefersReducedMotion(): boolean {
  if (typeof window === 'undefined' || typeof window.matchMedia !== 'function') return false;
  return window.matchMedia('(prefers-reduced-motion: reduce)').matches;
}

export function usePrefersReducedMotion(): boolean {
  const [reduced, setReduced] = useState(prefersReducedMotion);
  useEffect(() => {
    if (typeof window === 'undefined' || typeof window.matchMedia !== 'function') return undefined;
    const media = window.matchMedia('(prefers-reduced-motion: reduce)');
    const onChange = () => setReduced(media.matches);
    setReduced(media.matches);
    media.addEventListener('change', onChange);
    return () => media.removeEventListener('change', onChange);
  }, []);
  return reduced;
}

function layoutTopWithin(element: HTMLElement, container: HTMLElement | null): number | undefined {
  const root = container ?? element.closest<HTMLElement>('[data-routing-map]');
  if (!root) return undefined;
  let top = 0;
  let node: HTMLElement | null = element;
  while (node && node !== root) {
    top += node.offsetTop;
    node = node.offsetParent as HTMLElement | null;
  }
  return node === root ? top : undefined;
}

export function useFlip(
  ref: RefObject<HTMLElement | null>,
  containerRef: RefObject<HTMLElement | null>,
  onMotion?: () => void,
) {
  const isReduced = usePrefersReducedMotion();
  const animationRef = useRef<Animation | undefined>(undefined);
  const topRef = useRef<number | undefined>(undefined);
  const onMotionRef = useRef(onMotion);
  useIsomorphicLayoutEffect(() => {
    onMotionRef.current = onMotion;
  });

  useIsomorphicLayoutEffect(() => {
    const element = ref.current;
    if (!element || typeof element.animate !== 'function') return;
    const top = layoutTopWithin(element, containerRef.current);
    if (top === undefined) return;
    const previous = topRef.current;
    topRef.current = top;
    if (isReduced) {
      animationRef.current?.cancel();
      return;
    }
    if (previous === undefined || Math.abs(previous - top) < 0.5) return;
    animationRef.current?.cancel();
    animationRef.current = element.animate(
      [{ transform: `translateY(${previous - top}px)` }, { transform: 'translateY(0)' }],
      { duration: ROUTE_PRESENCE_MS, easing: EASE_OUT, composite: 'add' },
    );
    onMotionRef.current?.();
  });

  useIsomorphicLayoutEffect(() => () => animationRef.current?.cancel(), []);
}

export function useRowMotion(
  ref: RefObject<HTMLElement | null>,
  containerRef: RefObject<HTMLElement | null>,
  {
    phase,
    away,
    delayMs = 0,
    onMotion,
  }: {
    phase: PresencePhase;
    away: string;
    delayMs?: number;
    onMotion?: () => void;
  },
) {
  const isReduced = usePrefersReducedMotion();
  const entranceRef = useRef<Animation | undefined>(undefined);
  const onMotionRef = useRef(onMotion);
  useIsomorphicLayoutEffect(() => {
    onMotionRef.current = onMotion;
  });

  useIsomorphicLayoutEffect(() => {
    const element = ref.current;
    if (!element || typeof element.animate !== 'function' || phase !== 'entering' || prefersReducedMotion()) {
      return undefined;
    }
    entranceRef.current = element.animate(
      [{ opacity: 0, transform: away }, { opacity: 1, transform: 'none' }],
      { duration: ROUTE_ENTER_MS, easing: EASE_OUT, delay: delayMs, fill: 'backwards' },
    );
    onMotionRef.current?.();
    return () => entranceRef.current?.cancel();
    // Only run entrance animation on initial mount of an entering row.
  }, []);

  useIsomorphicLayoutEffect(() => {
    if (isReduced) entranceRef.current?.cancel();
  }, [isReduced]);

  useIsomorphicLayoutEffect(() => {
    const element = ref.current;
    if (!element || typeof element.animate !== 'function' || phase !== 'exiting' || isReduced) {
      return undefined;
    }
    const animation = element.animate(
      [{ opacity: 1, transform: 'none' }, { opacity: 0, transform: away }],
      { duration: ROUTE_EXIT_MS, easing: EASE_IN, fill: 'forwards' },
    );
    onMotionRef.current?.();
    return () => animation.cancel();
  }, [phase, away, isReduced, ref]);

  useFlip(ref, containerRef, onMotion);
}

export function useLaneMotion(ref: RefObject<SVGGElement | null>, phase: PresencePhase, delayMs = 0) {
  const isReduced = usePrefersReducedMotion();
  const entranceRef = useRef<Animation | undefined>(undefined);

  useIsomorphicLayoutEffect(() => {
    const element = ref.current;
    if (!element || typeof element.animate !== 'function' || phase !== 'entering' || prefersReducedMotion()) {
      return undefined;
    }
    entranceRef.current = element.animate([{ opacity: 0 }, { opacity: 1 }], {
      duration: ROUTE_PRESENCE_MS,
      easing: EASE_OUT,
      delay: delayMs + ROUTE_ENTER_MS / 3,
      fill: 'backwards',
    });
    return () => entranceRef.current?.cancel();
  }, []);

  useIsomorphicLayoutEffect(() => {
    if (isReduced) entranceRef.current?.cancel();
  }, [isReduced]);

  useIsomorphicLayoutEffect(() => {
    const element = ref.current;
    if (!element || typeof element.animate !== 'function' || phase !== 'exiting' || isReduced) {
      return undefined;
    }
    const animation = element.animate([{ opacity: 1 }, { opacity: 0 }], {
      duration: ROUTE_EXIT_MS,
      easing: EASE_IN,
      fill: 'forwards',
    });
    return () => animation.cancel();
  }, [phase, isReduced, ref]);
}
