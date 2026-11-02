import type { TagRule } from "../shared/protocol";
import { parseMediaSearch, quoteSearchValue } from "./mediaSearch";
import { decodedPrefix, suggestTags } from "./tagSuggestions";

export interface SearchSuggestion {
  value: string;
  label: string;
  context: string;
  hintKey?: string;
  caret: number;
  continueCompletion: boolean;
}

const QUALIFIERS = new Map<string, { hintKey: string; presets: readonly string[] }>([
  ["type", { hintKey: "素材类型", presets: ["video", "image", "all"] }],
  ["duration", { hintKey: "视频时长（秒）", presets: [">=10", "<1m", "10..60"] }],
  ["fps", { hintKey: "视频帧率（fps）", presets: ["24", "25", "30", "50", "60", ">=50"] }],
  ["resolution", { hintKey: "分辨率（短边）", presets: ["sd", "720p", "1080p", "4k"] }],
  ["codec", { hintKey: "视频编码筛选", presets: ["h264", "hevc", "prores"] }],
  ["audio", { hintKey: "视频音频", presets: ["yes", "no"] }],
  ["classified", { hintKey: "分类状态", presets: ["yes", "no"] }],
  ["tag", { hintKey: "分类或镜头标签", presets: [] }],
  // These are explicit example dates, not a claim about today's date or media.
  ["date", { hintKey: "拍摄日期", presets: ["2026-01-01", ">=2026-01-01", "<=2026-12-31", "2026-01-01..2026-12-31"] }],
]);

interface Token { start: number; end: number }
const OPERATORS = new Map([
  ["AND", "同时匹配条件"], ["OR", "匹配任一条件"], ["NOT", "排除条件"],
]);

/** A tolerant scan lets incomplete quoted values be completed while preventing
 * qualifier-like text inside quoted filenames from counting as used keys. */
function scanTokens(query: string): Token[] {
  const tokens: Token[] = [];
  let position = 0;
  while (position < query.length) {
    if (/\s/.test(query[position])) { position++; continue; }
    const start = position;
    if (query[position] === "(" || query[position] === ")") {
      tokens.push({ start, end: ++position });
      continue;
    }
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
    tokens.push({ start, end: position });
  }
  return tokens;
}

/** Complete the token at the caret without applying a filter or changing any
 * other text. Name completion deliberately leaves an incomplete key: draft. */
export function suggestSearch(query: string, caret: number, rules: readonly TagRule[]): SearchSuggestion[] {
  if (!Number.isInteger(caret) || caret < 0 || caret > query.length || query.length > 8192) return [];
  const tokens = scanTokens(query);
  let active = tokens.find(({ start, end }) => caret >= start && caret < end)
    ?? tokens.find(({ end }) => caret === end) ?? { start: caret, end: caret };
  // Before a closing parenthesis the caret still belongs to the preceding leaf.
  if (query.slice(active.start, active.end) === ")" && caret === active.start) {
    active = tokens.find(({ end }) => end === caret) ?? active;
  }
  let raw = query.slice(active.start, active.end);
  if (raw.startsWith('"')) return [];
  if (caret === active.end && (raw === "(" || OPERATORS.has(raw))) {
    active = { start: caret, end: caret };
    raw = "";
  }
  if (raw === ")") return [];
  const booleanContext = tokens.some(({ start, end }) => {
    const text = query.slice(start, end);
    return text === "(" || text === ")" || OPERATORS.has(text);
  });
  const used = new Set<string>();
  for (const token of tokens) {
    if (token === active) continue;
    const match = /^([a-z]+):/i.exec(query.slice(token.start, token.end));
    if (match && QUALIFIERS.has(match[1].toLowerCase())) used.add(match[1].toLowerCase());
  }
  const sourceBefore = query.slice(0, active.start);
  const before = sourceBefore + (active.start === active.end && sourceBefore !== "" && !/[\s(]$/.test(sourceBefore) ? " " : "");
  const after = query.slice(active.end);
  const prefix = query.slice(active.start, caret);
  const colon = raw.indexOf(":");

  function replacement(text: string, continueCompletion: boolean, delimiter = !continueCompletion): Pick<SearchSuggestion, "value" | "caret" | "continueCompletion"> {
    const separator = delimiter && !/^\s/.test(after) ? " " : "";
    const suffix = separator + after;
    return {
      value: before + text + suffix,
      caret: before.length + text.length + (delimiter ? 1 : 0),
      continueCompletion,
    };
  }

  if (colon < 0 || caret <= active.start + colon) {
    if (raw.includes('"') || /[^a-z]/i.test(prefix)) return [];
    const names = [...QUALIFIERS].filter(([key]) => (booleanContext || key === "tag" || !used.has(key)) && key.startsWith(prefix.toLowerCase()))
      .map(([key, { hintKey }]) => ({
        ...replacement(`${key}:`, true), label: `${key}:`, context: "", hintKey,
      }));
    const previous = tokens.filter(({ end }) => end <= active.start).at(-1);
    const previousText = previous ? query.slice(previous.start, previous.end) : "";
    const afterOperand = previousText === ")" || (previousText !== "" && !OPERATORS.has(previousText) && previousText !== "(" && parseMediaSearch(previousText).error === null);
    const allowedOperators = afterOperand ? ["AND", "OR", "NOT"] : previousText === "NOT" ? [] : ["NOT"];
    const operators = allowedOperators.filter((operator) => operator.startsWith(prefix)).map((operator) => ({
      ...replacement(operator, true, true), label: operator, context: "", hintKey: OPERATORS.get(operator)!,
    }));
    return [...names, ...operators];
  }

  const key = raw.slice(0, colon).toLowerCase();
  const qualifier = QUALIFIERS.get(key);
  if (!qualifier) return [];
  const valuePrefix = decodedPrefix(prefix.slice(colon + 1)).toLowerCase();
  const rawValue = decodedPrefix(raw.slice(colon + 1)).toLowerCase();
  const tokenIsComplete = caret === active.end && parseMediaSearch(raw).error === null;
  if (key === "tag") {
    const matches = suggestTags(raw, caret - active.start, rules);
    if (tokenIsComplete && matches.some(({ label }) => label.toLowerCase() === rawValue)) return [];
    return matches.filter(({ label }) => parseMediaSearch(`tag:${quoteSearchValue(label)}`).error === null).map((suggestion) => ({
      ...replacement(`tag:${quoteSearchValue(suggestion.label)}`, false), label: suggestion.label, context: suggestion.context,
    }));
  }
  // An exact completed value closes all suggestions, so Enter applies it once.
  if (tokenIsComplete && qualifier.presets.some((preset) => preset.toLowerCase() === rawValue)) return [];
  return qualifier.presets.filter((preset) => preset.toLowerCase().startsWith(valuePrefix)).map((preset) => ({
    ...replacement(`${key}:${preset}`, false),
    label: `${key}:${preset}`,
    context: "",
    hintKey: qualifier.hintKey,
  })).filter(({ label }) => parseMediaSearch(label).error === null);
}
