import assert from "node:assert/strict";
import test from "node:test";
import type { MediaItem } from "../shared/protocol";
import {
  buildMediaTree,
  mediaTreeRows,
  visibleMediaItems,
} from "../renderer/mediaTree";
import { badgeDuration, duration, validDate } from "../renderer/format";

function item(
  index: number,
  path: string,
  displayLabel: string | null = null,
): MediaItem {
  return {
    index,
    path,
    pathComponents: path.split("/"),
    name: path.split("/").at(-1)!,
    displayLabel,
    mediaType: "video",
    bytes: 0,
    width: null,
    height: null,
    frameRate: null,
    videoCodec: null,
    audioCodec: null,
    hasAudio: null,
    status: "Ready",
    duration: null,
    durationState: "loading",
    captureTime: null,
    automaticDate: null,
    manualDate: null,
    mediaId: null,
    assignments: {},
    category: [],
    shot: [],
    error: null,
  };
}
function fileIndices(items: MediaItem[], collapsed: string[] = []) {
  return mediaTreeRows(buildMediaTree(items), new Set(collapsed)).flatMap(
    (row) => (row.kind === "file" ? [row.item.index] : []),
  );
}

test("tree and list preserve backend navigation order and original media indices", () => {
  const fixtures = [
    item(8, "zebra/first.mp4"),
    item(7, "alpha/first.mp4"),
    item(6, "root-later.mp4"),
    item(5, "Alpha/first.mp4"),
    item(4, "alpha/second.mp4"),
    item(3, "root-earlier.mp4"),
    item(2, "Beta/first.mp4"),
  ];
  const indices = [5, 7, 4, 2, 8, 6, 3];
  const visible = visibleMediaItems(fixtures, indices);
  assert.deepEqual(visible.map((entry) => entry.index), indices);
  assert.deepEqual(fileIndices(visible), indices);
  assert.strictEqual(visible[0], fixtures[3]);
});

test("Unicode branches retain backend order instead of JavaScript UTF-16 name order", () => {
  const fixtures = [
    item(11, "😀/b.mp4"),
    item(2, "\uE000/😀/a.mp4"),
    item(4, "root.mp4"),
    item(7, "\uE000/root-a.mp4"),
    item(14, "\uE000/\uE000/z.mp4"),
    item(19, "\uE000/root-z.mp4"),
  ];
  // Rust compares UTF-8 names: U+E000 precedes U+1F600 at every depth.
  const indices = [14, 2, 19, 7, 11, 4];
  const visible = visibleMediaItems(fixtures, indices);
  const rows = mediaTreeRows(buildMediaTree(visible), new Set());
  assert.deepEqual(
    rows.flatMap((row) =>
      row.kind === "directory" ? [row.directory.path] : [],
    ),
    ["\uE000", "\uE000/\uE000", "\uE000/😀", "😀"],
  );
  assert.deepEqual(visible.map((entry) => entry.index), indices);
  assert.deepEqual(fileIndices(visible), indices);
  assert.deepEqual(fileIndices(visible, ["\uE000/\uE000"]), [2, 19, 7, 11, 4]);
});

test("filtering retains only matching source branches, never display-label directories or duplicate-label identities", () => {
  const fixtures = [
    item(41, "旅行/素材/海边.mp4", "同一显示名称"),
    item(12, "采访/素材/人物.mp4", "同一显示名称"),
    item(27, "旅行/封面.jpg"),
    item(99, "旅行/素材/山景.mp4"),
  ];
  const filtered = visibleMediaItems(fixtures, [12, 41]);
  const rows = mediaTreeRows(buildMediaTree(filtered), new Set());
  assert.deepEqual(
    rows.flatMap((row) => (row.kind === "file" ? [row.item.index] : [])),
    [12, 41],
  );
  assert.deepEqual(
    rows.flatMap((row) =>
      row.kind === "directory" ? [row.directory.path] : [],
    ),
    ["采访", "采访/素材", "旅行", "旅行/素材"],
  );
  assert.deepEqual(fileIndices(filtered, ["旅行"]), [12]);
});

test("collapsing a nested branch retains its folder and sibling paths", () => {
  const fixtures = [
    item(4, "A/B/one.mp4"),
    item(8, "A/C/two.mp4"),
    item(9, "A/three.mp4"),
  ];
  const rows = mediaTreeRows(buildMediaTree(fixtures), new Set(["A/B"]));
  assert.ok(
    rows.some(
      (row) => row.kind === "directory" && row.directory.path === "A/B",
    ),
  );
  assert.deepEqual(
    rows.flatMap((row) => (row.kind === "file" ? [row.item.index] : [])),
    [8, 9],
  );
});

test("video metadata distinguishes loading, unavailable, zero, and hour-length durations", () => {
  assert.equal(badgeDuration(item(0, "clip.mp4")), "…");
  assert.equal(
    badgeDuration({ ...item(0, "clip.mp4"), durationState: "unavailable" }),
    "--:--",
  );
  assert.equal(duration(0), "00:00");
  assert.equal(duration(3661.25), "1:01:01");
  assert.equal(duration(1.001, true), "00:01.001");
  assert.equal(duration(59.9996, true), "01:00.000");
  assert.equal(duration(Number.NaN), "--:--");
  assert.equal(duration(-2), "--:--");
});

test("date filters reject calendar overflow and accept real leap days", () => {
  assert.ok(validDate("20240229"));
  assert.ok(validDate("20261017"));
  for (const invalid of [
    "20230229",
    "20261301",
    "20260001",
    "20260431",
    "2026-10-17",
    "abcdefgh",
  ])
    assert.equal(validDate(invalid), false, invalid);
});

test("literal backslashes in Unix filenames remain one source component", () => {
  const source = {
    ...item(42, "camera\\take/clip.mp4"),
    pathComponents: ["camera\\take", "clip.mp4"],
  };
  const rows = mediaTreeRows(buildMediaTree([source]), new Set());
  assert.deepEqual(
    rows.flatMap((row) =>
      row.kind === "directory" ? [row.directory.path] : [],
    ),
    ["camera\\take"],
  );
  assert.deepEqual(
    rows.flatMap((row) => (row.kind === "file" ? [row.item.index] : [])),
    [42],
  );
});
