import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import vm from "node:vm";
import { transformSync } from "esbuild";
import * as format from "../renderer/format";

type Node = { type: string; props: Record<string, any> };

for (const tape of [false, true]) test(`${tape ? "tape" : "clip"} scrubs cancel when Preview hides and start fresh on return`, () => {
  const source = readFileSync(new URL(`../renderer/components/${tape ? "SourceTapeTimeline" : "Preview"}.tsx`, import.meta.url), "utf8");
  const code = transformSync(source + (tape ? "" : "\nexport { Timeline };"), {
    loader: "tsx", format: "cjs", jsx: "automatic", target: "es2022",
  }).code;
  const slots: any[] = [];
  let index = 0;
  let effects: (() => void)[] = [];
  const react = {
    useState(initial: unknown) {
      const slot = slots[index++] ??= { value: initial };
      return [slot.value, (value: unknown) => { slot.value = value; }];
    },
    useRef(initial: unknown) { return slots[index++] ??= { current: initial }; },
    useMemo(factory: () => unknown) { index++; return factory(); },
    useEffect(effect: () => void, deps: unknown[]) {
      const slot = slots[index++] ??= {};
      if (!slot.deps || deps.some((dep, i) => !Object.is(dep, slot.deps[i]))) {
        slot.deps = deps; effects.push(effect);
      }
    },
  };
  const jsx = (type: string, props: Node["props"]) => ({ type, props });
  const module = { exports: {} as Record<string, (props: unknown) => Node> };
  vm.runInNewContext(code, {
    module, exports: module.exports,
    require(name: string) {
      const imports: Record<string, unknown> = {
        react, "react/jsx-runtime": { jsx, jsxs: jsx },
        antd: Object.fromEntries(["Button", "Tooltip", "Popover", "InputNumber"].map((name) => [name, name])),
        "@ant-design/icons": {}, "../format": format, "./SourceTapeTimeline": {},
        "../i18n": { useI18n: () => ({ locale: "en", t: (key: string) => key }) },
      };
      assert.ok(Object.hasOwn(imports, name), name); return imports[name];
    },
  });
  const commands: any[] = [];
  const state = { selected: 0, projectGeneration: 1, items: [{ index: 0, name: "clip.mp4" }],
    preview: { seconds: 2, duration: 10, splitIn: null, splitOut: null, bufferedRanges: [] },
    sourceTape: { revision: "tape-1", duration: 10, seconds: 2, segments: [{ index: 0, start: 0, duration: 10 }] } };
  const findRange = (node: Node): Node | undefined => {
    if (!node || typeof node !== "object") return;
    if (node.type === "input" && node.props["data-timeline"]) return node;
    for (const child of [node.props?.children].flat(Infinity)) {
      const found = findRange(child); if (found) return found;
    }
  };
  function render(active = true) {
    index = 0;
    const tree = module.exports[tape ? "SourceTapeTimeline" : "Timeline"]!({ state, active, send: (value: unknown) => { commands.push(value); } });
    const pending = effects; effects = []; pending.forEach((effect) => effect());
    return findRange(tree)!.props;
  }
  const event = (value: number) => ({ target: { value }, currentTarget: { value } });
  render().onPointerDown(); render().onChange(event(7)); render();
  const hidden = render(false);
  assert.equal(hidden.disabled, true);
  hidden.onPointerUp(event(7)); hidden.onBlur();
  const returned = render();
  returned.onPointerUp(event(7)); returned.onBlur();
  returned.onKeyUp({ key: "Home", currentTarget: { value: 0 } });
  assert.equal(commands.length, 0, "late events cannot resurrect the hidden gesture");
  render().onPointerDown(); render().onChange(event(6));
  render().onPointerUp(event(6)); render().onBlur();
  assert.equal(commands.length, 1);
  assert.equal(commands[0].type, tape ? "source_tape_seek" : "seek");
  assert.equal(commands[0].seconds, 6);
  render().onKeyDown({ key: "Home" }); render().onChange(event(0));
  render().onKeyUp({ key: "Home", currentTarget: { value: 0 } });
  assert.equal(commands.length, 2);
  render().onPointerDown(); state.projectGeneration++; render().onPointerUp(event(9));
  assert.equal(commands.length, 2, "project changes also cancel the gesture");
});
