import type { AppState, MediaItem, TagRule, TagTree } from "../shared/protocol";
import { sortedRules } from "./format";

/** Reveal a focused card without hiding it behind the floating camera controls. */
export function mapFocusOffset(offset: { x: number; y: number }, card: { x: number; y: number; width: number; height: number }, viewport: { width: number; height: number }) {
  const reveal = (position: number, start: number, length: number, available: number) => {
    const first = position + start;
    if (first < 12) return 12 - start;
    if (first + length > available - 12) return Math.max(12, available - 12 - length) - start;
    return position;
  };
  return { x: reveal(offset.x, card.x, card.width, viewport.width), y: reveal(offset.y, card.y, card.height, viewport.height) };
}

/** The controller invalidates media/metadata inputs; playback needs no array scan. */
export function mapProjectionKey(state: AppState): string {
  return JSON.stringify([state.projectGeneration, state.mapRevision]);
}

/** Keep sibling groups independent of scan order, with unassigned videos last. */
export function groupMapVideos(videos: readonly MediaItem[], rules: TagRule[], dimension: TagTree): [number | undefined, MediaItem[]][] {
  const groups = new Map<number | undefined, MediaItem[]>();
  for (const video of videos) {
    const value = video.assignments[dimension]?.at(-1);
    const group = groups.get(value) ?? [];
    group.push(video);
    groups.set(value, group);
  }
  return [...sortedRules(rules, dimension).map((rule) => rule.id), undefined]
    .filter((value) => groups.has(value))
    .map((value) => [value, groups.get(value)!]);
}
