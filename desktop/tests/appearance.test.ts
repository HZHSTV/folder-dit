import assert from "node:assert/strict";
import { test } from "node:test";
import {
  createSystemAppearanceStore,
  resolveAppearance,
} from "../renderer/appearance";
import type { AppearanceMode } from "../shared/protocol";

class SystemPreference extends EventTarget {
  matches = false;
  change(dark: boolean) {
    this.matches = dark;
    this.dispatchEvent(new Event("change"));
  }
}

test("Auto tracks live system changes while explicit modes keep overriding them", () => {
  const query = new SystemPreference();
  const store = createSystemAppearanceStore(query);
  let mode: AppearanceMode = "auto";
  const appearances: string[] = [];
  const render = () =>
    appearances.push(resolveAppearance(mode, store.getSnapshot()));
  const unsubscribe = store.subscribe(render);
  render();
  query.change(true);
  mode = "light";
  render();
  query.change(false);
  query.change(true);
  mode = "dark";
  render();
  query.change(false);
  mode = "auto";
  render();
  assert.deepEqual(appearances, [
    "light",
    "dark",
    "light",
    "light",
    "light",
    "dark",
    "dark",
    "light",
  ]);
  unsubscribe();
  query.change(true);
  assert.equal(
    appearances.length,
    8,
    "Unmounted React views must not retain listeners",
  );
});

test("Missing media-query support falls back to light without disabling explicit dark mode", () => {
  const store = createSystemAppearanceStore(undefined);
  assert.equal(resolveAppearance("auto", store.getSnapshot()), "light");
  assert.equal(resolveAppearance("dark", store.getSnapshot()), "dark");
  store.subscribe(() =>
    assert.fail("No media query should produce no events"),
  )();
});
