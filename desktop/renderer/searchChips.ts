import { parseMediaSearch } from "./mediaSearch";
import { decodedPrefix } from "./tagSuggestions";

export interface SearchChip {
  kind: "condition" | "text" | "operator" | "group" | "draft";
  /** UTF-16 offsets, matching input selectionStart/selectionEnd. */
  start: number;
  end: number;
  raw: string;
  value: string;
  labelKey?: string;
  valueKey?: string;
  implicit?: boolean;
}

const MAX_QUERY = 8192;
const MAX_CHIPS = 128;
const LABELS = new Map([
  ["type", "类型"], ["duration", "时长"], ["fps", "帧率"], ["resolution", "分辨率"],
  ["codec", "编码"], ["audio", "音频"], ["classified", "已分类"], ["tag", "标签"], ["date", "日期"],
]);
const TYPE_VALUES = new Map([["video", "视频"], ["image", "图片"], ["all", "所有素材"]]);
const OPERATORS = new Set(["AND", "OR", "NOT"]);
interface Token { start: number; end: number; raw: string }

/** Mirrors the parser's quote and boundary rules but retains incomplete terms
 * and exact ranges instead of throwing away the entire draft on a syntax error. */
function tokens(query: string): Token[] {
  const result: Token[] = [];
  let position = 0;
  while (position < query.length) {
    if (/\s/.test(query[position])) { position++; continue; }
    const start = position;
    if (query[position] === "(" || query[position] === ")") position++;
    else {
      let quoted = false;
      while (position < query.length) {
        const character = query[position];
        if (!quoted && /[\s()]/.test(character)) break;
        if (quoted && character === "\\" && (query[position + 1] === '"' || query[position + 1] === "\\")) {
          position += 2;
          continue;
        }
        if (character === '"') quoted = !quoted;
        position++;
      }
    }
    result.push({ start, end: position, raw: query.slice(start, position) });
  }
  return result;
}

function keyOf(raw: string): string | null {
  if (raw.startsWith('"') || !raw.includes(":")) return null;
  return raw.slice(0, raw.indexOf(":")).toLowerCase();
}
function isPlain(raw: string): boolean {
  return raw !== "(" && raw !== ")" && !OPERATORS.has(raw) && keyOf(raw) === null;
}
function draft(query: string, start: number, end: number): SearchChip {
  const raw = query.slice(start, end);
  return { kind: "draft", start, end, raw, value: raw.length <= MAX_QUERY ? raw : `${raw.slice(0, MAX_QUERY - 1)}…` };
}
function humanValue(key: string, value: string): string {
  if (key !== "duration" && key !== "fps" && key !== "date") return value;
  const symbols = (text: string) => text.replaceAll(">=", "≥").replaceAll("<=", "≤").replaceAll("..", "–");
  if (key === "fps") return `${symbols(value)} fps`;
  if (key === "date") return symbols(value);
  const parts = value.split("..");
  if (!parts.some((part) => /[smh]$/i.test(part))) return `${symbols(value)} s`;
  // Keep explicit units. A bare endpoint beside one with units means seconds.
  return symbols(parts.map((part) => part === "*" || /[smh]$/i.test(part) ? part : `${part}s`).join(".."));
}

export function describeSearch(query: string): SearchChip[] {
  if (query.length > MAX_QUERY || /[\u0000-\u001f\u007f]/.test(query)) return [draft(query, 0, query.length)];
  const source = tokens(query);
  const chips: SearchChip[] = [];
  for (let index = 0; index < source.length; index++) {
    const token = source[index];
    const { start } = token;
    let { end, raw } = token;
    if (OPERATORS.has(raw)) { chips.push({ kind: "operator", start, end, raw, value: raw }); continue; }
    if (raw === "(" || raw === ")") { chips.push({ kind: "group", start, end, raw, value: raw }); continue; }
    const key = keyOf(raw);
    if (key === null) {
      while (index + 1 < source.length && isPlain(source[index + 1].raw)) end = source[++index].end;
      raw = query.slice(start, end);
    }
    const parsed = parseMediaSearch(raw);
    if (parsed.error) { chips.push(draft(query, start, end)); continue; }
    if (key === null) {
      chips.push({ kind: "text", start, end, raw, value: parsed.filters.query });
      continue;
    }
    const labelKey = LABELS.get(key);
    if (!labelKey) { chips.push(draft(query, start, end)); continue; }
    const value = decodedPrefix(raw.slice(raw.indexOf(":") + 1));
    const normalized = value.toLowerCase();
    const valueKey = key === "type" ? TYPE_VALUES.get(normalized)
      : key === "audio" ? normalized === "yes" ? "有" : "无"
      : key === "classified" ? normalized === "yes" ? "是" : "否" : undefined;
    chips.push({ kind: "condition", start, end, raw, labelKey, value: humanValue(key, value), ...(valueKey ? { valueKey } : {}) });
  }

  const keys = source.map(({ raw }) => keyOf(raw)).filter((key) => key !== null);
  const booleanMode = source.some(({ raw }) => OPERATORS.has(raw) || raw === "(" || raw === ")") || new Set(keys).size !== keys.length;
  // The legacy flat parser joins plain words even across qualifiers. Showing
  // AND between separated text clusters would invent distinct text predicates.
  const separatedFlatText = !booleanMode && chips.filter(({ kind }) => kind === "text").length > 1;
  const annotated: SearchChip[] = [];
  const showImplicit = !separatedFlatText && parseMediaSearch(query).error === null;
  for (const chip of chips) {
    const previous = annotated.at(-1);
    const previousEndsOperand = previous && (previous.kind === "condition" || previous.kind === "text" || (previous.kind === "group" && previous.value === ")"));
    const beginsOperand = chip.kind === "condition" || chip.kind === "text" || (chip.kind === "group" && chip.value === "(") || (chip.kind === "operator" && chip.value === "NOT");
    if (showImplicit && previousEndsOperand && beginsOperand) {
      annotated.push({ kind: "operator", start: previous.end, end: chip.start, raw: query.slice(previous.end, chip.start), value: "AND", implicit: true });
    }
    annotated.push(chip);
  }
  if (annotated.length <= MAX_CHIPS) return annotated;
  const remainder = annotated[MAX_CHIPS - 1].start;
  return [...annotated.slice(0, MAX_CHIPS - 1), draft(query, remainder, query.length)];
}
