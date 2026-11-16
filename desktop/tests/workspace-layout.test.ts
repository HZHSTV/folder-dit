import assert from "node:assert/strict";
import test from "node:test";
import { createWorkspaceLayout, moveWorkspaceDivider, resizeWorkspaceColumns, resizeWorkspaceRows, visibleWorkspaceRows, visibleWorkspaceSizes, visibleWorkspaceColumnSize, WORKSPACE_ROW_MIN } from "../renderer/workspace";

const close = (actual: number, expected: number) => assert.ok(Math.abs(actual - expected) < 1e-8, `${actual} != ${expected}`);

test("hidden workspace rows retain their allocation while visible rows resize proportionally", () => {
  const layout = createWorkspaceLayout();
  layout.visible.strip = false;
  assert.deepEqual(visibleWorkspaceRows(layout), [0, 2]);
  const visible = visibleWorkspaceSizes(layout);
  close(visible[0] + visible[1], 100);
  const resized = resizeWorkspaceRows(layout, [600, 400]);
  assert.equal(resized.rows[1], layout.rows[1]);
  close(resized.rows[0] / resized.rows[2], 1.5);
  close(resized.rows.reduce((sum, size) => sum + size, 0), 100);
  resized.visible.strip = true;
  close(visibleWorkspaceSizes(resized)[1], 16);
  // Horizontal resizing cannot change another row or panel visibility.
  const columns = resizeWorkspaceColumns(resized, "top", [700, 300]);
  assert.equal(columns.top, 70);
  assert.equal(columns.bottom, resized.bottom);
  assert.deepEqual(columns.rows, resized.rows);
  assert.deepEqual(columns.visible, resized.visible);
});

test("rows survive with either child visible and all-hidden layout is representable", () => {
  const layout = createWorkspaceLayout();
  layout.visible.preview = false;
  layout.visible.classification = false;
  assert.deepEqual(visibleWorkspaceRows(layout), [0, 1, 2]);
  layout.visible.library = false;
  layout.visible.information = false;
  assert.deepEqual(visibleWorkspaceRows(layout), [1]);
  assert.deepEqual(visibleWorkspaceSizes(layout), [100]);
  layout.visible.strip = false;
  assert.deepEqual(visibleWorkspaceRows(layout), []);
  assert.deepEqual(visibleWorkspaceSizes(layout), []);
  assert.equal(resizeWorkspaceRows(layout, []), layout);
});

test("restoring a hidden row or narrowing the window cannot make other panels unusable", () => {
  const layout = createWorkspaceLayout();
  layout.visible.classification = false;
  layout.visible.information = false;
  const resized = resizeWorkspaceRows(layout, [24, 76]);
  assert.ok(resized.rows[0] < WORKSPACE_ROW_MIN[0]);
  resized.visible.information = true;
  const sizes = visibleWorkspaceSizes(resized);
  sizes.forEach((size, index) => assert.ok(size >= WORKSPACE_ROW_MIN[index]));
  close(sizes.reduce((sum, size) => sum + size, 0), 100);
  assert.equal(visibleWorkspaceColumnSize(85, 1600), 85);
  close(visibleWorkspaceColumnSize(85, 880), 75);
  close(visibleWorkspaceColumnSize(15, 880), 25);
  close(visibleWorkspaceColumnSize(10, 901), 220 / 901 * 100);
  close(visibleWorkspaceColumnSize(90, 901), 100 - 220 / 901 * 100);
  assert.equal(visibleWorkspaceColumnSize(85, 400), 50);
});

test("keyboard boundaries preserve neighboring minimums and unrelated row sizes", () => {
  assert.deepEqual(moveWorkspaceDivider([56, 16, 28], 0, 2, [24, 10, 18]), [58, 14, 28]);
  assert.deepEqual(moveWorkspaceDivider([56, 16, 28], 0, Infinity, [24, 10, 18]), [62, 10, 28]);
  assert.deepEqual(moveWorkspaceDivider([56, 16, 28], 0, -Infinity, [24, 10, 18]), [24, 48, 28]);
  assert.deepEqual(moveWorkspaceDivider([56, 16, 28], 1, Infinity, [24, 10, 18]), [56, 26, 18]);
  assert.deepEqual(moveWorkspaceDivider([56, 16, 28], 1, -Infinity, [24, 10, 18]), [56, 10, 34]);
  assert.deepEqual(moveWorkspaceDivider([50, 50], 0, 80, [25, 25]), [75, 25]);
});

test("invalid or zero measurements cannot corrupt restored workspace proportions", () => {
  const layout = createWorkspaceLayout();
  for (const sizes of [[0, 0, 0], [100, NaN, 100], [100, Infinity, 100], [-1, 20, 30], [100, 200]]) {
    assert.equal(resizeWorkspaceRows(layout, sizes), layout);
  }
  for (const sizes of [[0, 0], [NaN, 100], [100, Infinity], [-1, 200], [100]]) {
    assert.equal(resizeWorkspaceColumns(layout, "top", sizes), layout);
  }
  const preset = createWorkspaceLayout("preview");
  preset.rows[0] = 1;
  preset.visible.library = false;
  assert.equal(createWorkspaceLayout("preview").rows[0], 68);
  assert.equal(createWorkspaceLayout("preview").visible.library, true);
});
