import assert from "node:assert/strict";
import test from "node:test";
import type { TagRule } from "../shared/protocol";
import { duplicateGroups, duplicateRule } from "../renderer/tagDuplicates";

const rule = (id: number, name: string, parent: number | null = null, tree: "category" | "shot" = "category"): TagRule =>
  ({ id, name, parent, tree, shortcut: null, order: 0, ignoreShortMedia: null });

test("duplicate detection respects tree, parent, trimmed names and ASCII case", () => {
  const rules = [rule(1, "Birds"), rule(2, " birds "), rule(3, "Birds", 1), rule(4, "Birds", null, "shot"), rule(5, "鸟类"), rule(6, " 鸟类 ")];
  assert.deepEqual(duplicateGroups(rules).map((group) => group.map((tag) => tag.id)), [[1, 2], [5, 6]]);
  assert.equal(duplicateRule(rule(0, "BIRDS"), rules)?.id, 1);
  assert.equal(duplicateRule(rule(3, "Birds", 1), rules), undefined);
  assert.equal(duplicateRule(rule(4, "Birds", null, "shot"), rules), undefined);
});
