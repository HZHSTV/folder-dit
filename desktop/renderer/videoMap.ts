import type { AppState, MediaItem, TagRule, TagTree } from "../shared/protocol";
import { sortedRules } from "./format";

/** Snapshot arrays are recreated by playback polling. Key only the tree inputs. */
export function mapProjectionKey(state: AppState): string {
  return JSON.stringify([
    state.projectGeneration,
    state.dimensions.map(({ id, name, order }) => [id, name, order]),
    state.rules.map(({ id, tree, parent, name, order }) => [id, tree, parent, name, order]),
    state.items.filter((item) => item.mediaType === "video").map((item) => [
      item.index, item.mediaId, item.name, item.displayLabel, item.path,
      Object.entries(item.assignments).sort(([a], [b]) => a.localeCompare(b))
        .map(([dimension, path]) => [dimension, path?.at(-1)]),
    ]),
  ]);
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
