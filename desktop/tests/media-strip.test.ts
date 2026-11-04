import assert from 'node:assert/strict';
import { test } from 'node:test';
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { MediaStrip } from '../renderer/components/MediaStrip';
import { revealStripItem, stripWindow, stripWidth, STRIP_STEP } from '../renderer/mediaStrip';
import type { AppState, MediaItem } from '../shared/protocol';

test('filmstrip windows stay bounded at the start, middle, and end of large projects', () => {
  for (const left of [0, 50_000, Number.MAX_SAFE_INTEGER]) {
    const range = stripWindow(100_000, 1000, left);
    assert.ok(range.start >= 0 && range.end <= 100_000);
    assert.ok(range.end - range.start <= 15);
  }
  assert.deepEqual(stripWindow(0, 1000, 0), { start: 0, end: 0 });
  assert.ok(stripWindow(100_000, 0, Number.NaN).end <= 10);
});

test('selection reveals the correct ordered slot without scrolling an already visible item', () => {
  assert.equal(revealStripItem(50_000, 100_000, 560, 0), 50_000 * STRIP_STEP + 136 - 560);
  assert.equal(revealStripItem(0, 100_000, 560, 6000), 0);
  assert.equal(revealStripItem(3, 100_000, 560, 280), 280);
  assert.equal(revealStripItem(-1, 3, 560, 5000), 0);
  assert.equal(revealStripItem(99_999, 100_000, 560, 0), stripWidth(100_000) - 560);
  assert.equal(revealStripItem(5, 100, 0, 50), 50);
});

test('narrowing the viewport reveals a selected item that was visible at the old width', () => {
  const position = 7;
  const count = 100;
  const wideWidth = 1120;
  const narrowWidth = 280;
  const originalLeft = revealStripItem(position, count, wideWidth, 0);
  assert.equal(originalLeft, 0);
  assert.ok(position * STRIP_STEP >= originalLeft + narrowWidth);

  const resizedLeft = revealStripItem(position, count, narrowWidth, originalLeft);
  assert.equal(resizedLeft, position * STRIP_STEP + 136 - narrowWidth);
  assert.ok(position * STRIP_STEP >= resizedLeft);
  assert.ok(position * STRIP_STEP + 136 <= resizedLeft + narrowWidth);
  const range = stripWindow(count, narrowWidth, resizedLeft);
  assert.ok(range.start <= position && position < range.end);
  assert.equal(revealStripItem(position, count, narrowWidth, resizedLeft), resizedLeft);
});

test('rendering thousands of sources mounts only the visible filmstrip rows and retains source indices', () => {
  const items = Array.from({ length: 10_000 }, (_, index) => ({
    index: index * 2, name: `clip-${index}`, path: `clip-${index}.mp4`,
    mediaType: 'video', duration: 1, metadataReady: true, category: [],
  } as unknown as MediaItem));
  const state = { items, visibleIndices: items.map((item) => item.index), selected: 0, projectGeneration: 1 } as unknown as AppState;
  const markup = renderToStaticMarkup(createElement(MediaStrip, {
    state, thumbnails: new Map(), requestThumbnail: () => {}, send: async () => {},
  }));
  assert.ok((markup.match(/class="media-row(?: |")/g) ?? []).length <= 10);
  assert.match(markup, /clip-0\.mp4/);
  assert.match(markup, /clip-6\.mp4/);
  assert.doesNotMatch(markup, /clip-9999\.mp4/);
});
