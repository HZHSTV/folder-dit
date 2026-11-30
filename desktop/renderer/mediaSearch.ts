import type { FilterCriteria, FilterExpression, MediaFilters } from "../shared/protocol";
import { validDate } from "./format";
import { emptyMediaFilters } from "./mediaFilters";

export interface MediaSearchError {
  key: string;
  values?: Record<string, string | number>;
}
export type MediaSearchResult =
  | { filters: MediaFilters; error: null }
  | { filters: null; error: MediaSearchError };

export const MAX_SEARCH_LENGTH = 8192;
const QUALIFIERS = new Set(["type", "duration", "fps", "resolution", "codec", "audio", "classified", "tag", "date"]);
const RESOLUTION_VALUES = new Map<string, MediaFilters["advanced"]["resolution"]>([
  ["sd", "sd"], ["720p", "hd"], ["1080p", "full_hd"], ["4k", "uhd"],
]);
const RESOLUTION_LABELS = new Map([...RESOLUTION_VALUES].map(([label, value]) => [value, label]));
type Token = { key: string | null; value: string };
type Range = { minimum: number | null; maximum: number | null; minExclusive: boolean; maxExclusive: boolean };

class SearchSyntaxError extends Error {
  constructor(readonly detail: MediaSearchError) { super(detail.key); }
}
function fail(key: string, values?: Record<string, string | number>): never {
  throw new SearchSyntaxError({ key, ...(values ? { values } : {}) });
}

/** Only quote and backslash are escaped. Other backslashes remain literal so
 * quoted Windows paths do not turn into tabs, newlines, or Unicode escapes. */
function tokenize(input: string): Token[] {
  const tokens: Token[] = [];
  let position = 0;
  function quoted(): string {
    position++;
    let value = "";
    while (position < input.length) {
      const character = input[position++];
      if (character === '"') {
        if (position < input.length && !/\s/.test(input[position])) fail("引号后需要空格或结束");
        return value;
      }
      if (character === "\\" && (input[position] === '"' || input[position] === "\\")) value += input[position++];
      else value += character;
    }
    return fail("搜索中的引号未闭合");
  }
  while (position < input.length) {
    if (/\s/.test(input[position])) { position++; continue; }
    if (input[position] === '"') { tokens.push({ key: null, value: quoted() }); continue; }
    const start = position;
    while (position < input.length && !/[\s:"]/.test(input[position])) position++;
    const prefix = input.slice(start, position);
    if (input[position] === '"') fail("引号后需要空格或结束");
    if (input[position] !== ":") { tokens.push({ key: null, value: prefix }); continue; }
    position++;
    const key = prefix.toLowerCase();
    let value: string;
    if (input[position] === '"') value = quoted();
    else {
      const valueStart = position;
      while (position < input.length && !/\s/.test(input[position])) {
        if (input[position] === '"') fail("引号后需要空格或结束");
        position++;
      }
      value = input.slice(valueStart, position);
    }
    tokens.push({ key, value });
  }
  return tokens;
}

function numberValue(value: string, duration: boolean): number | null {
  const match = /^(\d+(?:\.\d*)?|\.\d+)(?:[eE]([+-]?\d+))?([smh]?)$/i.exec(value);
  if (!match || (!duration && match[3])) return null;
  const numeric = Number(`${match[1]}${match[2] ? `e${match[2]}` : ""}`);
  const unit = match[3].toLowerCase();
  const scale = unit === "m" ? 60 : unit === "h" ? 3600 : 1;
  const result = numeric * scale;
  // Reject a nonzero literal that underflows to zero, as well as overflow.
  if (!Number.isFinite(result) || result < 0 || (result === 0 && /[1-9]/.test(match[1]))) return null;
  return result;
}

function numericRange(value: string, key: string): Range {
  const invalid = () => fail("搜索条件 {key} 的范围无效：{value}", { key, value });
  const parse = (text: string) => numberValue(text, key === "duration");
  const range: Range = { minimum: null, maximum: null, minExclusive: false, maxExclusive: false };
  if (value.includes("..")) {
    const ends = value.split("..");
    if (ends.length !== 2 || value.includes("...") || ends.some((end) => end === "")) invalid();
    for (const [index, end] of ends.entries()) {
      if (end === "*") continue;
      const match = (index === 0 ? /^(>=|>)?(.+)$/ : /^(<=|<)?(.+)$/).exec(end);
      const number = match ? parse(match[2]) : null;
      if (number === null) invalid();
      if (index === 0) { range.minimum = number; range.minExclusive = match![1] === ">"; }
      else { range.maximum = number; range.maxExclusive = match![1] === "<"; }
    }
  } else {
    const match = /^(>=|<=|>|<)?(.+)$/.exec(value);
    const number = match ? parse(match[2]) : null;
    if (number === null) invalid();
    const comparator = match![1];
    if (!comparator || comparator.startsWith(">")) range.minimum = number;
    if (!comparator || comparator.startsWith("<")) range.maximum = number;
    range.minExclusive = comparator === ">";
    range.maxExclusive = comparator === "<";
  }
  if (range.minimum !== null && range.maximum !== null &&
      (range.minimum > range.maximum || (range.minimum === range.maximum && (range.minExclusive || range.maxExclusive)))) invalid();
  return range;
}

function dateValue(value: string): string | null {
  if (!/^(\d{8}|\d{4}-\d{2}-\d{2})$/.test(value)) return null;
  const normalized = value.replaceAll("-", "");
  return validDate(normalized) ? normalized : null;
}
function dateRange(value: string): [string, string] {
  const invalid = () => fail("搜索条件 {key} 的范围无效：{value}", { key: "date", value });
  if (/^[<>](?!=)/.test(value)) fail("日期仅支持精确值、>=、<= 或日期范围");
  if (value.includes("..")) {
    const ends = value.split("..");
    if (ends.length !== 2) invalid();
    const lower = ends[0] === "*" ? "" : dateValue(ends[0]);
    const upper = ends[1] === "*" ? "" : dateValue(ends[1]);
    if (lower === null || upper === null || (lower && upper && lower > upper)) invalid();
    return [lower!, upper!];
  }
  const match = /^(>=|<=)?(.+)$/.exec(value);
  const date = match ? dateValue(match[2]) : null;
  if (date === null) invalid();
  return [match![1] === "<=" ? "" : date!, match![1] === ">=" ? "" : date!];
}

function parseFlatMediaSearch(input: string): MediaSearchResult {
  try {
    if (input.length > MAX_SEARCH_LENGTH) fail("搜索语法过长（最多 {limit} 个字符）", { limit: MAX_SEARCH_LENGTH });
    if (/[\u0000-\u001f\u007f]/.test(input)) fail("搜索不能包含控制字符");
    const filters = emptyMediaFilters();
    const advanced = filters.advanced;
    const words: string[] = [];
    const used = new Set<string>();
    for (const { key, value } of tokenize(input)) {
      if (key === null) { words.push(value); continue; }
      if (!QUALIFIERS.has(key)) fail("未知搜索条件：{key}", { key });
      if (used.has(key)) fail("搜索条件重复：{key}", { key });
      used.add(key);
      if (value === "") fail("搜索条件 {key} 缺少值", { key });
      const invalid = () => fail("搜索条件 {key} 的值无效：{value}", { key, value });
      const normalized = value.toLowerCase();
      switch (key) {
        case "type":
          if (normalized !== "all" && normalized !== "video" && normalized !== "image") invalid();
          advanced.mediaType = normalized as typeof advanced.mediaType;
          break;
        case "duration": {
          const range = numericRange(value, key);
          advanced.durationMin = range.minimum; advanced.durationMax = range.maximum;
          advanced.durationMinExclusive = range.minExclusive; advanced.durationMaxExclusive = range.maxExclusive;
          break;
        }
        case "fps": {
          const range = numericRange(value, key);
          advanced.frameRateMin = range.minimum; advanced.frameRateMax = range.maximum;
          advanced.frameRateMinExclusive = range.minExclusive; advanced.frameRateMaxExclusive = range.maxExclusive;
          break;
        }
        case "resolution": {
          const resolution = RESOLUTION_VALUES.get(normalized);
          if (!resolution) invalid();
          advanced.resolution = resolution as typeof advanced.resolution;
          break;
        }
        case "codec": advanced.videoCodec = value; break;
        case "audio":
          if (normalized !== "yes" && normalized !== "no") invalid();
          advanced.audio = normalized === "yes" ? "with" : "without";
          break;
        case "classified":
          if (normalized !== "yes" && normalized !== "no") invalid();
          advanced.classification = normalized === "yes" ? "marked" : "unmarked";
          break;
        case "tag": filters.tagQuery = value; break;
        case "date": [filters.dateFrom, filters.dateTo] = dateRange(value); break;
      }
    }
    filters.query = words.join(" ");
    const encoder = new TextEncoder();
    if (encoder.encode(filters.query).length > 2048 || encoder.encode(filters.tagQuery).length > 2048 ||
        [...advanced.videoCodec].length > 128) fail("搜索条件过长");
    return { filters, error: null };
  } catch (error) {
    if (error instanceof SearchSyntaxError) return { filters: null, error: error.detail };
    throw error;
  }
}

/** Shared by the formatter and tag completion; never interprets user content. */
export function quoteSearchValue(value: string): string {
  return value !== "" && !/[\s:"\\()]/.test(value) && !/^(AND|OR|NOT)$/.test(value)
    ? value : `"${value.replaceAll("\\", "\\\\").replaceAll('"', '\\"')}"`;
}

type BooleanToken = { kind: "term"; raw: string; qualified: boolean } | { kind: "AND" | "OR" | "NOT" | "(" | ")" };

/** Parentheses and uppercase operators are syntax only outside quoted values. */
function booleanTokens(input: string): BooleanToken[] {
  const result: BooleanToken[] = [];
  let position = 0;
  while (position < input.length) {
    if (/\s/.test(input[position])) { position++; continue; }
    const character = input[position];
    if (character === "(" || character === ")") {
      result.push({ kind: character }); position++; continue;
    }
    const start = position;
    let quoted = false;
    while (position < input.length) {
      const next = input[position];
      if (!quoted && /[\s()]/.test(next)) break;
      if (quoted && next === "\\" && (input[position + 1] === '"' || input[position + 1] === "\\")) {
        position += 2; continue;
      }
      if (next === '"') quoted = !quoted;
      position++;
    }
    if (quoted) fail("搜索中的引号未闭合");
    const raw = input.slice(start, position);
    if (raw === "AND" || raw === "OR" || raw === "NOT") result.push({ kind: raw });
    else result.push({ kind: "term", raw, qualified: !raw.startsWith('"') && raw.includes(":") });
  }
  return result;
}

export function parseMediaSearch(input: string): MediaSearchResult {
  try {
    if (input.length > MAX_SEARCH_LENGTH) fail("搜索语法过长（最多 {limit} 个字符）", { limit: MAX_SEARCH_LENGTH });
    if (/[\u0000-\u001f\u007f]/.test(input)) fail("搜索不能包含控制字符");
    const tokens = booleanTokens(input);
    const keys = tokens.flatMap((token) => token.kind === "term" && token.qualified
      ? [token.raw.slice(0, token.raw.indexOf(":")).toLowerCase()] : []);
    // Keep the compact legacy state for a simple query, including its phrase
    // search behavior. Boolean/repeated conditions use typed expression leaves.
    if (tokens.every((token) => token.kind === "term") && new Set(keys).size === keys.length)
      return parseFlatMediaSearch(input);

    let position = 0;
    let nodes = 0;
    function node<T extends FilterExpression>(expression: T): T {
      if (++nodes > 64) fail("布尔表达式过于复杂");
      return expression;
    }
    function atom(depth: number): FilterExpression {
      // Syntax nesting includes redundant parentheses; the final expression
      // separately enforces the backend's eight-node-level limit.
      if (depth > 64) fail("布尔表达式过于复杂");
      const token = tokens[position++];
      if (!token) return fail("布尔表达式缺少条件");
      if (token.kind === "NOT") return node({ op: "not", expr: atom(depth + 1) });
      if (token.kind === "(") {
        const expression = disjunction(depth + 1);
        if (tokens[position++]?.kind !== ")") fail("布尔表达式括号不匹配");
        return expression;
      }
      if (token.kind !== "term") return fail("布尔表达式缺少条件");
      let raw = token.raw;
      // Adjacent plain words retain the existing single substring search.
      if (!token.qualified) {
        while (tokens[position]?.kind === "term") {
          const next = tokens[position] as Extract<BooleanToken, { kind: "term" }>;
          if (next.qualified) break;
          raw += ` ${next.raw}`; position++;
        }
      }
      const parsed = parseFlatMediaSearch(raw);
      if (parsed.error) throw new SearchSyntaxError(parsed.error);
      return node({ op: "filter", filters: parsed.filters });
    }
    function conjunction(depth: number): FilterExpression {
      const children = [atom(depth)];
      while (position < tokens.length && tokens[position].kind !== "OR" && tokens[position].kind !== ")") {
        if (tokens[position].kind === "AND") position++;
        children.push(atom(depth));
      }
      return children.length === 1 ? children[0] : node({ op: "and", children });
    }
    function disjunction(depth: number): FilterExpression {
      const children = [conjunction(depth)];
      while (tokens[position]?.kind === "OR") {
        position++;
        children.push(conjunction(depth));
      }
      return children.length === 1 ? children[0] : node({ op: "or", children });
    }
    const expression = disjunction(1);
    if (position !== tokens.length) fail("布尔表达式括号不匹配");
    function checkDepth(part: FilterExpression, depth: number) {
      if (depth > 8) fail("布尔表达式过于复杂");
      if (part.op === "not") checkDepth(part.expr, depth + 1);
      else if (part.op !== "filter") part.children.forEach((child) => checkDepth(child, depth + 1));
    }
    checkDepth(expression, 1);
    return { filters: { ...emptyMediaFilters(), expression }, error: null };
  } catch (error) {
    if (error instanceof SearchSyntaxError) return { filters: null, error: error.detail };
    throw error;
  }
}

function formatRange(minimum: number | null, maximum: number | null, minExclusive: boolean, maxExclusive: boolean): string | null {
  if (minimum === null && maximum === null) return null;
  if (minimum === maximum && !minExclusive && !maxExclusive) return String(minimum);
  if (minimum === null) return `${maxExclusive ? "<" : "<="}${maximum}`;
  if (maximum === null) return `${minExclusive ? ">" : ">="}${minimum}`;
  return `${minExclusive ? ">" : ""}${minimum}..${maxExclusive ? "<" : ""}${maximum}`;
}
function displayDate(date: string): string { return `${date.slice(0, 4)}-${date.slice(4, 6)}-${date.slice(6, 8)}`; }

function formatFlatMediaSearch(filters: FilterCriteria): string {
  const tokens: string[] = [];
  const advanced = filters.advanced;
  if (filters.query !== "") tokens.push(quoteSearchValue(filters.query));
  if (advanced.mediaType !== "all") tokens.push(`type:${advanced.mediaType}`);
  const duration = formatRange(advanced.durationMin, advanced.durationMax, advanced.durationMinExclusive, advanced.durationMaxExclusive);
  if (duration !== null) tokens.push(`duration:${duration}`);
  const fps = formatRange(advanced.frameRateMin, advanced.frameRateMax, advanced.frameRateMinExclusive, advanced.frameRateMaxExclusive);
  if (fps !== null) tokens.push(`fps:${fps}`);
  if (advanced.resolution !== "all") tokens.push(`resolution:${RESOLUTION_LABELS.get(advanced.resolution)}`);
  if (advanced.videoCodec !== "") tokens.push(`codec:${quoteSearchValue(advanced.videoCodec)}`);
  if (advanced.audio !== "all") tokens.push(`audio:${advanced.audio === "with" ? "yes" : "no"}`);
  if (advanced.classification !== "all") tokens.push(`classified:${advanced.classification === "marked" ? "yes" : "no"}`);
  if (filters.tagQuery !== "") tokens.push(`tag:${quoteSearchValue(filters.tagQuery)}`);
  if (filters.dateFrom || filters.dateTo) {
    const lower = displayDate(filters.dateFrom); const upper = displayDate(filters.dateTo);
    const value = filters.dateFrom === filters.dateTo ? lower : !filters.dateFrom ? `<=${upper}` : !filters.dateTo ? `>=${lower}` : `${lower}..${upper}`;
    tokens.push(`date:${value}`);
  }
  return tokens.join(" ");
}

function formatExpression(expression: FilterExpression): string {
  if (expression.op === "filter") {
    const text = formatFlatMediaSearch(expression.filters) || "type:all";
    return booleanTokens(text).length > 1 ? `(${text})` : text;
  }
  if (expression.op === "not") {
    const text = formatExpression(expression.expr);
    return `NOT ${expression.expr.op === "and" || expression.expr.op === "or" ? `(${text})` : text}`;
  }
  return expression.children.map((child) => {
    const text = formatExpression(child);
    return child.op === "and" || child.op === "or" ? `(${text})` : text;
  }).join(expression.op === "and" ? " AND " : " OR ");
}

export function formatMediaSearch(filters: MediaFilters): string {
  return filters.expression ? formatExpression(filters.expression) : formatFlatMediaSearch(filters);
}
