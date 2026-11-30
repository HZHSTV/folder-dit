import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import vm from "node:vm";
import { transformSync } from "esbuild";

const code = transformSync(readFileSync(new URL("../renderer/useMapPan.ts", import.meta.url), "utf8"), {
  loader: "ts", format: "cjs", target: "es2022",
}).code;

class Target {
  listeners = new Map<string, (event: any) => void>();
  captured = new Set<number>();
  clientHeight = 600;
  compact = false;
  matchMedia() { return { matches: this.compact }; }
  hit: Target | null = null;
  ownerDocument = { elementFromPoint: () => this.hit };
  contains(hit: Target) { return hit === this.hit; }
  getAttribute() { return "shot-7"; }
  constructor(private node = false) {}
  addEventListener(name: string, fn: (event: any) => void) { this.listeners.set(name, fn); }
  removeEventListener(name: string) { this.listeners.delete(name); }
  setPointerCapture(id: number) { this.captured.add(id); }
  hasPointerCapture(id: number) { return this.captured.has(id); }
  releasePointerCapture(id: number) { this.captured.delete(id); }
  closest(selector: string) { return this.node || selector === ".video-map-page" ? this : null; }
  fire(name: string, props: Record<string, unknown> = {}) {
    const event = {
      target: this, pointerId: 7, isPrimary: true, button: 0, buttons: 1, clientX: 100, clientY: 100,
      detail: 1, deltaMode: 0, deltaX: 0, deltaY: 0, shiftKey: false, ctrlKey: false, metaKey: false,
      prevented: false, stopped: false,
      preventDefault() { this.prevented = true; }, stopPropagation() { this.stopped = true; }, ...props,
    };
    this.listeners.get(name)?.(event);
    return event;
  }
}

// Exercise the actual hook's pointer/capture lifecycle without a DOM dependency.
function mount(startVideoDrag?: (target: Element) => ((key: string) => void) | undefined) {
  const canvas = new Target();
  const node = new Target(true);
  const window = new Target();
  const slots: any[] = [];
  let index = 0;
  let effects: (() => void)[] = [];
  const react = {
    useRef(initial: unknown) { return slots[index++] ??= { current: initial }; },
    useState(initial: unknown) {
      const slot = slots[index++] ??= { value: initial };
      return [slot.value, (value: unknown) => { slot.value = value; }];
    },
    useEffect(effect: () => (() => void) | undefined, deps: unknown[]) {
      const slot = slots[index++] ??= {};
      if (!slot.deps || deps.some((dep, i) => !Object.is(dep, slot.deps[i]))) {
        slot.deps = deps;
        effects.push(() => { slot.cleanup?.(); slot.cleanup = effect(); });
      }
    },
  };
  const module = { exports: {} as { useMapPan: typeof import("../renderer/useMapPan").useMapPan } };
  vm.runInNewContext(code, { module, exports: module.exports, window, require: () => react });
  function render(generation = 1, active = true) {
    index = 0;
    const view = module.exports.useMapPan(generation, active, startVideoDrag);
    view.canvas.current = canvas as unknown as HTMLDivElement;
    const pending = effects; effects = [];
    pending.forEach((effect) => effect());
    return view;
  }
  render();
  return { canvas, node, window, render };
}

test("node drags pan beyond content bounds, retain capture, and suppress only pointer clicks", () => {
  const { canvas, node, render } = mount();
  canvas.fire("pointerdown", { target: node });
  assert.ok(node.hasPointerCapture(7));
  canvas.fire("pointermove", { clientX: 102, clientY: 101 });
  assert.equal(render().offset.x, 0);
  canvas.fire("pointerup");
  assert.ok(!node.hasPointerCapture(7));
  assert.ok(!canvas.fire("click").stopped);

  canvas.fire("pointerdown", { target: node });
  // Captured events keep arriving even beyond the canvas edge.
  canvas.fire("pointermove", { clientX: 1200, clientY: 800 });
  assert.equal(render().offset.x, 1100);
  assert.equal(render().offset.y, 700);
  assert.ok(render().dragging);
  canvas.fire("pointerup");
  assert.ok(!render().dragging);
  assert.ok(canvas.fire("click").stopped);
  assert.ok(!canvas.fire("click", { detail: 0 }).stopped);

  canvas.fire("pointerdown", { target: node });
  canvas.fire("pointermove", { clientX: -1200, clientY: -800 });
  assert.equal(render().offset.x, -200);
  assert.equal(render().offset.y, -200);
  canvas.fire("pointerup");
  assert.ok(!canvas.fire("click", { detail: 0 }).stopped);
});

test("cancel, lost capture, blur, reset and project changes finish a gesture without a stuck drag", () => {
  for (const end of ["pointercancel", "lostpointercapture", "blur", "reset", "project"]) {
    const { canvas, node, window, render } = mount();
    canvas.fire("pointerdown", { target: node });
    canvas.fire("pointermove", { clientX: 180, clientY: 160 });
    if (end === "blur") window.fire("blur");
    else if (end === "reset") render().resetPan();
    else if (end === "project") render(2);
    else canvas.fire(end);
    const generation = end === "project" ? 2 : 1;
    const offset = render(generation).offset;
    assert.ok(!node.hasPointerCapture(7), end);
    assert.ok(!render(generation).dragging, end);
    canvas.fire("pointermove", { clientX: 400, clientY: 400 });
    assert.equal(render(generation).offset, offset, end);
    if (end === "reset" || end === "project") assert.equal(offset.x, 0);
    canvas.fire("pointerdown", { target: node });
    canvas.fire("pointerup");
    assert.ok(!canvas.fire("click").stopped, end);
  }
});

test("wheel and trackpad pan in both directions while browser zoom remains available", () => {
  const { canvas, window, render } = mount();
  assert.ok(canvas.fire("wheel", { deltaX: -20, deltaY: 35 }).prevented);
  assert.equal(render().offset.x, 20);
  assert.equal(render().offset.y, -35);
  canvas.fire("wheel", { deltaY: -2, deltaMode: 1, shiftKey: true });
  assert.equal(render().offset.x, 52);
  assert.equal(render().offset.y, -35);
  assert.ok(!canvas.fire("wheel", { deltaY: 5, ctrlKey: true }).prevented);
  assert.equal(render().offset.y, -35);
  window.compact = true;
  assert.ok(!canvas.fire("wheel", { deltaY: 100 }).prevented);
  assert.equal(render().offset.y, -35);
  assert.ok(canvas.fire("wheel", { deltaY: 10, shiftKey: true }).prevented);
  assert.equal(render().offset.x, 42);
  // Fit/zoom can place the camera; the next gesture starts at that position.
  render().setPan({ x: 80, y: 60 });
  canvas.fire("pointerdown");
  canvas.fire("pointermove", { clientX: 120, clientY: 130 });
  assert.equal(render().offset.x, 100);
  assert.equal(render().offset.y, 90);
});

test("switching away cancels pointer capture but retains the camera when the map tab returns", () => {
  const { canvas, node, render } = mount();
  canvas.fire("pointerdown", { target: node });
  canvas.fire("pointermove", { clientX: 180, clientY: 160 });
  render(1, false);
  assert.ok(!node.hasPointerCapture(7));
  assert.ok(!render(1, false).dragging);
  canvas.fire("pointermove", { clientX: 300, clientY: 200 });
  assert.equal(render(1, true).offset.x, 80);
  assert.equal(render().offset.y, 60);
  canvas.fire("pointerdown", { target: node });
  canvas.fire("pointermove", { clientX: 120, clientY: 130 });
  assert.equal(render().offset.x, 100);
  assert.equal(render().offset.y, 90);
});

test("pan buttons use the latest offset and cancel a pointer gesture", () => {
  const { canvas, node, render } = mount();
  canvas.fire("pointerdown", { target: node });
  canvas.fire("pointermove", { clientX: 180, clientY: 160 });
  render().panBy({ x: -60, y: 0 });
  assert.equal(render().offset.x, 20);
  assert.equal(render().offset.y, 60);
  assert.ok(!node.hasPointerCapture(7));
  render().panBy({ x: 0, y: -60 });
  assert.equal(render().offset.y, 0);
});

test("dragging a video highlights a branch, leaves the camera fixed and submits only on pointer-up", () => {
  const drops: string[] = [];
  const { canvas, node, window, render } = mount(() => (key) => drops.push(key));
  canvas.hit = new Target(true);
  const begin = () => {
    canvas.fire("pointerdown", { target: node });
    canvas.fire("pointermove", { clientX: 180, clientY: 160 });
    assert.equal(render().dropTarget, "shot-7");
    assert.equal(render().offset.x, 0);
  };
  begin();
  canvas.fire("pointerup", { clientX: 180, clientY: 160 });
  assert.deepEqual(drops, ["shot-7"]);
  assert.ok(canvas.fire("click").stopped);
  for (const end of ["pointercancel", "lostpointercapture", "blur", "tab"]) {
    begin();
    if (end === "blur") window.fire("blur");
    else if (end === "tab") render(1, false);
    else canvas.fire(end);
    canvas.fire("pointerup");
    assert.equal(render().dropTarget, null);
    assert.deepEqual(drops, ["shot-7"]);
  }
  begin();
  canvas.hit = null;
  canvas.fire("pointerup");
  assert.deepEqual(drops, ["shot-7"], "releasing outside a target cannot write tags");
});
