export const WORKSPACE_PANELS = ["preview", "library", "strip", "classification", "information"] as const;
export type WorkspacePanel = typeof WORKSPACE_PANELS[number];
export type WorkspacePreset = "balanced" | "preview" | "classification";
export type WorkspaceRow = 0 | 1 | 2;

export interface WorkspaceLayout {
  /** Stored percentages include hidden rows so restoring a panel retains its space. */
  rows: [number, number, number];
  top: number;
  bottom: number;
  visible: Record<WorkspacePanel, boolean>;
}

export const WORKSPACE_ROW_MIN = [24, 10, 18] as const;
export const WORKSPACE_COLUMN_MIN = 220;

export function createWorkspaceLayout(preset: WorkspacePreset = "balanced"): WorkspaceLayout {
  const proportions = {
    balanced: { rows: [56, 16, 28] as [number, number, number], top: 50, bottom: 58 },
    preview: { rows: [68, 12, 20] as [number, number, number], top: 68, bottom: 58 },
    classification: { rows: [40, 12, 48] as [number, number, number], top: 45, bottom: 70 },
  }[preset];
  return {
    ...proportions,
    visible: { preview: true, library: true, strip: true, classification: true, information: true },
  };
}

export function visibleWorkspaceRows(layout: WorkspaceLayout): WorkspaceRow[] {
  const rows: WorkspaceRow[] = [];
  if (layout.visible.preview || layout.visible.library) rows.push(0);
  if (layout.visible.strip) rows.push(1);
  if (layout.visible.classification || layout.visible.information) rows.push(2);
  return rows;
}

function percentages(sizes: readonly number[]): number[] | null {
  if (!sizes.length || sizes.some((value) => !Number.isFinite(value) || value <= 0)) return null;
  const total = sizes.reduce((sum, size) => sum + size, 0);
  if (!Number.isFinite(total) || total <= 0) return null;
  return sizes.map((size) => size / total * 100);
}

export function visibleWorkspaceSizes(layout: WorkspaceLayout): number[] {
  const rows = visibleWorkspaceRows(layout);
  const shares = percentages(rows.map((row) => layout.rows[row]));
  if (!shares) return [];
  // A row resized while its sibling was hidden may fall below its minimum
  // when that sibling returns. Redistribute only space above the minima.
  const minimums = rows.map((row) => WORKSPACE_ROW_MIN[row]);
  const fitted = shares.map((share, index) => Math.max(share, minimums[index]));
  const overflow = fitted.reduce((sum, share) => sum + share, 0) - 100;
  if (overflow <= 0) return fitted;
  const available = fitted.reduce((sum, share, index) => sum + share - minimums[index], 0);
  return fitted.map((share, index) => share - overflow * (share - minimums[index]) / available);
}

/** Keep both columns usable after a window is narrowed since the last drag. */
export function visibleWorkspaceColumnSize(left: number, width: number): number {
  const minimum = Number.isFinite(width) && width > 0 ? Math.min(50, WORKSPACE_COLUMN_MIN / width * 100) : 25;
  return Math.max(minimum, Math.min(100 - minimum, left));
}

/** Convert measured splitter pixels while preserving the hidden rows' weights. */
export function resizeWorkspaceRows(layout: WorkspaceLayout, sizes: readonly number[]): WorkspaceLayout {
  const visible = visibleWorkspaceRows(layout);
  const shares = percentages(sizes);
  if (!shares || sizes.length !== visible.length) return layout;
  const budget = visible.reduce<number>((sum, row) => sum + layout.rows[row], 0);
  const rows: [number, number, number] = [...layout.rows];
  visible.forEach((row, index) => { rows[row] = shares[index] / 100 * budget; });
  return { ...layout, rows };
}

export function resizeWorkspaceColumns(layout: WorkspaceLayout, group: "top" | "bottom", sizes: readonly number[]): WorkspaceLayout {
  const shares = percentages(sizes);
  if (!shares || sizes.length !== 2) return layout;
  return { ...layout, [group]: shares[0] };
}

/** Move one boundary without resizing unrelated panels or crossing either minimum. */
export function moveWorkspaceDivider(
  sizes: readonly number[],
  index: number,
  delta: number,
  minimums: readonly number[],
): number[] {
  const next = [...sizes];
  if (!Number.isInteger(index) || index < 0 || index >= sizes.length - 1 || Number.isNaN(delta)
      || sizes.some((value) => !Number.isFinite(value) || value < 0)
      || minimums.length !== sizes.length || minimums.some((value) => !Number.isFinite(value) || value < 0)) return next;
  const lower = minimums[index] - sizes[index];
  const upper = sizes[index + 1] - minimums[index + 1];
  if (lower > upper) return next;
  const movement = Math.max(lower, Math.min(upper, delta));
  next[index] += movement;
  next[index + 1] -= movement;
  return next;
}
