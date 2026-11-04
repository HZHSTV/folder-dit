import assert from "node:assert/strict";
import test from "node:test";
import type { FilterCriteria, FilterExpression, MediaFilters } from "../shared/protocol";
import { activeFilterCount, emptyMediaFilters } from "../renderer/mediaFilters";
import { formatMediaSearch, parseMediaSearch, quoteSearchValue } from "../renderer/mediaSearch";

function parse(query: string): MediaFilters {
  const result = parseMediaSearch(query);
  assert.equal(result.error, null, `${query}: ${JSON.stringify(result.error)}`);
  assert.ok(result.filters);
  return result.filters;
}
function leaf(query: string): FilterExpression { return { op: "filter", filters: parse(query) }; }

test("AND, OR, NOT precedence works across tags, media types, and numeric criteria", () => {
  const filters = parse("tag:采访 OR type:video AND NOT fps:<50");
  assert.deepEqual(filters.expression, { op: "or", children: [leaf("tag:采访"), {
    op: "and", children: [leaf("type:video"), { op: "not", expr: leaf("fps:<50") }],
  }] });
  assert.deepEqual({ ...filters, expression: undefined }, { ...emptyMediaFilters(), expression: undefined });
  assert.equal(activeFilterCount(filters), 3);
});

test("parentheses override precedence and repeated qualifiers implicitly AND together", () => {
  assert.deepEqual(parse("(type:video OR type:image) AND tag:Chosen").expression, {
    op: "and", children: [{ op: "or", children: [leaf("type:video"), leaf("type:image")] }, leaf("tag:Chosen")],
  });
  for (const [left, right] of [["tag:a", "tag:b"], ["fps:>=24", "fps:<=60"], ["type:video", "TYPE:image"]]) {
    assert.deepEqual(parse(`${left} ${right}`).expression, parse(`${left} AND ${right}`).expression);
  }
  assert.deepEqual(parse("NOT (tag:a OR tag:b)").expression, {
    op: "not", expr: { op: "or", children: [leaf("tag:a"), leaf("tag:b")] },
  });
});

test("plain phrases keep substring semantics and quoted operators or parentheses remain literal", () => {
  assert.equal(parse("camera one type:video").query, "camera one");
  assert.deepEqual(parse("camera one OR camera two").expression, {
    op: "or", children: [leaf('"camera one"'), leaf('"camera two"')],
  });
  for (const value of ["AND", "OR", "NOT", "shot (wide)", '人物 "AND" (A) \\ archive']) {
    assert.equal(parse(quoteSearchValue(value)).query, value);
    assert.equal(parse(`tag:${quoteSearchValue(value)}`).tagQuery, value);
    assert.deepEqual(parse(`NOT tag:${quoteSearchValue(value)}`).expression, {
      op: "not", expr: leaf(`tag:${quoteSearchValue(value)}`),
    });
  }
  assert.equal(parse("and or not").query, "and or not");
});

test("quoted colons and qualifier-like terms remain literal in Boolean expressions", () => {
  for (const [query, literal, qualifier] of [
    ['"camera: interview" OR type:video', 'camera: interview', 'type:video'],
    ['"type:video" OR tag:x', 'type:video', 'tag:x'],
    ['"tag:x" OR type:image', 'tag:x', 'type:image'],
    ['camera "type:video" archive OR audio:yes', 'camera type:video archive', 'audio:yes'],
  ]) {
    const filters = parse(query);
    assert.deepEqual(filters.expression, {
      op: "or", children: [{ op: "filter", filters: { ...emptyMediaFilters(), query: literal } }, leaf(qualifier)],
    });
    assert.deepEqual(parse(formatMediaSearch(filters)), filters);
  }
  const filters = parse('NOT ("type:video" AND tag:x)');
  assert.deepEqual(filters.expression, {
    op: "not", expr: { op: "and", children: [
      { op: "filter", filters: { ...emptyMediaFilters(), query: "type:video" } }, leaf("tag:x"),
    ] },
  });
  assert.deepEqual(parse(formatMediaSearch(filters)), filters);
});

test("formatting preserves grouping and all typed filter values in mixed expressions", () => {
  for (const query of [
    'type:video AND (tag:"采访" OR fps:>=50)',
    '(duration:<1m OR resolution:4k) AND NOT (audio:yes OR classified:yes)',
    'codec:h264 OR (date:>=2026-01-01 AND "camera one")',
    'tag:a AND (tag:b AND NOT tag:c)',
    'NOT NOT tag:"A (B)"',
    "NOT ".repeat(7) + "type:video",
  ]) {
    const filters = parse(query);
    assert.deepEqual(parse(formatMediaSearch(filters)), filters, query);
  }
});

test("formatting a compound or empty typed leaf keeps its semantics under NOT", () => {
  const compound = parse('"camera" tag:A');
  const expression: FilterExpression = { op: "not", expr: { op: "filter", filters: compound } };
  const query = formatMediaSearch({ ...emptyMediaFilters(), expression });
  assert.deepEqual(parse(query).expression, {
    op: "not", expr: { op: "and", children: [leaf("camera"), leaf("tag:A")] },
  });
  const all: FilterCriteria = emptyMediaFilters();
  const none = parse(formatMediaSearch({ ...emptyMediaFilters(), expression: { op: "not", expr: { op: "filter", filters: all } } }));
  assert.deepEqual(none.expression, { op: "not", expr: { op: "filter", filters: all } });
});

test("incomplete operators, groups, and invalid leaves reject the complete proposal", () => {
  for (const query of ["AND tag:a", "OR type:video", "NOT", "tag:a AND", "tag:a OR", "tag:a OR OR tag:b",
    "()", "(tag:a", "tag:a)", "tag:a AND ()", "NOT OR tag:a", "(tag:a AND)",
    "type:video OR fps:NaN", "NOT duration:2..1", "tag:a OR unknown:b", 'type:video OR tag:"unfinished']) {
    const result = parseMediaSearch(query);
    assert.equal(result.filters, null, query);
    assert.ok(result.error, query);
  }
});

test("expression node and nesting limits reject excessive work before transport", () => {
  assert.ok(parse(Array.from({ length: 63 }, (_, index) => `tag:t${index}`).join(" OR ")).expression);
  assert.equal(parseMediaSearch(Array.from({ length: 64 }, (_, index) => `tag:t${index}`).join(" OR ")).error?.key, "布尔表达式过于复杂");
  assert.ok(parse("NOT ".repeat(7) + "tag:a").expression);
  assert.deepEqual(parse("(".repeat(10) + "tag:a" + ")".repeat(10)).expression, leaf("tag:a"));
  for (const query of ["NOT ".repeat(8) + "tag:a", "(".repeat(100) + "tag:a" + ")".repeat(100),
    "tag:a AND " + "x".repeat(2049)]) assert.ok(parseMediaSearch(query).error, query);
});
