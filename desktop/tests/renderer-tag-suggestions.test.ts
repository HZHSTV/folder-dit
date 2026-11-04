import assert from "node:assert/strict";
import test from "node:test";
import type { TagRule } from "../shared/protocol";
import { parseMediaSearch } from "../renderer/mediaSearch";
import { suggestTags } from "../renderer/tagSuggestions";

function rule(id: number, name: string, parent: number | null = null): TagRule {
  return { id, name, parent, tree: "category", shortcut: null, order: id, ignoreShortMedia: null };
}
const rules = [rule(1, "旅行"), rule(2, "自然风光", 1), rule(3, "New York", 1), rule(4, "Nature", 1)];

test("tag completion finds Chinese and case-insensitive names while preserving the query", () => {
  const query = "forest type:video tag:自然";
  assert.deepEqual(suggestTags(query, query.length, rules), [{
    value: "forest type:video tag:自然风光 ", label: "自然风光", context: "旅行",
  }]);
  assert.equal(suggestTags("TAG:na", 6, rules)[0].label, "Nature");
  assert.deepEqual(suggestTags("tag:风", 5, rules).map((entry) => entry.label), ["自然风光"]);
});

test("caret completion replaces the whole qualifier and preserves following filters and whitespace", () => {
  const query = 'prefix  tag:"New Yolk"   type:video fps:>=24';
  const caret = query.indexOf("Yolk");
  assert.deepEqual(suggestTags(query, caret, rules), [{
    value: 'prefix  tag:"New York"   type:video fps:>=24', label: "New York", context: "旅行",
  }]);
  const unquoted = "tag:NatTYPO audio:with";
  assert.equal(suggestTags(unquoted, 7, rules)[0].value, "tag:Nature audio:with");
  assert.equal(suggestTags("tag:New ", 7, rules)[0].value, 'tag:"New York" ');
});

test("partial quoted names, quotes, and backslashes complete to parser-compatible literals", () => {
  const special = [rule(1, '访谈 "A" \\ location'), rule(2, "C:\\Travel\\Night"), rule(3, "New York")];
  for (const [query, expected] of [
    ['tag:"访谈 ', special[0].name],
    ['tag:"C:\\\\Tr', special[1].name],
    ['tag:"New ', special[2].name],
    ['tag:"访谈 \\"A', special[0].name],
  ]) {
    const suggestions = suggestTags(query, query.length, special);
    assert.equal(suggestions.length, 1, query);
    assert.equal(suggestions[0].label, expected);
    const parsed = parseMediaSearch(suggestions[0].value);
    assert.equal(parsed.error, null, suggestions[0].value);
    assert.equal(parsed.filters?.tagQuery, expected);
  }
});

test("ordinary text, quoted tag-like literals, other qualifiers and whitespace do not trigger", () => {
  for (const query of ['"tag:Nature"', 'file:tag:Na', 'codec:"tag:Na"', 'stag:Na', "tag", "tag:Na ", '"tag:Na', "Nature", "tag:Na type:video"]) {
    assert.deepEqual(suggestTags(query, query.length, rules), [], query);
  }
  for (const caret of [-1, NaN, 1.5, 99, 0, 3]) assert.deepEqual(suggestTags("tag:Na", caret, rules), []);
  const query = '"tag:Nature" tag:New';
  assert.equal(suggestTags(query, query.length, rules)[0].value, '"tag:Nature" tag:"New York" ');
});

test("empty tag value offers at most ten distinct names and combines duplicate ancestor contexts", () => {
  const hierarchy = [rule(1, "旅行"), rule(2, "工作"), rule(3, "People", 1), rule(4, "people", 2)];
  const duplicate = suggestTags("tag:pe", 6, hierarchy);
  assert.deepEqual(duplicate, [{ value: "tag:People ", label: "People", context: "旅行 · 工作" }]);
  const many = Array.from({ length: 15 }, (_, index) => rule(index, `Name${index}`));
  const suggestions = suggestTags("tag:", 4, many);
  assert.equal(suggestions.length, 10);
  assert.equal(new Set(suggestions.map((entry) => entry.value)).size, 10);
  assert.deepEqual(suggestions.map((entry) => entry.label), many.slice(0, 10).map((entry) => entry.name));
});

test("unknown parents and cycles cannot prevent suggestions or mutate rule data", () => {
  const malformed = [rule(1, "Orphan", 99), rule(2, "Cycle A", 3), rule(3, "Cycle B", 2), rule(4, "Self", 4)];
  const before = structuredClone(malformed);
  const suggestions = suggestTags("tag:", 4, malformed);
  assert.equal(suggestions.length, 4);
  assert.equal(suggestions[0].context, "");
  assert.equal(suggestions[1].context, "Cycle B");
  assert.equal(suggestions[2].context, "Cycle A");
  assert.equal(suggestions[3].context, "");
  assert.deepEqual(malformed, before);
});
