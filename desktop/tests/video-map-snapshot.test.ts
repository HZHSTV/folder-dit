import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import vm from "node:vm";
import { transformSync } from "esbuild";
import * as format from "../renderer/format";
import * as videoMap from "../renderer/videoMap";
import * as mediaSearch from "../renderer/mediaSearch";
import type { MediaFilters } from "../shared/protocol";

const component = transformSync(readFileSync(new URL("../renderer/components/VideoMap.tsx", import.meta.url), "utf8"), {
  loader: "tsx", format: "cjs", jsx: "automatic", target: "es2022",
}).code;
type Node = { type: string; props: Record<string, any> };

test("playback snapshots reuse map layout while selection and changed tree inputs stay live", async (t) => {
  const slots: any[] = [];
  const effects: (() => void)[] = [];
  const cameraPositions: { x: number; y: number }[] = [];
  const viewport = { clientWidth: 900, clientHeight: 640 };
  let resize: (() => void) | undefined;
  const requests: { filters: MediaFilters; generation: number; revision: string; resolve: (indices: number[]) => void; reject: (message: string) => void }[] = [];
  let canceledGestures = 0;
  let index = 0, layouts = 0;
  const react = {
    useId: () => "map-test",
    useRef(initial: unknown) { return slots[index++] ??= { current: initial }; },
    useState(initial: unknown) {
      const slot = slots[index++] ??= { value: initial };
      return [slot.value, (value: any) => { slot.value = typeof value === "function" ? value(slot.value) : value; }];
    },
    useEffect(effect: () => void | (() => void), deps: unknown[]) {
      const slot = slots[index++] ??= {};
      if (!slot.deps || deps.some((dep, i) => !Object.is(dep, slot.deps[i]))) {
        slot.deps = deps;
        effects.push(() => { slot.cleanup?.(); slot.cleanup = effect(); });
      }
    },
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
    window: { folder: { searchVideoMap: (filters: MediaFilters, generation: number, revision: string) => new Promise<number[]>((resolve, reject) => {
      requests.push({ filters, generation, revision, resolve, reject });
    }) } },
    ResizeObserver: class {
      constructor(private callback: () => void) {}
      observe() { resize = this.callback; }
      disconnect() { resize = undefined; }
    },
    require(name: string) {
      const imports: Record<string, unknown> = {
        "./NamedSelect": { NamedSelect: "Select", namedListbox: () => undefined },
        "./SearchQueryField": { SearchQueryField: "SearchQueryField" },
        react, "react/jsx-runtime": { jsx, jsxs: jsx },
        antd: Object.fromEntries(["Alert", "Button", "Checkbox", "Input", "Select"].map((name) => [name, name])),
        "../format": format, "../videoMap": videoMap, "../mediaSearch": mediaSearch,
        "../useMapPan": { useMapPan: (_g: number, _a: boolean, start: typeof startDrag) => {
          startDrag = start;
          return { canvas: { current: viewport }, offset: { x: 0, y: 0 },
            cancelGesture() { canceledGestures++; }, setPan(next: { x: number; y: number }) { cameraPositions.push(next); } };
        } },
        "../i18n": { useI18n: () => ({ locale: "en", t: (key: string) => key }), translateBackend: (value: string) => value },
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
      path: `day1/race${index}.mp4`, mediaType: "video", assignments: { category: [1] } as Record<string, number[]>, displayLabel: null as string | null })),
  };
  const commands: any[] = [];
  let finish!: () => void;
  const send = (command: unknown) => { commands.push(command); return new Promise<void>((resolve) => { finish = resolve; }); };
  const render = (active = true, isHost = true) => {
    index = 0;
    const tree = module.exports.VideoMap({ state, active, send, isHost });
    for (const effect of effects.splice(0)) effect();
    return tree;
  };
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
    (tree: Node) => find(tree, (node) => node.type === "Button" && node.props.children === "Ungroup videos")!.props.onClick(),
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
  await t.test("hide fully unlabeled videos before counting, laying out and fitting the map", () => {
    const checkbox = () => find(render(), (node) => node.type === "Checkbox" && node.props.children === "Hide unlabeled videos")!;
    const clip = (index: number) => find(render(), (node) => node.props["data-map-video"] === index);
    const fit = () => find(render(), (node) => node.type === "Button" && node.props.children === "Fit")!;
    const inspector = () => find(render(), (node) => node.type === "h2")!.props.children;
    const template = state.items[0]!;
    state.items = Array.from({ length: 2050 }, (_, index) => ({
      ...template, index, mediaId: index + 1, name: `clip-${index}.mp4`, displayLabel: null, assignments: {},
    }));
    state.selected = 0;
    state.dimensions.push({ id: "dimension:3", name: "Venue", order: 1 });
    state.rules.push({ id: 2, tree: "dimension:3", parent: null, name: "Indoor", order: 0 });
    state.items[0]!.assignments = { "removed-dimension": [1] };
    state.items[1]!.assignments = { category: [], "dimension:3": [2] };
    state.items[2]!.mediaType = "image";
    state.items[2]!.assignments = { category: [1] };
    state.mapRevision = "100";
    find(render(), (node) => node.props["aria-label"] === "Add grouping dimension")!.props.onChange("category");
    const beforeCommands = commands.length;
    const beforeGestures = canceledGestures;
    assert.equal(checkbox().props.checked, false);
    assert.ok(find(render(), (node) => node.type === "Alert"), "unfiltered clips exceed the projection budget");
    checkbox().props.onChange({ target: { checked: true } });
    assert.ok(clip(1), "an endpoint in a dimension outside the grouping keeps the clip");
    assert.equal(clip(0), undefined);
    assert.equal(clip(2), undefined);
    assert.equal(canceledGestures, beforeGestures + 1);
    assert.match(branch(render()).props["aria-description"], /1 videos/);
    assert.ok(find(render(), (node) => node.props["data-map-drop"] === "root/category:missing"),
      "a partially labeled video stays in its unassigned grouping branch");
    assert.equal(cameraPositions.length, 1);
    const drawing = find(render(), (node) => node.type === "svg")!;
    assert.equal(cameraPositions[0]!.x, (900 - drawing.props.width) / 2);
    assert.equal(cameraPositions[0]!.y, (640 - 64 - 32 - drawing.props.height) / 2);
    assert.equal(inspector(), "clip-0.mp4", "a hidden clip stays selected and editable");
    render(false);
    assert.equal(checkbox().props.checked, true);
    state.items[0]!.assignments = { category: [1] };
    state.mapRevision = "101";
    assert.ok(clip(0));
    assert.equal(cameraPositions.length, 1, "assignment revisions and tab switches keep the camera");
    find(render(), (node) => node.props.children === "Ungroup videos")!.props.onClick();
    assert.equal(checkbox().props.checked, true);
    state.items[0]!.assignments = {};
    state.items[1]!.assignments = { category: [] };
    state.mapRevision = "102";
    assert.equal(find(render(), (node) => node.type === "svg"), undefined);
    assert.equal(find(render(), (node) => node.props.role === "status")!.props.children, "No labeled videos to show");
    assert.equal(fit().props.disabled, true);
    state.items = state.items.slice(0, 2);
    state.mapRevision = "103";
    checkbox().props.onChange({ target: { checked: false } });
    assert.ok(clip(0));
    assert.ok(clip(1));
    assert.equal(fit().props.disabled, false);
    assert.equal(cameraPositions.length, 2);
    assert.equal(commands.length, beforeCommands);
    state.items = [];
    state.mapRevision = "104";
    checkbox().props.onChange({ target: { checked: true } });
    assert.equal(find(render(), (node) => node.props.role === "status")!.props.children, "No videos to show");
    state.items = [{ ...template, index: 0, assignments: { category: [1] } }];
    state.mapRevision = "105";
    viewport.clientWidth = 0;
    render();
    assert.equal(cameraPositions.length, 2, "an initially empty result waits for a measurable viewport");
    viewport.clientWidth = 900;
    resize!();
    assert.equal(cameraPositions.length, 3);
    state.mapRevision = "106";
    render();
    assert.equal(cameraPositions.length, 3, "the deferred fit is consumed exactly once");
    state.items[0]!.assignments = {};
    state.mapRevision = "107";
    render();
    state.items[0]!.assignments = { category: [1] };
    state.mapRevision = "108";
    render();
    assert.equal(cameraPositions.length, 4, "when the last label was cleared, the first new label fits again");
    state.items[0]!.assignments = {};
    state.mapRevision = "109";
    render();
    state.projectGeneration++;
    render();
    assert.equal(checkbox().props.checked, false, "a new project starts with all videos visible");
    assert.ok(clip(0));
    assert.equal(cameraPositions.length, 4, "a pending fit from an old empty project is discarded");
  });
  await t.test("Boolean search validates drafts and uses only results for its current revision", async () => {
    const template = state.items[0]!;
    state.items = [0, 1, 2].map((index) => ({ ...template, index, name: `video-${index}`, assignments: index === 1 ? { category: [1] } : {} as Record<string, number[]> }));
    state.mapRevision = "200";
    const input = () => find(render(), (node) => node.type === "SearchQueryField" && node.props.label === "Search Video Map")!;
    const form = () => find(render(), (node) => node.type === "form" && node.props.role === "search")!;
    const type = (text: string) => input().props.onChange(text);
    const submit = () => { form().props.onSubmit({ preventDefault() {} }); render(); };
    const clip = (index: number) => find(render(), (node) => node.props["data-map-video"] === index);
    const status = () => find(render(), (node) => node.props.role === "status")?.props.children;
    const settled = async () => { await Promise.resolve(); render(); };
    const apiCount = commands.length;
    const query = 'NOT tag:"Archive" AND (type:video OR duration:>=60)';
    assert.equal(input().props.rules, state.rules, "map completion uses the current project rules");
    assert.equal(find(render(false), (node) => node.type === "SearchQueryField")!.props.active, false);
    type(query);
    assert.equal(requests.length, 0, "typing alone leaves the graph unchanged");
    submit();
    assert.equal(status(), "Searching Video Map…");
    assert.equal(clip(0), undefined, "a pending search does not expose the unfiltered graph");
    assert.deepEqual(requests[0]!.filters, mediaSearch.parseMediaSearch(query).filters);
    assert.equal(requests[0]!.generation, state.projectGeneration);
    assert.equal(requests[0]!.revision, "200");
    requests[0]!.resolve([0, 1]); await settled();
    assert.ok(clip(0)); assert.ok(clip(1)); assert.equal(clip(2), undefined);
    const beforeRefresh = cameraPositions.length;
    for (let tick = 0; tick < 10; tick++) { state.preview.seconds = tick; render(tick % 2 === 0); }
    assert.equal(requests.length, 1);
    assert.equal(cameraPositions.length, beforeRefresh);
    type("tag:x OR (");
    assert.equal(input().props.invalid, true);
    assert.equal(find(render(), (node) => node.props.role === "alert")!.props.id, input().props.errorId);
    submit();
    assert.ok(clip(1)); assert.equal(clip(2), undefined); assert.equal(requests.length, 1);
    type("tag:Venue"); submit();
    requests[1]!.reject("Unknown tag"); await settled();
    assert.equal(input().props.value, "tag:Venue");
    assert.ok(clip(0)); assert.equal(clip(2), undefined, "server validation also preserves the accepted projection");
    type(query); state.mapRevision = "201"; render();
    requests[2]!.reject("视频地图已更新，请等待界面刷新后重试"); await settled();
    assert.equal(status(), "Searching Video Map…");
    assert.equal(requests.length, 3, "stale responses wait for the next map revision");
    state.mapRevision = "202"; render();
    state.mapRevision = "203"; render();
    requests[3]!.resolve([2]); await settled();
    assert.equal(clip(2), undefined, "an obsolete response cannot supply the current membership");
    requests[4]!.resolve([1, 2]); await settled();
    assert.equal(clip(0), undefined); assert.ok(clip(1)); assert.ok(clip(2));
    assert.equal(cameraPositions.length, beforeRefresh, "reevaluating a nonempty search preserves the camera");
    find(render(), (node) => node.type === "Checkbox")!.props.onChange({ target: { checked: true } });
    assert.ok(clip(1)); assert.equal(clip(2), undefined);
    type("type:image"); submit();
    requests[5]!.resolve([]); await settled();
    assert.equal(status(), "No videos match the current map filters");
    state.mapRevision = "204"; render();
    requests[6]!.resolve([1]); await settled();
    assert.ok(clip(1));
    type("tag:pending"); submit();
    find(render(), (node) => node.type === "Button" && node.props.children === "Clear search")!.props.onClick();
    assert.ok(clip(1)); assert.equal(clip(2), undefined, "clearing a search keeps the independent checkbox");
    requests[7]!.resolve([]); await settled();
    assert.ok(clip(1)); assert.equal(input().props.value, "");
    type(query); submit();
    state.projectGeneration++; render(); render();
    requests[8]!.resolve([]); await settled();
    assert.equal(input().props.value, ""); assert.ok(clip(0)); assert.ok(clip(1)); assert.ok(clip(2));
    assert.equal(commands.length, apiCount, "query and clearing are local reads");
  });
});
