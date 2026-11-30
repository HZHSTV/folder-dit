import assert from "node:assert/strict";
import test from "node:test";
import type { TagRule } from "../shared/protocol";
import { parseMediaSearch } from "../renderer/mediaSearch";
import { suggestSearch } from "../renderer/searchSuggestions";

const rules: TagRule[] = [
  { id: 1, tree: "category", parent: null, name: "旅行", shortcut: null, order: 0, ignoreShortMedia: null },
  { id: 2, tree: "category", parent: 1, name: '夜景 "A" \\ 镜头', shortcut: null, order: 1, ignoreShortMedia: null },
  { id: 3, tree: "shot", parent: null, name: "Wide shot", shortcut: null, order: 0, ignoreShortMedia: null },
];

test("empty tokens and partial prefixes keep repeated qualifier names available", () => {
  const all = suggestSearch("", 0, rules);
  assert.deepEqual(all.map(({ label }) => label), ["type:", "duration:", "fps:", "resolution:", "codec:", "audio:", "classified:", "tag:", "date:", "NOT"]);
  for (const item of all) {
    assert.equal(item.value, item.label + (item.label === "NOT" ? " " : ""));
    assert.equal(item.caret, item.value.length);
    assert.equal(item.continueCompletion, true);
    assert.ok(item.hintKey);
  }
  const query = "TYPE:video duration:10 t";
  assert.deepEqual(suggestSearch(query, query.length, rules).map(({ label }) => label), ["type:", "tag:"]);
  assert.deepEqual(suggestSearch("CO", 2, rules).map(({ label }) => label), ["codec:"]);
  const beforeSuffix = "t fps:30";
  assert.deepEqual(suggestSearch(beforeSuffix, 1, rules).map(({ label }) => label), ["type:", "tag:"]);
  const emptyBetween = "type:video  fps:30";
  const missing = suggestSearch(emptyBetween, 11, rules).map(({ label }) => label);
  assert.ok(missing.includes("type:") && missing.includes("fps:") && missing.includes("date:"));
});

test("an exact project tag beyond the ten visible options leaves Enter for submission", () => {
  const matches = Array.from({ length: 10 }, (_, id) => ({ ...rules[0], id, name: `Interview guest ${id}` }));
  matches.push({ ...rules[0], id: 10, name: "Interview guest" });
  const unfinished = 'tag:"Interview guest';
  assert.equal(suggestSearch(unfinished, unfinished.length, matches).length, 10);
  const exact = 'tag:"INTERVIEW GUEST"';
  assert.deepEqual(suggestSearch(exact, exact.length, matches), []);
});

test("completing a name, value, tag or operator keeps the draft within the input limit", () => {
  for (const token of ["co", "codec:H", "tag:Wi", "AN"]) {
    const query = "clip" + " ".repeat(8192 - 4 - token.length) + token;
    assert.deepEqual(suggestSearch(query, query.length, rules), [], token);
    const shorter = query.replace(" ".repeat(32), " ");
    assert.ok(suggestSearch(shorter, shorter.length, rules).length > 0, token);
  }
});

test("value presets are parser-valid and match partial values without case sensitivity", () => {
  for (const key of ["type", "duration", "fps", "resolution", "codec", "audio", "classified", "date"]) {
    const query = `${key}:`;
    const suggestions = suggestSearch(query, query.length, rules);
    assert.ok(suggestions.length > 0, key);
    for (const suggestion of suggestions) {
      assert.equal(parseMediaSearch(suggestion.value).error, null, suggestion.value);
      assert.equal(suggestion.continueCompletion, false);
      assert.equal(suggestion.caret, suggestion.value.length);
      assert.ok(suggestion.value.endsWith(" "));
    }
  }
  assert.deepEqual(suggestSearch("codec:H", 7, rules).map(({ label }) => label), ["codec:h264", "codec:hevc"]);
  assert.deepEqual(suggestSearch("fps:3", 5, rules).map(({ label }) => label), ["fps:30"]);
  assert.deepEqual(suggestSearch("duration:>", 10, rules).map(({ label }) => label), ["duration:>=10"]);
  assert.deepEqual(suggestSearch("resolution:", 11, rules).map(({ label }) => label), ["resolution:sd", "resolution:720p", "resolution:1080p", "resolution:4k"]);
});

test("middle replacements preserve suffix spacing and return a caret at the insertion", () => {
  const query = "clip co fps:30";
  const name = suggestSearch(query, 7, rules)[0];
  assert.equal(name.value, "clip codec: fps:30");
  assert.equal(name.caret, "clip codec:".length);
  assert.equal(name.continueCompletion, true);
  const valueQuery = "clip codec:H  fps:30";
  const value = suggestSearch(valueQuery, "clip codec:H".length, rules)[0];
  assert.equal(value.value, "clip codec:h264  fps:30");
  assert.equal(value.caret, "clip codec:h264 ".length);
  assert.equal(value.value.slice(value.caret), " fps:30");
  const edited = suggestSearch("type:video fps:30", 7, rules);
  assert.deepEqual(edited.map(({ value }) => value), ["type:video fps:30"]);
  assert.equal(edited[0].caret, "type:video ".length);
});

test("quoted free text and ordinary filenames never produce or consume qualifier suggestions", () => {
  for (const query of ['"type:video"', '"unfinished fps:', "holiday.mp4", "not-a-key", "constructor:", "__proto__:"]) {
    assert.deepEqual(suggestSearch(query, query.length, rules), [], query);
  }
  const quoted = '"type:video" tag:"name with codec:hevc" ';
  const keys = suggestSearch(quoted, quoted.length, rules).map(({ label }) => label);
  assert.ok(keys.includes("type:") && keys.includes("codec:") && keys.includes("tag:"));
  const escaped = String.raw`"name \" fps:30 \\ ending" `;
  assert.ok(suggestSearch(escaped, escaped.length, rules).some(({ label }) => label === "fps:"));
  assert.ok(suggestSearch("type:video TYPE:", 16, rules).some(({ label }) => label === "type:image"));
});

test("tag completion retains ancestor context, quoting, suffix, and precise caret placement", () => {
  const query = 'type:video tag:"夜 fps:30';
  const suggestion = suggestSearch(query, 'type:video tag:"夜'.length, rules)[0];
  assert.equal(suggestion.label, '夜景 "A" \\ 镜头');
  assert.equal(suggestion.context, "旅行");
  assert.equal(suggestion.continueCompletion, false);
  assert.equal(parseMediaSearch(suggestion.value).error, null);
  assert.equal(parseMediaSearch(suggestion.value).filters?.tagQuery, rules[1].name);
  const middle = "tag:wi fps:30";
  const completed = suggestSearch(middle, 6, rules)[0];
  assert.equal(completed.value, 'tag:"Wide shot" fps:30');
  assert.equal(completed.caret, 'tag:"Wide shot" '.length);
  assert.equal(completed.value.slice(completed.caret), "fps:30");
});

test("exact complete values close every preset and invalid carets or context never suggest", () => {
  for (const query of ["type:video", "TYPE:VIDEO", "duration:10..60", "fps:50", "codec:hevc", 'codec:"h264"', 'tag:"Wide shot"', "date:2026-01-01"]) {
    assert.deepEqual(suggestSearch(query, query.length, rules), [], query);
  }
  for (const caret of [-1, 0.5, NaN, Infinity, 6]) assert.deepEqual(suggestSearch("type:", caret, rules), []);
  assert.ok(suggestSearch("unknown:value codec:", 20, rules).some(({ label }) => label === "codec:h264"));
  assert.ok(suggestSearch('codec:"h264', 11, rules).some(({ label }) => label === "codec:h264"));
  assert.deepEqual(suggestSearch("x".repeat(8193), 8193, rules), []);
});

test("boolean operators reopen all qualifier keys and allow repeated conditions", () => {
  for (const query of ["type:video AND ", "type:video OR ", "type:video AND", "NOT ", "type:video AND NOT "]) {
    const suggestions = suggestSearch(query, query.length, rules);
    for (const key of ["type:", "duration:", "fps:", "resolution:", "codec:", "audio:", "classified:", "tag:", "date:"]) {
      assert.ok(suggestions.some(({ label }) => label === key), `${query} missing ${key}`);
    }
    assert.equal(suggestions.some(({ label }) => label === "NOT"), !query.trimEnd().endsWith("NOT"));
  }
  const repeated = "tag:旅行 OR tag:wi";
  assert.equal(suggestSearch(repeated, repeated.length, rules)[0].value, 'tag:旅行 OR tag:"Wide shot" ');
  const query = "type:video AND";
  const name = suggestSearch(query, query.length, rules).find(({ label }) => label === "type:")!;
  assert.equal(name.value, "type:video AND type:");
  assert.equal(name.caret, name.value.length);
  assert.deepEqual(suggestSearch("type:video OR f", 15, rules).map(({ label }) => label), ["fps:"]);
});

test("operator proposals require deliberate whitespace or uppercase prefix and never add an Enter to completed expressions", () => {
  assert.deepEqual(suggestSearch("type:video", 10, rules), []);
  assert.deepEqual(suggestSearch('(tag:"Wide shot")', 17, rules), []);
  const query = "type:video ";
  const suggestions = suggestSearch(query, query.length, rules);
  for (const operator of ["AND", "OR", "NOT"]) {
    const item = suggestions.find(({ label }) => label === operator)!;
    assert.equal(item.value, query + operator + " ");
    assert.equal(item.caret, item.value.length);
    assert.equal(item.continueCompletion, true);
  }
  assert.deepEqual(suggestSearch("type:video AN", 13, rules).map(({ label }) => label), ["AND"]);
  assert.deepEqual(suggestSearch("type:video an", 13, rules), []);
});

test("completion inside groups preserves parentheses and suffix while accepting unfinished drafts", () => {
  const open = suggestSearch("type:video AND (", 16, rules);
  assert.ok(open.some(({ value }) => value === "type:video AND (tag:"));
  assert.ok(open.some(({ value }) => value === "type:video AND (NOT "));
  const query = "type:video AND (tag:wi OR fps:>=50)";
  const caret = "type:video AND (tag:wi".length;
  const tag = suggestSearch(query, caret, rules)[0];
  assert.equal(tag.value, 'type:video AND (tag:"Wide shot" OR fps:>=50)');
  assert.equal(tag.value.slice(tag.caret), "OR fps:>=50)");
  const unfinished = "NOT (codec:H";
  assert.deepEqual(suggestSearch(unfinished, unfinished.length, rules).map(({ value }) => value), ["NOT (codec:h264 ", "NOT (codec:hevc "]);
  const beforeClose = "(type:vi)";
  const complete = suggestSearch(beforeClose, beforeClose.indexOf(")"), rules)[0];
  assert.equal(complete.value, "(type:video )");
  assert.equal(complete.value.slice(complete.caret), ")");
  const literal = '"(type:video OR tag:旅行)" ';
  assert.ok(suggestSearch(literal, literal.length, rules).some(({ label }) => label === "type:"));
  assert.deepEqual(suggestSearch('"NOT (codec:H', 12, rules), []);
});

test("implicit AND completes repeated qualifier names and values at the caret", () => {
  for (const [key, value] of [["type", "video"], ["duration", ">=10"], ["fps", "24"], ["resolution", "720p"], ["codec", "h264"], ["audio", "yes"], ["classified", "yes"], ["date", "2026-01-01"]]) {
    const prefix = `${key}:${value} ${key.slice(0, 2)}`;
    const name = suggestSearch(prefix, prefix.length, rules).find(({ label }) => label === `${key}:`)!;
    assert.ok(name, prefix);
    assert.equal(name.value, `${key}:${value} ${key}:`);
    const values = suggestSearch(name.value, name.caret, rules);
    assert.ok(values.length > 0, name.value);
    for (const suggestion of values) assert.equal(parseMediaSearch(suggestion.value).error, null);
    const middle = `${prefix} tag:旅行`;
    const replacement = suggestSearch(middle, prefix.length, rules).find(({ label }) => label === `${key}:`)!;
    assert.equal(replacement.value, `${key}:${value} ${key}: tag:旅行`);
  }
});
