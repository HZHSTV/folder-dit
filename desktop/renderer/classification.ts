import { useState } from "react";
import type { AppState, MediaItem, TagDimension, TagRule, TagTree } from "../shared/protocol";
import type { Run } from "./useBackend";

export function nextUnmarkedDimension(
  panes: readonly TagDimension[], rules: readonly TagRule[], item: MediaItem | undefined, after?: TagTree,
): TagTree | undefined {
  const start = panes.findIndex((pane) => pane.id === after) + 1;
  for (let offset = 0; offset < panes.length; offset++) {
    const tree = panes[(start + offset) % panes.length]!.id;
    if (!item?.assignments[tree]?.length && rules.some((rule) => rule.tree === tree)) return tree;
  }
}

interface PaneState {
  generation: number | undefined;
  selected: number | null | undefined;
  rulesRevision: string | undefined;
  hidden: TagTree[];
  active?: TagTree;
  repeat?: { key: string; tree: TagTree };
}

export function useClassification(state: AppState | null, item: MediaItem | undefined, run: Run) {
  const generation = state?.projectGeneration;
  const selected = state?.selected;
  const rulesRevision = state?.rulesRevision;
  const [saved, setSaved] = useState<PaneState>({ generation, selected, rulesRevision, hidden: [] });
  const hidden = saved.generation === generation ? saved.hidden : [];
  const panes = state?.dimensions.filter((pane) => !hidden.includes(pane.id)) ?? [];
  const available = (tree?: TagTree) => panes.some((pane) => pane.id === tree);
  const sameItem = saved.generation === generation && saved.selected === selected;
  const active = sameItem && available(saved.active) ? saved.active
    : nextUnmarkedDimension(panes, state?.rules ?? [], item) ?? panes[0]?.id;
  const local: PaneState = { generation, selected, rulesRevision, hidden, active };
  if (!sameItem || saved.rulesRevision !== rulesRevision || saved.active !== active) setSaved(local);

  const focus = (tree: TagTree) => setSaved({ ...local, active: tree });
  function togglePane(tree: TagTree) {
    const opening = hidden.includes(tree);
    setSaved({
      ...local, active: opening ? tree : active,
      hidden: opening ? hidden.filter((id) => id !== tree) : [...hidden, tree],
    });
  }

  function toggleLabels(ids: number[], tree: TagTree, key?: string) {
    if (!state || !item || !ids.length) return;
    const initiated: PaneState = { ...local, active: tree };
    setSaved(initiated);
    const rule = state.rules.find((rule) => rule.tree === tree && ids.includes(rule.id));
    if (!rule) return;
    void run(async () => {
      await window.folder.command(ids.length === 1
        ? { type: "apply_tag", id: ids[0]!, toggle: true }
        : { type: "apply_tags", ids, toggle: true });
      const result = await window.folder.getState();
      if (!result || result.projectGeneration !== generation || result.selected !== selected || result.rulesRevision !== rulesRevision) return;
      const updated = result.items.find((entry) => entry.index === selected);
      if (!updated) return;
      const applied = updated.assignments[tree]?.at(-1) === rule.id;
      const next = applied ? nextUnmarkedDimension(panes, result.rules, updated, tree) : undefined;
      // Ignore an acknowledgement after the user has focused or hidden another pane.
      setSaved((current) => current !== initiated ? current : {
        ...current, active: next ?? tree, repeat: key && applied ? { key, tree } : undefined,
      });
    });
  }
  return { panes, active, repeat: sameItem ? saved.repeat : undefined, focus, togglePane, toggleLabels };
}
export type Classification = ReturnType<typeof useClassification>;
