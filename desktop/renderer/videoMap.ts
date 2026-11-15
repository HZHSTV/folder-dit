import type { AppState, MediaItem, TagRule, TagTree } from "../shared/protocol";
import { sortedRules } from "./format";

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
