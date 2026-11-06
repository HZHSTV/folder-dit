import type { TagRule } from "../shared/protocol";

// Match the Rust sibling-name comparison, including its ASCII case folding.
export const tagNameKey = (name: string) => name.trim().replace(/[A-Z]/g, (letter) => letter.toLowerCase());

export function duplicateRule(draft: TagRule, rules: TagRule[]): TagRule | undefined {
  return rules.find((rule) => rule.id !== draft.id && rule.tree === draft.tree &&
    rule.parent === draft.parent && tagNameKey(rule.name) === tagNameKey(draft.name));
}

export function duplicateGroups(rules: TagRule[]): TagRule[][] {
  const groups = new Map<string, TagRule[]>();
  for (const rule of rules) {
    const key = JSON.stringify([rule.tree, rule.parent, tagNameKey(rule.name)]);
    groups.set(key, [...(groups.get(key) ?? []), rule]);
  }
  return [...groups.values()].filter((group) => group.length > 1);
}
