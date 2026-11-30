import assert from "node:assert/strict";
import test from "node:test";
import type { MediaItem, TagDimension, TagRule, TagTree } from "../shared/protocol";
import { nextUnmarkedDimension } from "../renderer/classification";

test("classification advances in open pane order, skipping assigned and empty panes", () => {
  const dimensions = (["category", "shot", "dimension:3", "dimension:4"] as TagTree[])
    .map((id, order): TagDimension => ({id, order, name: id}));
  const rules = dimensions.slice(0, 3).map((d, i): TagRule => ({
    id: i + 1, tree: d.id, order: 0, parent: null, name: "Tag", shortcut: null, ignoreShortMedia: null,
  }));
  const item = { assignments: { category: [1], shot: [2] } } as MediaItem;
  assert.equal(nextUnmarkedDimension(dimensions, rules, item, "category"), "dimension:3");
  assert.equal(nextUnmarkedDimension(dimensions, rules, item, "dimension:4"), "dimension:3");
  assert.equal(nextUnmarkedDimension(dimensions.filter((d) => d.id !== "dimension:3"), rules, item, "category"), undefined);
  item.assignments["dimension:3"] = [3];
  assert.equal(nextUnmarkedDimension(dimensions, rules, item, "dimension:3"), undefined);
});
