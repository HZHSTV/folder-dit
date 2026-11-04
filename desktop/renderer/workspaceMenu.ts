import type { Translate } from "./i18n";
import type { WorkspaceLayout } from "./workspace";

/** Checkbox semantics expose panel visibility independently of the check icon. */
export function workspacePanelMenuItems(layout: WorkspaceLayout, t: Translate) {
  return ([
    ["preview", "显示预览"], ["library", "显示素材管理"], ["strip", "显示素材串"],
    ["classification", "显示分类操作区"], ["information", "显示素材信息"],
  ] as const).map(([panel, label]) => ({
    key: `panel:${panel}`,
    label: t(label),
    role: "menuitemcheckbox",
    "aria-checked": layout.visible[panel],
  }));
}
