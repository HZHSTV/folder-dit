import assert from 'node:assert/strict';
import { test } from 'node:test';
import { setTimeout as wait } from 'node:timers/promises';
import { createBrowserClient } from '../browser/client';
import type { AppState, ImageEvent } from '../shared/protocol';

const state = (generation: number) => ({ projectGeneration: generation } as AppState);
const response = (value: unknown, status = 200) => new Response(JSON.stringify(value), { status });
async function until(condition: () => boolean) {
  for (let attempt = 0; attempt < 100; attempt++) {
    if (condition()) return;
    await wait(5);
  }
  assert.fail('Timed out waiting for browser bridge');
}

test('queued actions keep the project generation in which the user invoked them', async (t) => {
  let generation = 1;
  let revision = 1;
  let release: (() => void) | undefined;
  const commands: { command: { type: string }; projectGeneration: number }[] = [];
  const client = createBrowserClient({ token: 'test-session', pollInterval: 1, fetch: async (url, init) => {
    assert.equal((init?.headers as Record<string, string>).Authorization, 'Bearer test-session');
    if (String(url).startsWith('/api/poll')) return response({ revision, state: state(generation), images: [], error: null });
    commands.push(JSON.parse(String(init?.body)));
    if (commands.length === 1) await new Promise<void>((resolve) => { release = resolve; });
    return response({ ok: true });
  } });
  t.after(() => client.dispose());
  let published = 0;
  client.onState((next) => { published = next.projectGeneration; });
  await until(() => published === 1);
  const selecting = client.command({ type: 'select', index: 0 });
  const deleting = client.command({ type: 'trash' });
  await until(() => release !== undefined);
  generation = 2; revision = 2;
  await until(() => published === 2);
  release!();
  await Promise.all([selecting, deleting]);
  assert.deepEqual(commands.map((command) => command.projectGeneration), [1, 1]);
});

test('native actions wait for earlier commands and retain their original project scope', async (t) => {
  const priorDocument = Object.getOwnPropertyDescriptor(globalThis, 'document');
  const fakeDocument = { documentElement: { lang: 'en' } };
  Object.defineProperty(globalThis, 'document', { configurable: true, value: fakeDocument });
  t.after(() => { if (priorDocument) Object.defineProperty(globalThis, 'document', priorDocument); else Reflect.deleteProperty(globalThis, 'document'); });
  let generation = 1;
  let release: (() => void) | undefined;
  const requests: { url: string; projectGeneration: number; locale?: string }[] = [];
  const client = createBrowserClient({ token: 'test-session', pollInterval: 1, fetch: async (url, init) => {
    if (String(url).startsWith('/api/poll')) return response({ revision: generation, state: state(generation), images: [], error: null });
    requests.push({ url: String(url), ...JSON.parse(String(init?.body)) });
    if (String(url) === '/api/command') await new Promise<void>((resolve) => { release = resolve; });
    return response({ ok: true });
  } });
  t.after(() => client.dispose());
  let published = 0;
  client.onState((next) => { published = next.projectGeneration; });
  await until(() => published === 1);
  const selecting = client.command({ type: 'select', index: 0 });
  const exporting = client.exportRange();
  fakeDocument.documentElement.lang = 'zh-CN';
  await until(() => release !== undefined);
  generation = 2;
  await until(() => published === 2);
  assert.equal(requests.length, 1);
  release!();
  await Promise.all([selecting, exporting]);
  assert.deepEqual(requests.map(({ url, projectGeneration }) => [url, projectGeneration]), [
    ['/api/command', 1], ['/api/action', 1],
  ]);
  assert.equal(requests[1].locale, 'en');
});

test('retains a paused image that arrives before its new project state, and replays it to subscribers', async (t) => {
  let count = 0;
  const image: ImageEvent = { event: 'image', target: 'preview', projectGeneration: 2, index: 0, dataUrl: 'data:image/jpeg;base64,test' };
  const client = createBrowserClient({ token: 'test-session', pollInterval: 1, fetch: async () => {
    count++;
    if (count === 1) return response({ revision: 1, state: state(1), images: [image], error: null });
    return response({ revision: 2, state: state(2), images: [], error: null });
  } });
  t.after(() => client.dispose());
  const delivered: ImageEvent[] = [];
  client.onImage((next) => delivered.push(next));
  await until(() => delivered.length > 0);
  assert.deepEqual(delivered[0], image);
  const replay: ImageEvent[] = [];
  const unsubscribe = client.onImage((next) => replay.push(next));
  unsubscribe();
  assert.deepEqual(replay, [image]);
});

test('authentication failures reach error listeners and failed commands reject', async (t) => {
  const client = createBrowserClient({ token: '', pollInterval: 1000, fetch: async () => response({ error: 'Invalid local session' }, 401) });
  t.after(() => client.dispose());
  const messages: string[] = [];
  client.onError((message) => messages.push(message));
  await until(() => messages.length > 0);
  assert.deepEqual(messages, ['Invalid local session']);
  await assert.rejects(client.command({ type: 'refresh' }), /Invalid local session/);
});

test('guests keep modal and viewport commands local and cannot open host dialogs', async (t) => {
  const calls: string[] = [];
  const guest = { role: 'guest', sharing: true, addresses: [], inviteUrl: null, commandRevision: 0 };
  const client = createBrowserClient({ token: 'guest-token', pollInterval: 1000, fetch: async (url) => {
    calls.push(String(url));
    return response({ revision: 1, state: state(1), images: [], error: null, session: guest });
  } });
  t.after(() => client.dispose());
  let sessionReady = false;
  client.onSession(() => { sessionReady = true; });
  await until(() => sessionReady);
  await client.command({ type: 'dialog', open: false });
  await client.command({ type: 'preview_width', width: 1920 });
  await assert.rejects(client.chooseProject(), /主机/);
  await assert.rejects(client.shutdown(), /主机/);
  await assert.rejects(client.setSharing(false), /主机/);
  assert.deepEqual(calls, ['/api/poll?after=0']);
});

test('a delayed poll cannot roll back a newer command snapshot or collaboration revision', async (t) => {
  const host = (commandRevision: number) => ({ role: 'host', sharing: true, addresses: [], inviteUrl: null, commandRevision });
  let releaseOldPoll: (() => void) | undefined;
  let pollCount = 0;
  let published = -1;
  let revision = -1;
  const client = createBrowserClient({ token: 'host-token', pollInterval: 1, fetch: async (url) => {
    if (String(url).startsWith('/api/poll')) {
      pollCount++;
      if (pollCount === 2) await new Promise<void>((resolve) => { releaseOldPoll = resolve; });
      return response({ revision: 1, state: { ...state(1), selected: 0 }, images: [], error: null, session: host(0) });
    }
    return response({ ok: true, state: { ...state(1), selected: 1 }, session: host(1) });
  } });
  t.after(() => client.dispose());
  client.onState((next) => { published = next.selected ?? -1; });
  client.onSession((next) => { revision = next.commandRevision; });
  await until(() => releaseOldPoll !== undefined);
  await client.command({ type: 'select', index: 1 });
  assert.equal(published, 1);
  releaseOldPoll!();
  await wait(20);
  assert.equal(published, 1);
  assert.equal(revision, 1);
});

test('queued selection-sensitive edits retain the item and revision seen at invocation', async (t) => {
  let selected = 0;
  let commandRevision = 7;
  let release: (() => void) | undefined;
  const commands: { expectedSelection: number; commandRevision: number }[] = [];
  const client = createBrowserClient({ token: 'host-token', pollInterval: 1, fetch: async (url, init) => {
    if (String(url).startsWith('/api/poll')) return response({ revision: commandRevision, state: { ...state(1), selected }, images: [], error: null, session: { role: 'host', sharing: true, addresses: [], inviteUrl: null, commandRevision } });
    commands.push(JSON.parse(String(init?.body)));
    if (commands.length === 1) await new Promise<void>((resolve) => { release = resolve; });
    return response({ ok: true });
  } });
  t.after(() => client.dispose());
  let received = -1;
  client.onState((next) => { received = next.selected ?? -1; });
  await until(() => received === 0);
  const first = client.command({ type: 'select', index: 1 });
  const edit = client.command({ type: 'manual_date', value: '20260101' });
  await until(() => release !== undefined);
  selected = 2; commandRevision = 8;
  await until(() => received === 2);
  release!();
  await Promise.all([first, edit]);
  assert.deepEqual(commands.map(({ expectedSelection, commandRevision }) => [expectedSelection, commandRevision]), [[0, 7], [0, 7]]);
});

test('a delayed command response cannot overwrite a newer collaborator snapshot', async (t) => {
  let commandRevision = 0;
  let selected = 0;
  let release: (() => void) | undefined;
  const session = (revision: number) => ({ role: 'host', sharing: true, addresses: [], inviteUrl: null, commandRevision: revision });
  const client = createBrowserClient({ token: 'host-token', pollInterval: 1, fetch: async (url) => {
    if (String(url).startsWith('/api/poll')) return response({ revision: commandRevision + 1, state: { ...state(1), selected }, images: [], error: null, session: session(commandRevision) });
    await new Promise<void>((resolve) => { release = resolve; });
    return response({ ok: true, state: { ...state(1), selected: 1 }, session: session(1) });
  } });
  t.after(() => client.dispose());
  let published = -1;
  client.onState((next) => { published = next.selected ?? -1; });
  await until(() => published === 0);
  const selecting = client.command({ type: 'select', index: 1 });
  await until(() => release !== undefined);
  selected = 2; commandRevision = 2;
  await until(() => published === 2);
  release!();
  await selecting;
  assert.equal(published, 2);
});

test('Source Tape seeks retain their rendered tape revision across queued filter changes', async (t) => {
  const firstTape = 'a'.repeat(64);
  const nextTape = 'b'.repeat(64);
  let tapeRevision = firstTape;
  let commandRevision = 4;
  let release: (() => void) | undefined;
  const commands: { command: { type: string; revision?: string }; projectGeneration: number; commandRevision: number }[] = [];
  const client = createBrowserClient({ token: 'host-token', pollInterval: 1, fetch: async (url, init) => {
    if (String(url).startsWith('/api/poll')) return response({
      revision: commandRevision,
      state: { ...state(1), sourceTape: { revision: tapeRevision, segments: [], duration: 0, seconds: null, excludedCount: 0 } },
      images: [], error: null,
      session: { role: 'host', sharing: false, addresses: [], inviteUrl: null, commandRevision },
    });
    commands.push(JSON.parse(String(init?.body)));
    if (commands.length === 1) await new Promise<void>((resolve) => { release = resolve; });
    return response({ ok: true });
  } });
  t.after(() => client.dispose());
  let current = '';
  client.onState((next) => { current = next.sourceTape.revision; });
  await until(() => current === firstTape);
  const filtering = client.command({ type: 'filters', query: 'second', tagQuery: '', dateFrom: '', dateTo: '' });
  const seeking = client.command({ type: 'source_tape_seek', seconds: 3, revision: current });
  await until(() => release !== undefined);
  tapeRevision = nextTape; commandRevision = 5;
  await until(() => current === nextTape);
  release!();
  await Promise.all([filtering, seeking]);
  assert.deepEqual(commands[1], {
    command: { type: 'source_tape_seek', seconds: 3, revision: firstTape },
    projectGeneration: 1,
    expectedSelection: null,
    commandRevision: 4,
  });
});

test('guests may seek the Source Tape but cannot change its saved playback mode', async (t) => {
  const requests: { command: { type: string; seconds?: number; revision?: string } }[] = [];
  const revision = 'c'.repeat(64);
  const client = createBrowserClient({ token: 'guest-token', pollInterval: 1000, fetch: async (url, init) => {
    if (String(url).startsWith('/api/poll')) return response({ revision: 1, state: state(1), images: [], error: null, session: { role: 'guest', sharing: true, addresses: [], inviteUrl: null, commandRevision: 1 } });
    requests.push(JSON.parse(String(init?.body)));
    return response({ ok: true });
  } });
  t.after(() => client.dispose());
  let ready = false;
  client.onSession(() => { ready = true; });
  await until(() => ready);
  await assert.rejects(client.command({ type: 'playback_mode', mode: 'source_tape' }), /主机/);
  await assert.rejects(client.command({ type: 'idle_delay', seconds: 15 }), /主机/);
  await client.command({ type: 'source_tape_seek', seconds: 2.5, revision });
  assert.deepEqual(requests.map((value) => value.command), [{ type: 'source_tape_seek', seconds: 2.5, revision }]);
});

test('invalid Source Tape coordinates, missing revisions, and unknown modes fail before transport', async (t) => {
  let writes = 0;
  const client = createBrowserClient({ token: 'host-token', pollInterval: 1000, fetch: async (url) => {
    if (String(url).startsWith('/api/poll')) return response({ revision: 1, state: state(1), images: [], error: null });
    writes++;
    return response({ ok: true });
  } });
  t.after(() => client.dispose());
  for (const seconds of [-1, Infinity, NaN]) await assert.rejects(client.command({ type: 'source_tape_seek', seconds, revision: 'a'.repeat(64) }), /素材串/);
  for (const revision of ['', 'unknown', 'a'.repeat(63)]) await assert.rejects(client.command({ type: 'source_tape_seek', seconds: 0, revision }), /素材串/);
  await assert.rejects(client.command({ type: 'playback_mode', mode: 'unknown' as 'clip' }), /播放模式/);
  assert.equal(writes, 0);
});

test('background idle delay validates integer bounds before sending host preferences', async (t) => {
  const commands: unknown[] = [];
  const client = createBrowserClient({ token: 'host-token', pollInterval: 1000, fetch: async (url, init) => {
    if (String(url).startsWith('/api/poll')) return response({ revision: 1, state: state(1), images: [], error: null });
    commands.push(JSON.parse(String(init?.body)).command);
    return response({ ok: true });
  } });
  t.after(() => client.dispose());
  for (const seconds of [0, 4, 3601, 15.5, NaN, Infinity]) {
    await assert.rejects(client.command({ type: 'idle_delay', seconds }), /5 到 3600/);
  }
  assert.deepEqual(commands, []);
  for (const seconds of [5, 15, 3600]) await client.command({ type: 'idle_delay', seconds });
  assert.deepEqual(commands, [5, 15, 3600].map((seconds) => ({ type: 'idle_delay', seconds })));
});

test('Space queued immediately after a tape seek uses that seek response, never a newer poll', async (t) => {
  const tape = 'd'.repeat(64);
  const next = (selected: number) => ({ ...state(1), selected, sourceTape: { revision: tape } });
  const session = (commandRevision: number) => ({ role: 'host', sharing: true, addresses: [], inviteUrl: null, commandRevision });
  let currentSelected = 0;
  let currentRevision = 1;
  let release: (() => void) | undefined;
  const commands: { command: { type: string }; expectedSelection: number; commandRevision: number }[] = [];
  const client = createBrowserClient({ token: 'host-token', pollInterval: 1, fetch: async (url, init) => {
    if (String(url).startsWith('/api/poll')) return response({ revision: currentRevision, state: next(currentSelected), images: [], error: null, session: session(currentRevision) });
    commands.push(JSON.parse(String(init?.body)));
    if (commands.length === 1) {
      await new Promise<void>((resolve) => { release = resolve; });
      return response({ ok: true, state: next(1), session: session(2) });
    }
    return response({ ok: true });
  } });
  t.after(() => client.dispose());
  let published = -1;
  client.onState((value) => { published = value.selected ?? -1; });
  await until(() => published === 0);
  const seeking = client.command({ type: 'source_tape_seek', seconds: 4, revision: tape });
  const toggle = client.command({ type: 'toggle_playback' });
  await until(() => release !== undefined);
  currentSelected = 2; currentRevision = 3;
  await until(() => published === 2);
  release!();
  await Promise.all([seeking, toggle]);
  assert.deepEqual(commands.map(({ expectedSelection, commandRevision }) => [expectedSelection, commandRevision]), [[0, 1], [1, 2]]);
  assert.equal(published, 2, 'the old seek response must not replace the newer displayed state');
});

test('a failed tape seek cancels its immediately queued playback toggle', async (t) => {
  const tape = 'e'.repeat(64);
  let release: (() => void) | undefined;
  const writes: string[] = [];
  const client = createBrowserClient({ token: 'host-token', pollInterval: 1000, fetch: async (url, init) => {
    if (String(url).startsWith('/api/poll')) return response({ revision: 1, state: { ...state(1), selected: 0, sourceTape: { revision: tape } }, images: [], error: null });
    writes.push(JSON.parse(String(init?.body)).command.type);
    await new Promise<void>((resolve) => { release = resolve; });
    return response({ error: 'Tape changed' }, 400);
  } });
  t.after(() => client.dispose());
  let ready = false;
  client.onState(() => { ready = true; });
  await until(() => ready);
  const seeking = client.command({ type: 'source_tape_seek', seconds: 4, revision: tape });
  const toggle = client.command({ type: 'toggle_playback' });
  const outcomes = Promise.allSettled([seeking, toggle]);
  await until(() => release !== undefined);
  release!();
  const results = await outcomes;
  assert.deepEqual(results.map((result) => result.status), ['rejected', 'rejected']);
  assert.deepEqual(writes, ['source_tape_seek']);
});

test('a queued metadata edit keeps its original scope after a successful tape seek', async (t) => {
  const tape = 'f'.repeat(64);
  let release: (() => void) | undefined;
  const commands: { command: { type: string }; expectedSelection: number; commandRevision: number }[] = [];
  const session = (commandRevision: number) => ({ role: 'host', sharing: true, addresses: [], inviteUrl: null, commandRevision });
  const client = createBrowserClient({ token: 'host-token', pollInterval: 1000, fetch: async (url, init) => {
    if (String(url).startsWith('/api/poll')) return response({ revision: 1, state: { ...state(1), selected: 0, sourceTape: { revision: tape } }, images: [], error: null, session: session(1) });
    commands.push(JSON.parse(String(init?.body)));
    if (commands.length === 1) await new Promise<void>((resolve) => { release = resolve; });
    return response({ ok: true, state: { ...state(1), selected: 1, sourceTape: { revision: tape } }, session: session(2) });
  } });
  t.after(() => client.dispose());
  let ready = false;
  client.onState(() => { ready = true; });
  await until(() => ready);
  const seeking = client.command({ type: 'source_tape_seek', seconds: 4, revision: tape });
  const editing = client.command({ type: 'manual_date', value: '20261101' });
  const toggle = client.command({ type: 'toggle_playback' });
  await until(() => release !== undefined);
  release!();
  await Promise.all([seeking, editing, toggle]);
  assert.deepEqual(commands.map(({ expectedSelection, commandRevision }) => [expectedSelection, commandRevision]), [[0, 1], [0, 1], [0, 1]]);
});

test('a pending tape seek never rebases a toggle invoked in a different project or tape', async (t) => {
  for (const changed of ['project', 'tape'] as const) {
    const firstTape = '1'.repeat(64);
    let generation = 1;
    let tape = firstTape;
    let selected = 0;
    let revision = 1;
    let release: (() => void) | undefined;
    const writes: { projectGeneration: number; expectedSelection: number; commandRevision: number }[] = [];
    const session = (commandRevision: number) => ({ role: 'host', sharing: true, addresses: [], inviteUrl: null, commandRevision });
    const client = createBrowserClient({ token: 'host-token', pollInterval: 1, fetch: async (url, init) => {
      if (String(url).startsWith('/api/poll')) return response({ revision, state: { ...state(generation), selected, sourceTape: { revision: tape } }, images: [], error: null, session: session(revision) });
      writes.push(JSON.parse(String(init?.body)));
      if (writes.length === 1) {
        await new Promise<void>((resolve) => { release = resolve; });
        return response({ ok: true, state: { ...state(1), selected: 1, sourceTape: { revision: firstTape } }, session: session(2) });
      }
      return response({ ok: true });
    } });
    t.after(() => client.dispose());
    let published = -1;
    client.onState((value) => { published = value.selected ?? -1; });
    await until(() => published === 0);
    const seeking = client.command({ type: 'source_tape_seek', seconds: 4, revision: firstTape });
    await until(() => release !== undefined);
    if (changed === 'project') generation = 2;
    else tape = '2'.repeat(64);
    selected = 3; revision = 3;
    await until(() => published === 3);
    const toggle = client.command({ type: 'toggle_playback' });
    release!();
    await Promise.all([seeking, toggle]);
    assert.equal(writes[1].projectGeneration, generation);
    assert.equal(writes[1].expectedSelection, 3);
    assert.equal(writes[1].commandRevision, 3);
    client.dispose();
  }
});
