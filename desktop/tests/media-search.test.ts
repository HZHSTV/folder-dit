import assert from "node:assert/strict";
import test from "node:test";
import { emptyMediaFilters } from "../renderer/mediaFilters";
import { formatMediaSearch, parseMediaSearch, quoteSearchValue } from "../renderer/mediaSearch";

function parse(input: string) {
  const result = parseMediaSearch(input);
  assert.equal(result.error, null, `${input}: ${JSON.stringify(result.error)}`);
  assert.ok(result.filters);
  return result.filters;
}

test("one search expression combines filename text and every supported qualifier", () => {
  const filters = parse('day one type:video duration:1m..2h fps:>=23.976 resolution:1080p codec:h264 audio:yes classified:no tag:"旅行 / 夜景" date:2026-10-01..20261101');
  assert.equal(filters.query, "day one");
  assert.equal(filters.tagQuery, "旅行 / 夜景");
  assert.equal(filters.dateFrom, "20261001");
  assert.equal(filters.dateTo, "20261101");
  assert.deepEqual(filters.advanced, {
    mediaType: "video", durationMin: 60, durationMax: 7200,
    durationMinExclusive: false, durationMaxExclusive: false,
    frameRateMin: 23.976, frameRateMax: null,
    frameRateMinExclusive: false, frameRateMaxExclusive: false,
    resolution: "full_hd", videoCodec: "h264", audio: "with", classification: "unmarked",
  });
  assert.deepEqual(parse(formatMediaSearch(filters)), filters);
});

test("numeric comparisons preserve exact strict and inclusive bounds without epsilon", () => {
  for (const key of ["duration", "fps"] as const) {
    for (const [value, expected] of [
      ["24", [24, 24, false, false]],
      [">24", [24, null, true, false]],
      [">=24", [24, null, false, false]],
      ["<24", [null, 24, false, true]],
      ["<=24", [null, 24, false, false]],
      ["0..24", [0, 24, false, false]],
      ["*..24", [null, 24, false, false]],
      ["24..*", [24, null, false, false]],
      ["*..*", [null, null, false, false]],
      [">23.976..<24", [23.976, 24, true, true]],
      [">23.976..24", [23.976, 24, true, false]],
      ["23.976..<24", [23.976, 24, false, true]],
      [">=23.976..<=24", [23.976, 24, false, false]],
      ["1e-7", [1e-7, 1e-7, false, false]],
    ] as const) {
      const filters = parse(`${key}:${value}`);
      const a = filters.advanced;
      const actual = key === "duration" ? [a.durationMin, a.durationMax, a.durationMinExclusive, a.durationMaxExclusive]
        : [a.frameRateMin, a.frameRateMax, a.frameRateMinExclusive, a.frameRateMaxExclusive];
      assert.deepEqual(actual, expected, `${key}:${value}`);
      assert.deepEqual(parse(formatMediaSearch(filters)), filters);
    }
  }
  assert.equal(parse("duration:1.5m").advanced.durationMin, 90);
  assert.equal(parse("duration:.5h").advanced.durationMin, 1800);
  assert.equal(parse("duration:10s").advanced.durationMax, 10);
});

test("quoted arbitrary paths and tag text retain Chinese, colons, backslashes, quotes, and spaces", () => {
  const literals = [
    "中文目录/素材:第一条.mov",
    "C:\\用户\\旅行 2026\\片段.mov",
    'scene "A" {name} $() `literal`.mov',
    "  keep  internal and edge spaces  ",
    "type:video",
    "路径\\with\\trailing\\",
  ];
  for (const literal of literals) {
    assert.equal(parse(quoteSearchValue(literal)).query, literal);
    assert.equal(parse(`tag:${quoteSearchValue(literal)}`).tagQuery, literal);
    const filters = emptyMediaFilters();
    filters.query = literal;
    filters.tagQuery = literal;
    assert.deepEqual(parse(formatMediaSearch(filters)), filters);
  }
  assert.equal(parse(String.raw`"C:\Users\新素材.mov"`).query, String.raw`C:\Users\新素材.mov`);
  assert.equal(parse('"duration:>1"').advanced.durationMin, null);
  assert.equal(parse('"duration:>1"').query, "duration:>1");
  assert.equal(parse('tag:"摄像 \\"A\\""').tagQuery, '摄像 "A"');
});

test("dates normalize compact or hyphenated values and use inclusive ranges", () => {
  for (const [expression, from, to] of [
    ["2024-02-29", "20240229", "20240229"],
    [">=20240229", "20240229", ""],
    ["<=2024-02-29", "", "20240229"],
    ["20240101..2024-02-29", "20240101", "20240229"],
    ["*..20240229", "", "20240229"],
    ["20240229..*", "20240229", ""],
    ["*..*", "", ""],
  ]) {
    const filters = parse(`date:${expression}`);
    assert.deepEqual([filters.dateFrom, filters.dateTo], [from, to]);
    assert.deepEqual(parse(formatMediaSearch(filters)), filters);
  }
  for (const value of [">20240229", "<20240229"]) {
    assert.equal(parseMediaSearch(`date:${value}`).error?.key, "日期仅支持精确值、>=、<= 或日期范围");
  }
});

test("unknown, malformed, nonfinite, negative, and backwards criteria reject the whole expression", () => {
  for (const expression of [
    "unknown:value", "type:", 'tag:""', '"unfinished', 'tag:"unfinished', '"file"tail', 'tag:un"closed',
    "type:audio", "resolution:8k", "resolution:all", "audio:maybe", "audio:all", "audio:with", "audio:without", "classified:all", "fps:24s",
    "duration:-1", "fps:-24", "duration:NaN", "fps:Infinity", "duration:1e999", "duration:1e-999",
    "duration:2..1", "duration:>2..<2", "duration:2..<2", "fps:24..23.976",
    "duration:1...2", "duration:0...2", "fps:0...2", "duration:1..2..3", "fps:..24", "fps:24..", "duration:*", "duration:=>1",
    "duration:1ms", "duration:1m30s", "duration:<=1..2", "fps:1..>2",
    "date:20260229", "date:20241301", "date:20240230", "date:20240229..20240101", "date:20240229..",
    "date:>20240201..20240229", "date:20240201..<20240229", "plain\u0000text",
  ]) {
    const result = parseMediaSearch(`filename ${expression}`);
    assert.ok(result.error, `accepted ${expression}`);
    assert.equal(result.filters, null);
  }
  assert.deepEqual(parse(""), emptyMediaFilters());
  assert.deepEqual(parse("type:all"), emptyMediaFilters());
});

test("canonical serialization roundtrips all tiers and all valid combinations of endpoint strictness", () => {
  for (const resolution of ["all", "sd", "hd", "full_hd", "uhd"] as const) {
    for (const audio of ["all", "with", "without"] as const) {
      for (const classification of ["all", "marked", "unmarked"] as const) {
        const filters = emptyMediaFilters();
        Object.assign(filters.advanced, { resolution, audio, classification, mediaType: "image", videoCodec: "H264" });
        assert.deepEqual(parse(formatMediaSearch(filters)), filters);
      }
    }
  }
  for (const lower of [null, 0, 23.976]) {
    for (const upper of [null, 24]) {
      for (const strictLower of lower === null ? [false] : [false, true]) {
        for (const strictUpper of upper === null ? [false] : [false, true]) {
          const filters = emptyMediaFilters();
          Object.assign(filters.advanced, {
            durationMin: lower, durationMax: upper, durationMinExclusive: strictLower, durationMaxExclusive: strictUpper,
            frameRateMin: lower, frameRateMax: upper, frameRateMinExclusive: strictLower, frameRateMaxExclusive: strictUpper,
          });
          assert.deepEqual(parse(formatMediaSearch(filters)), filters);
        }
      }
    }
  }
});

test("prototype property names cannot become resolution values or other search qualifiers", () => {
  for (const value of Object.getOwnPropertyNames(Object.prototype)) {
    const result = parseMediaSearch(`resolution:${value}`);
    assert.equal(result.filters, null, `accepted inherited resolution ${value}`);
    assert.equal(result.error?.key, "搜索条件 {key} 的值无效：{value}");
  }
  assert.equal(parseMediaSearch('resolution:"__proto__"').filters, null);
  assert.equal(parseMediaSearch("constructor:video").error?.key, "未知搜索条件：{key}");
  assert.equal(parseMediaSearch("duration:1constructor").filters, null);
  assert.equal(parseMediaSearch("fps:1__proto__").filters, null);
});

test("search limits apply before transport and parsing never mutates another query", () => {
  assert.equal(parseMediaSearch("a".repeat(8193)).error?.key, "搜索语法过长（最多 {limit} 个字符）");
  assert.equal(parseMediaSearch("中".repeat(683)).error?.key, "搜索条件过长");
  assert.equal(parseMediaSearch(`tag:${"a".repeat(2049)}`).error?.key, "搜索条件过长");
  assert.equal(parseMediaSearch(`codec:${"a".repeat(129)}`).error?.key, "搜索条件过长");
  const first = parse("duration:>5 tag:旅行");
  first.advanced.durationMin = 500;
  assert.deepEqual(parse(""), emptyMediaFilters());
  assert.equal(parse("duration:>5").advanced.durationMin, 5);
});
