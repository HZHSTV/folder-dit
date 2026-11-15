import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import vm from "node:vm";
import { transformSync } from "esbuild";
import * as format from "../renderer/format";
import * as videoMap from "../renderer/videoMap";

const component = transformSync(readFileSync(new URL("../renderer/components/VideoMap.tsx", import.meta.url), "utf8"), {
  loader: "tsx", format: "cjs", jsx: "automatic", target: "es2022",
}).code;
type Node = { type: string; props: Record<string, any> };

test("playback snapshots reuse map layout while selection and changed tree inputs stay live", () => {
  const slots: any[] = [];
  let index = 0, layouts = 0;
  const react = {
    useState(initial: unknown) {
      const slot = slots[index++] ??= { value: initial };
      return [slot.value, (value: any) => { slot.value = typeof value === "function" ? value(slot.value) : value; }];
    },
    useEffect() {},
    useMemo(factory: () => unknown, deps: unknown[]) {
      const slot = slots[index++] ??= {};
      if (!slot.deps || deps.some((dep, i) => !Object.is(dep, slot.deps[i]))) {
        layouts++;
        slot.value = factory(); slot.deps = deps;
      }
      return slot.value;
    },
  };
  const jsx = (type: string, props: Node["props"]) => ({ type, props });
  const module = { exports: {} as { VideoMap: (props: unknown) => Node } };
  vm.runInNewContext(component, {
    module, exports: module.exports,
    require(name: string) {
      const imports: Record<string, unknown> = {
        react, "react/jsx-runtime": { jsx, jsxs: jsx },
        antd: Object.fromEntries(["Alert", "Button", "Select", "Spin"].map((name) => [name, name])),
        "../format": format, "../videoMap": videoMap,
        "../useMapPan": { useMapPan: () => ({ canvas: { current: null }, offset: { x: 0, y: 0 } }) },
        "../i18n": { useI18n: () => ({ locale: "en" }), translateBackend: (value: string) => value },
      };
      assert.ok(Object.hasOwn(imports, name), name);
      return imports[name];
    },
  });
  let state = {
    projectGeneration: 1, projectRoot: "/Sports", selected: 0, preview: { seconds: 0 },
    dimensions: [{ id: "category", name: "Sport", order: 0 }],
    rules: [{ id: 1, tree: "category", name: "Running", parent: null, order: 0 }],
    items: [0, 1].map((index) => ({ index, mediaId: index + 1, name: `race${index}.mp4`,
      path: `day1/race${index}.mp4`, mediaType: "video", assignments: { category: [1] }, displayLabel: null as string | null })),
  };
  const render = () => { index = 0; return module.exports.VideoMap({ state, active: true, send() {} }); };
  const find = (node: Node, predicate: (node: Node) => boolean): Node | undefined => {
    if (!node || typeof node !== "object") return;
    if (predicate(node)) return node;
    for (const child of [node.props?.children].flat(Infinity)) {
      const result = find(child, predicate); if (result) return result;
    }
  };
  find(render(), (node) => node.props["aria-label"] === "Add grouping dimension")!.props.onChange("category");
  render();
  const beforePlayback = layouts;
  for (let tick = 1; tick <= 50; tick++) {
    state = structuredClone(state);
    state.preview.seconds = tick / 10;
    render();
  }
  assert.equal(layouts, beforePlayback);
  state.selected = 1;
  assert.equal(find(render(), (node) => node.type === "h2")!.props.children, "race1.mp4");
  assert.equal(layouts, beforePlayback);
  for (const change of [
    () => { state.items[1]!.assignments.category = []; },
    () => { state.items[1]!.displayLabel = "Finish"; },
    () => { state.rules[0]!.name = "Sprint"; },
    () => { state.dimensions[0]!.name = "Event"; },
    () => { state.items.reverse(); },
    () => { state.items[0]!.path = "day2/race1.mp4"; },
    () => { state.projectGeneration++; },
  ]) {
    const before = layouts; change(); render();
    assert.equal(layouts, before + 1);
  }
});
