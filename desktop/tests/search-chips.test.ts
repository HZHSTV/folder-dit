import assert from "node:assert/strict";
import test from "node:test";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { SearchChips } from "../renderer/components/SearchChips";
import { I18nProvider } from "../renderer/i18n";
import { describeSearch } from "../renderer/searchChips";

test("every in-field chip including implicit AND is a native keyboard-operable button", () => {
  const render = (disabled: boolean) => renderToStaticMarkup(React.createElement(I18nProvider, {
    locale: "en", children: React.createElement(SearchChips, {
      query: 'type:video tag:"Night scene"', disabled, invalid: false, onEdit() {},
    }),
  }));
  const markup = render(false);
  assert.equal((markup.match(/<button\b/g) ?? []).length, 3);
  assert.match(markup, /aria-label="Implicit AND"/);
  assert.doesNotMatch(markup, /tabindex="-1"|<span[^>]*class="search-chip-implicit"/);
  assert.equal((render(true).match(/<button[^>]*disabled=""/g) ?? []).length, 3);
});

test("condition chips use short labels, readable bounds, explicit units, and enum-only translations", () => {
  const chips = describeSearch("type:video duration:>=10 fps:24..60 resolution:1080p codec:hevc audio:no classified:yes date:>=20260101");
  const conditions = chips.filter(({ kind }) => kind === "condition");
  assert.deepEqual(conditions.map(({ labelKey }) => labelKey), ["类型", "时长", "帧率", "分辨率", "编码", "音频", "已分类", "日期"]);
  assert.deepEqual(conditions.map(({ value }) => value), ["video", "≥10 s", "24–60 fps", "1080p", "hevc", "no", "yes", "≥20260101"]);
  assert.deepEqual(conditions.map(({ valueKey }) => valueKey), ["视频", undefined, undefined, undefined, undefined, "无", "是", undefined]);
  assert.equal(describeSearch("duration:10..1m")[0].value, "10s–1m");
  assert.equal(describeSearch("duration:<=1.5h")[0].value, "≤1.5h");
  assert.equal(describeSearch("duration:>10..<60")[0].value, ">10–<60 s");
  assert.equal(describeSearch("type:image")[0].valueKey, "图片");
  assert.equal(describeSearch("type:all")[0].valueKey, "所有素材");
});

test("quoted tags and free text retain literal operators, Chinese, quotes, and Windows paths", () => {
  const query = String.raw`"AND (中文:片段)" tag:"夜景 \"A\" C:\\素材\\文件.mov"`;
  const chips = describeSearch(query);
  assert.equal(chips[0].kind, "text");
  assert.equal(chips[0].value, "AND (中文:片段)");
  const tag = chips.find(({ labelKey }) => labelKey === "标签")!;
  assert.equal(tag.value, '夜景 "A" C:\\素材\\文件.mov');
  assert.equal(tag.valueKey, undefined);
  assert.equal(describeSearch('tag:"视频"')[0].valueKey, undefined);
  assert.deepEqual(describeSearch('tag:"(A OR B)"').map(({ kind, value }) => [kind, value]), [["condition", "(A OR B)"]]);
  assert.equal(describeSearch('codec:"有"')[0].valueKey, undefined);
  assert.equal(describeSearch(String.raw`"C:\Users\素材:文件.mov"`)[0].value, String.raw`C:\Users\素材:文件.mov`);
});

test("chips preserve exact UTF-16 source offsets including whitespace implicit operators and group boundaries", () => {
  const query = '  🎬 旅行 type:video AND (tag:"夜景 A" OR NOT fps:>=50)  ';
  const chips = describeSearch(query);
  for (const chip of chips) {
    assert.equal(query.slice(chip.start, chip.end), chip.raw);
    assert.ok(chip.start >= 0 && chip.end >= chip.start && chip.end <= query.length);
  }
  const text = chips[0];
  assert.equal(text.start, 2);
  assert.equal(text.raw, "🎬 旅行");
  const tag = chips.find(({ labelKey }) => labelKey === "标签")!;
  assert.equal(tag.start, query.indexOf('tag:"'));
  assert.equal(tag.end, tag.start + 'tag:"夜景 A"'.length);
  assert.deepEqual(chips.filter(({ kind }) => kind === "group").map(({ raw }) => raw), ["(", ")"]);
  assert.deepEqual(chips.filter(({ kind }) => kind === "operator").map(({ value, implicit }) => [value, !!implicit]), [["AND", true], ["AND", false], ["OR", false], ["NOT", false]]);
});

test("implicit AND follows expression boundaries but contiguous words remain one phrase", () => {
  const phrase = describeSearch("one   two type:video");
  assert.deepEqual(phrase.map(({ kind, value }) => [kind, value]), [["text", "one two"], ["operator", "AND"], ["condition", "video"]]);
  assert.equal(phrase[0].raw, "one   two");
  assert.equal(describeSearch("one type:video two").some(({ implicit }) => implicit), false);
  const expression = describeSearch("(one type:video two) NOT tag:旅行");
  assert.equal(expression.filter(({ implicit }) => implicit).length, 3);
  assert.equal(describeSearch('"one" "two"')[0].value, "one two");
  assert.equal(describeSearch("tag:a tag:b").filter(({ implicit }) => implicit).length, 1);
  assert.equal(describeSearch("(type:video)(fps:30)").find(({ implicit }) => implicit)?.raw, "");
});

test("invalid or incomplete leaves and unfinished quotes remain draft chips", () => {
  for (const query of ["type:", "fps:>=", "duration:-1", "resolution:constructor", "unknown:value", 'tag:"unfinished', '"unfinished', 'tag:"a"extra', "date:20260229", "bad\u0000text"]) {
    const chips = describeSearch(query);
    assert.equal(chips.length, 1, query);
    assert.equal(chips[0].kind, "draft", query);
    assert.equal(chips[0].raw, query);
    assert.equal(chips[0].labelKey, undefined);
  }
  const mixed = describeSearch("type:video tag:");
  assert.deepEqual(mixed.map(({ kind }) => kind), ["condition", "draft"]);
  assert.equal(mixed.some(({ implicit }) => implicit), false);
  assert.deepEqual(describeSearch("  "), []);
});

test("oversized queries and many terms remain bounded without losing selectable source ranges", () => {
  const oversized = "a".repeat(8193);
  const one = describeSearch(oversized);
  assert.equal(one.length, 1);
  assert.equal(one[0].kind, "draft");
  assert.equal(one[0].value.length, 8192);
  assert.equal(one[0].end, oversized.length);
  assert.equal(oversized.slice(one[0].start, one[0].end), one[0].raw);
  const query = Array.from({ length: 300 }, () => "type:video").join(" AND ");
  const chips = describeSearch(query);
  assert.equal(chips.length, 128);
  assert.equal(chips.at(-1)?.kind, "draft");
  assert.equal(chips.at(-1)?.end, query.length);
  for (const chip of chips) assert.equal(chip.raw, query.slice(chip.start, chip.end));
});
