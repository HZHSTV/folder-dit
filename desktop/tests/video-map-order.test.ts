import assert from "node:assert/strict";
import test from "node:test";
import type { MediaItem, TagRule, TagTree } from "../shared/protocol";
import { groupMapVideos } from "../renderer/videoMap";

test("map groups follow label hierarchy and order regardless of scan or grouping order", () => {
  const rule = (id: number, tree: TagTree, name: string, order: number, parent: number | null = null): TagRule =>
    ({ id, tree, name, order, parent, shortcut: null, ignoreShortMedia: null });
  const rules = [rule(1, "category", "Swimming", 1), rule(2, "category", "100m", 0, 3), rule(3, "category", "Running", 0),
    rule(4, "shot", "Day 2", 1), rule(5, "shot", "Day 1", 0)];
  const video = (index: number, category: number[], shot: number[]): MediaItem =>
    ({ index, assignments: { category, shot } } as MediaItem);
  const videos = [video(0, [], []), video(1, [1], [4]), video(2, [3, 2], [5]), video(3, [3], [5]), video(4, [1], [5])];
  for (const media of [videos, [...videos].reverse()]) {
    assert.deepEqual(groupMapVideos(media, rules, "category").map(([id]) => id), [3, 2, 1, undefined]);
    assert.deepEqual(groupMapVideos(media, rules, "shot").map(([id]) => id), [5, 4, undefined]);
    const sports = groupMapVideos(media, rules, "category");
    assert.deepEqual(groupMapVideos(sports.find(([id]) => id === 1)![1], rules, "shot").map(([id]) => id), [5, 4]);
    const days = groupMapVideos(media, rules, "shot");
    assert.deepEqual(groupMapVideos(days.find(([id]) => id === 5)![1], rules, "category").map(([id]) => id), [3, 2, 1]);
    assert.deepEqual(sports.at(-1)![1].map((v) => v.index), [0]);
  }
});
