import type { TagRule } from "../shared/protocol";
import { quoteSearchValue } from "./mediaSearch";

export interface TagSuggestion {
  /** Complete query after replacing the qualifier under the caret. */
  value: string;
  label: string;
  context: string;
}

interface QueryToken { start: number; end: number }

/** Incomplete quotes are expected while typing. Keep whitespace inside them
 * in the same token, using the search parser's quote/backslash escape rules. */
function tokenAtCaret(query: string, caret: number): QueryToken | null {
  let position = 0;
  while (position < query.length) {
    if (/\s/.test(query[position])) { position++; continue; }
    const start = position;
    let quoted = false;
    while (position < query.length) {
      const character = query[position];
      if (!quoted && /\s/.test(character)) break;
      if (quoted && character === "\\" && (query[position + 1] === '"' || query[position + 1] === "\\")) {
        position += 2;
        continue;
      }
      if (character === '"') quoted = !quoted;
      position++;
    }
    if (caret >= start && caret <= position) return { start, end: position };
  }
  return null;
}

export function decodedPrefix(value: string): string {
  if (!value.startsWith('"')) return value;
  let decoded = "";
  for (let index = 1; index < value.length; index++) {
    const character = value[index];
    if (character === '"') break;
    if (character === "\\" && (value[index + 1] === '"' || value[index + 1] === "\\")) decoded += value[++index];
    else decoded += character;
  }
  return decoded;
}

function ancestorPath(rule: TagRule, byId: ReadonlyMap<number, TagRule>): string {
  const names: string[] = [];
  const visited = new Set([rule.id]);
  let parent = rule.parent;
  while (parent !== null && !visited.has(parent)) {
    visited.add(parent);
    const ancestor = byId.get(parent);
    if (!ancestor) break;
    names.push(ancestor.name);
    parent = ancestor.parent;
  }
  return names.reverse().join(" / ");
}

export function suggestTags(query: string, caret: number, rules: readonly TagRule[]): TagSuggestion[] {
  if (!Number.isInteger(caret) || caret < 0 || caret > query.length) return [];
  const token = tokenAtCaret(query, caret);
  if (!token || caret < token.start + 4 || !/^tag:/i.test(query.slice(token.start, token.end))) return [];
  const prefix = decodedPrefix(query.slice(token.start + 4, caret)).toLowerCase();
  const before = query.slice(0, token.start);
  const after = query.slice(token.end);
  const byId = new Map(rules.map((rule) => [rule.id, rule]));
  const matches = new Map<string, { rule: TagRule; contexts: Set<string> }>();
  for (const rule of rules) {
    const name = rule.name.toLowerCase();
    if (!name.trim() || !name.includes(prefix)) continue;
    let match = matches.get(name);
    if (!match) {
      if (matches.size >= 10) continue;
      match = { rule, contexts: new Set() };
      matches.set(name, match);
    }
    const context = ancestorPath(rule, byId);
    if (context) match.contexts.add(context);
  }
  return [...matches.values()].map(({ rule, contexts }) => ({
    value: `${before}tag:${quoteSearchValue(rule.name)}${after || " "}`,
    label: rule.name,
    context: [...contexts].join(" · "),
  }));
}
