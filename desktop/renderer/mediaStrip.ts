/** Fixed filmstrip cell geometry; keep it aligned with .strip-cell in styles.css. */
export const STRIP_ITEM_WIDTH = 136;
export const STRIP_ITEM_GAP = 4;
export const STRIP_STEP = STRIP_ITEM_WIDTH + STRIP_ITEM_GAP;
const OVERSCAN = 3;

export function stripWidth(count: number): number {
  return Math.max(0, count * STRIP_STEP - STRIP_ITEM_GAP);
}

export function stripWindow(count: number, viewportWidth: number, scrollLeft: number) {
  // Keep initial/hidden renders bounded until ResizeObserver supplies a width.
  const width = Number.isFinite(viewportWidth) && viewportWidth > 0 ? viewportWidth : 560;
  const maximum = Math.max(0, stripWidth(count) - width);
  const left = Math.max(0, Math.min(maximum, Number.isFinite(scrollLeft) ? scrollLeft : 0));
  return {
    start: Math.max(0, Math.floor(left / STRIP_STEP) - OVERSCAN),
    end: Math.min(count, Math.ceil((left + width) / STRIP_STEP) + OVERSCAN),
  };
}

export function revealStripItem(position: number, count: number, width: number, scrollLeft: number): number {
  const maximum = Math.max(0, stripWidth(count) - Math.max(0, width));
  const current = Math.max(0, Math.min(maximum, scrollLeft));
  if (position < 0 || position >= count || width <= 0) return current;
  const start = position * STRIP_STEP;
  const end = start + STRIP_ITEM_WIDTH;
  return Math.max(0, Math.min(maximum, start < current ? start : end > current + width ? end - width : current));
}
