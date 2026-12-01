/**
 * Pure geometric layout for the live routing topology: a deterministic function
 * of the plane width, the nodes in each column (client, model, credential), and
 * the links between them. Cards are positioned by transform and SVG lanes are
 * drawn from the exact same coordinates, so nothing is measured back from DOM.
 *
 * Models hold the fixed vertical centre. Clients gather toward the models they
 * call and credentials fan out from theirs, with opposite quiet-side lean so a
 * single chain reads as one diagonal sweep and the two sides never mirror.
 * Every card keeps a full row pitch apart, every lane has a minimum vertical
 * bend so no link reads as a flat horizontal rail, and the plane keeps one
 * fixed height regardless of traffic so content underneath never shifts.
 */

export type RoutingColumn = 'client' | 'model' | 'target';

/** Maximum cards per column; plane height is sized for the tallest stack of four. */
export const MAX_ROUTING_ROWS = 4;

/** Below this width, cards collapse to icon-only tiles so all three columns keep their lanes. */
export const COMPACT_MAP_WIDTH = 480;

const MAX_CARD_WIDTH = 248;
/** Vertical breathing room above and below the cards (also holds outer card breath lift). */
const PAD_Y = 16;
/** Clients gather toward the models' centre; credentials fan out away from it. */
const CLIENT_FAN = 0.85;
const TARGET_FAN = 1.5;
/** How far an outer card leans off its model anchor (in rows) before spacing is resolved. */
const CLIENT_LEAN = 0.35;
const TARGET_LEAN = 0.45;
/** A lane whose endpoints are closer than this share of a row reads as a flat rail. */
const MIN_BEND_ROWS = 0.3;
/**
 * Outer column span in rows beyond one card. Four cards need three pitches; the
 * extra row lets a full outer column sit half a row off a full stack of models
 * so every lane keeps its S-curve bend.
 */
const OUTER_SPAN_ROWS = 4;

/** Horizontal inset between outer columns and the plane edges. */
export function planeInsetFor(width: number): number {
  return width < COMPACT_MAP_WIDTH ? 8 : width < 760 ? 16 : 28;
}

export interface RoutingMetrics {
  isCompact: boolean;
  cardWidth: number;
  cardHeight: number;
  /** Concentric mark well inside the card (4px inset). */
  tile: number;
  /** One row pitch: card height plus vertical gap. */
  pitch: number;
  planeHeight: number;
  /** Left edge x-coordinate of each column. */
  columnX: Record<RoutingColumn, number>;
}

export function routingMetrics(width: number): RoutingMetrics {
  const isCompact = width < COMPACT_MAP_WIDTH;
  const cardHeight = isCompact ? 40 : 48;
  const tile = cardHeight - 8;
  const pitch = cardHeight + (isCompact ? 10 : 12);
  const inset = planeInsetFor(width);
  const usable = Math.max(0, width - 2 * inset);
  // Lanes need a minimum horizontal run to bend; cards narrow before the run collapses.
  const minRun = width < 760 ? 52 : 88;
  const cardWidth = isCompact ? cardHeight : Math.max(0, Math.min(MAX_CARD_WIDTH, (usable - 2 * minRun) / 3));
  const step = (usable - cardWidth) / 2;
  const planeHeight = Math.round(OUTER_SPAN_ROWS * pitch + cardHeight + 2 * PAD_Y);
  return {
    isCompact,
    cardWidth,
    cardHeight,
    tile,
    pitch,
    planeHeight,
    columnX: {
      client: inset,
      model: inset + Math.max(0, step),
      target: inset + Math.max(0, 2 * step),
    },
  };
}

export interface RoutingLayoutInput {
  width: number;
  /** Ordered node ids per column, top to bottom. */
  columns: Record<RoutingColumn, readonly string[]>;
  links: ReadonlyArray<readonly [string, string]>;
}

/** Top-left corner of each card inside the plane. */
export type RoutingLayout = Map<string, { x: number; y: number }>;

/**
 * Constrained least-squares column placement (Pool Adjacent Violators in
 * gap-adjusted space): places centres as close to `desired` as possible in the
 * given order, separated by at least `gap` and clamped within `[low, high]`.
 */
export function spreadColumn(desired: readonly number[], gap: number, low: number, high: number): number[] {
  const count = desired.length;
  if (count === 0) return [];
  if (count > 1 && (count - 1) * gap > high - low) {
    return desired.map((_, index) => low + (index * (high - low)) / (count - 1));
  }
  const top = high - (count - 1) * gap;
  const blocks: Array<{ sum: number; size: number }> = [];
  desired.forEach((value, index) => {
    blocks.push({ sum: value - index * gap, size: 1 });
    while (blocks.length > 1) {
      const last = blocks[blocks.length - 1];
      const previous = blocks[blocks.length - 2];
      if (previous.sum / previous.size <= last.sum / last.size) break;
      previous.sum += last.sum;
      previous.size += last.size;
      blocks.pop();
    }
  });
  const placed: number[] = [];
  for (const block of blocks) {
    const mean = Math.min(top, Math.max(low, block.sum / block.size));
    for (let index = 0; index < block.size; index += 1) {
      placed.push(mean + placed.length * gap);
    }
  }
  return placed;
}

export function computeRoutingLayout({ width, columns, links }: RoutingLayoutInput): RoutingLayout {
  const metrics = routingMetrics(width);
  const { cardHeight, pitch, planeHeight, columnX } = metrics;
  const centre = planeHeight / 2;
  const low = PAD_Y + cardHeight / 2;
  const high = planeHeight - PAD_Y - cardHeight / 2;

  // Fixed centre stack for models.
  const y = new Map<string, number>();
  columns.model.forEach((id, index) => {
    y.set(id, centre + (index - (columns.model.length - 1) / 2) * pitch);
  });

  const linked = new Map<string, number[]>();
  for (const [from, to] of links) {
    const model = y.has(from) ? from : y.has(to) ? to : undefined;
    const other = model === from ? to : from;
    if (model === undefined || other === model) continue;
    let list = linked.get(other);
    if (!list) {
      list = [];
      linked.set(other, list);
    }
    list.push(y.get(model)!);
  }

  const minBend = MIN_BEND_ROWS * pitch;
  const place = (ids: readonly string[], fan: number, lean: number, quietSide: 1 | -1) => {
    const anchors = ids.map((id, index) => {
      const ys = linked.get(id);
      return ys && ys.length > 0
        ? ys.reduce((sum, value) => sum + value, 0) / ys.length
        : centre + (index - (ids.length - 1) / 2) * pitch;
    });
    const desired = ids.map((_, index) => {
      const anchor = anchors[index];
      const group = anchors
        .map((other, otherIndex) => [other, otherIndex] as const)
        .filter(([other]) => Math.abs(other - anchor) < 0.5);
      const rank = group.findIndex(([, otherIndex]) => otherIndex === index);
      const offset = anchor - centre;
      const side = Math.abs(offset) > 0.5 ? Math.sign(offset) : quietSide;
      const straddle = (rank - (group.length - 1) / 2) * pitch;
      const leanBy = group.length % 2 === 1 ? side * lean * pitch : 0;
      return centre + offset * fan + straddle + leanBy;
    });

    const closest = (index: number, value: number) =>
      (linked.get(ids[index]) ?? []).reduce(
        (best, modelY) => (Math.abs(modelY - value) < Math.abs(best - value) ? modelY : best),
        Infinity,
      );

    let placed = spreadColumn(desired, pitch, low, high);
    for (let pass = 0; pass < 6; pass += 1) {
      let isStraight = false;
      placed.forEach((value, index) => {
        const nearest = closest(index, value);
        if (!Number.isFinite(nearest) || Math.abs(nearest - value) >= minBend - 0.5) return;
        isStraight = true;
        const roomAbove = index === 0 ? value - low : value - placed[index - 1] - pitch;
        const roomBelow = index === placed.length - 1 ? high - value : placed[index + 1] - value - pitch;
        const leaning =
          Math.abs(value - nearest) > 0.5
            ? Math.sign(value - nearest)
            : Math.sign(desired[index] - nearest) || quietSide;
        const roomOf = (direction: number) => (direction < 0 ? roomAbove : roomBelow);
        const side = roomOf(leaning) >= minBend || roomOf(leaning) >= roomOf(-leaning) ? leaning : -leaning;
        desired[index] = nearest + side * minBend * 1.3;
      });
      if (!isStraight) break;
      placed = spreadColumn(desired, pitch, low, high);
    }

    const leastBend = (values: number[]) =>
      values.reduce((least, value, index) => Math.min(least, Math.abs(closest(index, value) - value)), Infinity);
    if (leastBend(placed) < minBend - 0.5) {
      let best = placed;
      for (let step = 1; step <= 12; step += 1) {
        for (const direction of [quietSide, -quietSide]) {
          const shift = (direction * step * pitch) / 12;
          if (placed[0] + shift < low - 0.5 || placed[placed.length - 1] + shift > high + 0.5) continue;
          const shifted = placed.map((value) => value + shift);
          if (leastBend(shifted) > leastBend(best) + 0.5) best = shifted;
        }
      }
      placed = best;
    }

    ids.forEach((id, index) => y.set(id, placed[index]));
  };

  place(columns.client, CLIENT_FAN, CLIENT_LEAN, -1);
  place(columns.target, TARGET_FAN, TARGET_LEAN, 1);

  const layout: RoutingLayout = new Map();
  for (const column of ['client', 'model', 'target'] as const) {
    for (const id of columns[column]) {
      layout.set(id, {
        x: Math.round(columnX[column]),
        y: Math.round((y.get(id) ?? centre) - cardHeight / 2),
      });
    }
  }
  return layout;
}

interface Point {
  x: number;
  y: number;
}

/** Horizontal-tangent cubic Bezier S-curve connecting two column edges. */
export function linkCurve(from: Point, to: Point): string {
  const dx = (to.x - from.x) * 0.5;
  return `M ${from.x.toFixed(1)} ${from.y.toFixed(1)} C ${(from.x + dx).toFixed(1)} ${from.y.toFixed(1)}, ${(to.x - dx).toFixed(1)} ${to.y.toFixed(1)}, ${to.x.toFixed(1)} ${to.y.toFixed(1)}`;
}

/** S-curve from a card's right midpoint to the neighbouring card's left midpoint. */
export function laneBetween(from: Point, to: Point, metrics: RoutingMetrics): string {
  const half = metrics.cardHeight / 2;
  return linkCurve(
    { x: from.x + metrics.cardWidth, y: from.y + half },
    { x: to.x, y: to.y + half },
  );
}

/** Evaluates a CSS `cubic-bezier(x1, y1, x2, y2)` easing curve via bisection. */
export function easingOf(easing: string): (progress: number) => number {
  const values = easing.match(/-?\d*\.?\d+/g)?.map(Number);
  if (!values || values.length !== 4) return (progress) => progress;
  const [x1, y1, x2, y2] = values;
  const at = (a: number, b: number, t: number) =>
    3 * a * t * (1 - t) ** 2 + 3 * b * t ** 2 * (1 - t) + t ** 3;
  return (progress) => {
    if (progress <= 0) return 0;
    if (progress >= 1) return 1;
    let low = 0;
    let high = 1;
    let t = progress;
    for (let step = 0; step < 20; step += 1) {
      t = (low + high) / 2;
      if (at(x1, x2, t) < progress) low = t;
      else high = t;
    }
    return at(y1, y2, t);
  };
}
