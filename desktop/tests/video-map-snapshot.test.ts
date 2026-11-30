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

test("playback snapshots reuse map layout while selection and changed tree inputs stay live", async () => {
  const slots: any[] = [];
  let index = 0, layouts = 0;
  const react = {
    useId: () => "map-test",
    useRef(initial: unknown) { return slots[index++] ??= { current: initial }; },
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
  let startDrag: (node: Element) => ((key: string) => void) | undefined;
  const module = { exports: {} as { VideoMap: (props: unknown) => Node } };
  vm.runInNewContext(component, {
    module, exports: module.exports,
    require(name: string) {
      const imports: Record<string, unknown> = {
        "./NamedSelect": { NamedSelect: "Select", namedListbox: () => undefined },
        react, "react/jsx-runtime": { jsx, jsxs: jsx },
        antd: Object.fromEntries(["Alert", "Button", "Select", "Spin"].map((name) => [name, name])),
        "../format": format, "../videoMap": videoMap,
        "../useMapPan": { useMapPan: (_g: number, _a: boolean, start: typeof startDrag) => {
          startDrag = start;
          return { canvas: { current: null }, offset: { x: 0, y: 0 }, cancelGesture() {} };
        } },
        "../i18n": { useI18n: () => ({ locale: "en" }), translateBackend: (value: string) => value },
      };
      assert.ok(Object.hasOwn(imports, name), name);
      return imports[name];
    },
  });
  let state = {
    projectGeneration: 1, projectRoot: "/Sports", mapRevision: "0", selected: 0, preview: { seconds: 0 },
    dimensions: [{ id: "category", name: "Sport", order: 0 }],
    rules: [{ id: 1, tree: "category", name: "Running", parent: null, order: 0 }],
    items: [0, 1].map((index) => ({ index, mediaId: index + 1, name: `race${index}.mp4`,
      path: `day1/race${index}.mp4`, mediaType: "video", assignments: { category: [1] }, displayLabel: null as string | null })),
  };
  const commands: any[] = [];
  let finish!: () => void;
  const send = (command: unknown) => { commands.push(command); return new Promise<void>((resolve) => { finish = resolve; }); };
  const render = (active = true, isHost = true) => { index = 0; return module.exports.VideoMap({ state, active, send, isHost }); };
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
  // The key reads producer revisions, not any recreated media/rule arrays.
  const scalarState = new Proxy(state, { get(target, property, receiver) {
    assert.ok(!["items", "rules", "dimensions"].includes(String(property)));
    return Reflect.get(target, property, receiver);
  } });
  assert.equal(videoMap.mapProjectionKey(scalarState as any), videoMap.mapProjectionKey(state as any));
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
    () => { state.items.reverse().forEach((item, index) => { item.index = index; }); },
    () => { state.items[0]!.path = "day2/race1.mp4"; },
    () => { state.projectGeneration++; },
  ]) {
    const before = layouts; change(); state.mapRevision = String(Number(state.mapRevision) + 1); render();
    assert.equal(layouts, before + 1);
  }
  const first = (tree: Node) => find(tree, (node) => node.type === "g" && node.props["aria-description"] === "race0.mp4 · day1/race0.mp4")!;
  const second = (tree: Node) => find(tree, (node) => node.type === "g" && node.props["aria-description"] === "Finish · day2/race1.mp4")!;
  const beforeRender = render();
  assert.match(first(beforeRender).props["aria-label"], /^race0\.mp4 (?:✓ )?Video$/);
  first(beforeRender).props.onClick();
  second(beforeRender).props.onClick();
  assert.equal(commands.length, 1, "same-render rapid clicks cannot reuse a command guard");
  assert.equal(second(render()).props["aria-disabled"], true);
  const label = find(render(), (node) => node.props["data-map-drop"] === "inspector:1")!;
  assert.equal(label.props["aria-disabled"], true);
  assert.equal(label.props.disabled, false, "a pending assignment must keep its keyboard focus");
  label.props.onClick();
  assert.equal(commands.length, 1, "an aria-disabled inspector button blocks duplicate assignments");
  finish(); await Promise.resolve();
  second(render()).props.onClick();
  assert.equal(commands.length, 2);
  assert.notEqual(commands[0].index, commands[1].index);
  finish(); await Promise.resolve();
  first(render(false)).props.onClick();
  assert.equal(commands.length, 2, "hidden map controls cannot submit");
  const branch = (tree: Node) => find(tree, (node) => node.type === "g" && node.props["aria-expanded"] !== undefined)!;
  assert.equal(first(render()).props["aria-expanded"], undefined, "video leaves are not expandable");
  assert.equal(branch(render()).props["aria-expanded"], true);
  branch(render()).props.onClick();
  assert.equal(branch(render()).props["aria-expanded"], false);
  branch(render()).props.onClick();
  assert.equal(branch(render()).props["aria-expanded"], true);
  const videoNode = { getAttribute: () => "0" } as unknown as Element;
  render(true, false);
  assert.equal(startDrag!(videoNode), undefined, "a guest must select a video before dragging it");
  render();
  const revision = state.mapRevision;
  const drop = startDrag!(videoNode)!;
  state = { ...state, mapRevision: String(Number(revision) + 1) };
  render();
  drop("root/category:1");
  assert.deepEqual(JSON.parse(JSON.stringify(commands.at(-1))), {
    type: "map_reclassify", index: 0, mediaId: 2, projectGeneration: state.projectGeneration,
    expectedRevision: revision, assignments: [["category", 1]],
  }, "dropping a different video keeps its original identity and revision");
  finish(); await Promise.resolve();
  render();
  startDrag!(videoNode)!("inspector:clear");
  assert.deepEqual(JSON.parse(JSON.stringify(commands.at(-1).assignments)), [["category", null]]);
  finish(); await Promise.resolve();
  for (const changeGrouping of [
    (tree: Node) => find(tree, (node) => node.type === "Button" && node.props.children === "All videos")!.props.onClick(),
    (tree: Node) => find(tree, (node) => node.props["aria-label"] === "Add grouping dimension")!.props.onChange("category"),
    (tree: Node) => find(tree, (node) => node.type === "Button" && node.props.children === "Reverse order")!.props.onClick(),
    (tree: Node) => find(tree, (node) => node.type === "Button" && Array.isArray(node.props.children) && node.props.children.at(-1) === " ×")!.props.onClick(),
  ]) {
    branch(render()).props.onClick();
    assert.equal(branch(render()).props["aria-expanded"], false);
    changeGrouping(render());
    const regrouped = render();
    assert.equal(branch(regrouped).props["aria-expanded"], true, "regrouping opens the new tree");
    assert.ok(first(regrouped));
    assert.ok(second(regrouped));
  }
});
