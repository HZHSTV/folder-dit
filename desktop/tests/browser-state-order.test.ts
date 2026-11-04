import assert from 'node:assert/strict';
import { test } from 'node:test';
import { setTimeout as wait } from 'node:timers/promises';
import { createBrowserClient } from '../browser/client';
import type { AppState, BrowserSession, ImageEvent } from '../shared/protocol';

const response = (value: unknown) => new Response(JSON.stringify(value));
const state = (seconds: number) => ({ projectGeneration: 1, selected: 0, preview: { seconds } } as AppState);
const session = (sharing = true, commandRevision = 7): BrowserSession => ({ role: 'host', sharing, addresses: [], inviteUrl: null, commandRevision });
function gate() {
  let release!: () => void;
  const pending = new Promise<void>((resolve) => { release = resolve; });
  return { pending, release };
}
async function until(condition: () => boolean) {
  for (let attempt = 0; attempt < 100; attempt++) {
    if (condition()) return;
    await wait(5);
  }
  assert.fail('Timed out waiting for browser bridge');
}

test('delayed command and native responses cannot roll back equal-command-revision polls', async (t) => {
  for (const native of [false, true]) await t.test(native ? 'native action' : 'command', async (t) => {
    const delayed = gate();
    let started = false;
    let newer = false;
    const client = createBrowserClient({ token: 'test', pollInterval: 1, fetch: async (url) => {
      if (String(url).startsWith('/api/poll')) return response({ revision: newer ? 12 : 10, stateRevision: newer ? 11 : 10, state: state(newer ? 5 : 1), session: session(!newer), images: [], error: null });
      started = true;
      await delayed.pending;
      return response({ ok: true, stateRevision: 10, state: state(1), session: session() });
    } });
    t.after(() => client.dispose());
    let seconds = 0;
    let sharing = true;
    client.onState((next) => { seconds = next.preview.seconds; });
    client.onSession((next) => { sharing = next.sharing; });
    await until(() => seconds === 1);
    const operation = native ? client.exportDatabase() : client.command({ type: 'thumbnails', indices: [] });
    await until(() => started);
    newer = true;
    await until(() => seconds === 5 && !sharing);
    delayed.release();
    await operation;
    assert.equal(seconds, 5);
    assert.equal(sharing, false);
  });
});

test('an older poll keeps its images without replacing a newer command snapshot or session', async (t) => {
  const delayed = gate();
  let polls = 0;
  let started = false;
  const urls: string[] = [];
  const thumbnail: ImageEvent = { event: 'image', target: 'thumbnail', projectGeneration: 1, index: 1, dataUrl: 'thumbnail' };
  const preview: ImageEvent = { event: 'image', target: 'preview', projectGeneration: 1, index: 0, dataUrl: 'preview' };
  const client = createBrowserClient({ token: 'test', pollInterval: 1, fetch: async (url) => {
    if (String(url).startsWith('/api/poll')) {
      urls.push(String(url));
      if (++polls === 1) return response({ revision: 5, stateRevision: 5, state: state(1), session: session(), images: [], error: null });
      if (polls === 2) {
        started = true;
        await delayed.pending;
        return response({ revision: 12, stateRevision: 10, state: state(2), session: session(), images: [thumbnail, preview], error: 'Worker failure' });
      }
      return response({ revision: 21, stateRevision: 20, state: null, session: session(false), images: [], error: null });
    }
    return response({ stateRevision: 20, state: state(5), session: session(false) });
  } });
  t.after(() => client.dispose());
  let seconds = 0;
  let sharing = true;
  const images: ImageEvent[] = [];
  const errors: string[] = [];
  client.onError((message) => errors.push(message));
  client.onState((next) => { seconds = next.preview.seconds; });
  client.onSession((next) => { sharing = next.sharing; });
  client.onImage((next) => images.push(next));
  await until(() => started);
  await client.command({ type: 'thumbnails', indices: [] });
  assert.equal(seconds, 5);
  delayed.release();
  await until(() => polls >= 3);
  assert.equal(seconds, 5);
  assert.equal(sharing, false);
  assert.deepEqual(images, [thumbnail, preview]);
  assert.deepEqual(errors, ['Worker failure']);
  assert.equal(urls[2], '/api/poll?after=12');
});

test('command snapshots never consume the image poll cursor', async (t) => {
  const initial = gate();
  const delivered = gate();
  const urls: string[] = [];
  const image: ImageEvent = { event: 'image', target: 'thumbnail', projectGeneration: 1, index: 1, dataUrl: 'between' };
  const client = createBrowserClient({ token: 'test', pollInterval: 20, fetch: async (url) => {
    if (String(url).startsWith('/api/poll')) {
      urls.push(String(url));
      return response(urls.length === 1
        ? { revision: 1, stateRevision: 1, state: state(1), session: session(), images: [], error: null }
        : { revision: 51, stateRevision: 50, state: null, session: session(), images: [image], error: null });
    }
    return response({ stateRevision: 50, state: state(5), session: session() });
  } });
  t.after(() => client.dispose());
  client.onState(() => initial.release());
  client.onImage(() => delivered.release());
  await initial.pending;
  await client.command({ type: 'thumbnails', indices: [] });
  await delivered.pending;
  assert.equal(urls[1], '/api/poll?after=1');
});

test('initial state requests and initial polls obey snapshot versions in either arrival order', async (t) => {
  for (const newerRequest of [false, true]) await t.test(newerRequest ? 'newer state request' : 'newer poll', async (t) => {
    const delayed = gate();
    let polls = 0;
    let requestStarted = false;
    const client = createBrowserClient({ token: 'test', pollInterval: 1000, fetch: async (url) => {
      if (String(url).startsWith('/api/poll')) {
        polls++;
        if (newerRequest) await delayed.pending;
        return response({ revision: newerRequest ? 10 : 20, stateRevision: newerRequest ? 10 : 20, state: state(newerRequest ? 1 : 5), session: session(), images: [], error: null });
      }
      requestStarted = true;
      if (!newerRequest) await delayed.pending;
      return response({ stateRevision: newerRequest ? 20 : 10, state: state(newerRequest ? 5 : 1), session: session() });
    } });
    t.after(() => client.dispose());
    let seconds = 0;
    client.onState((next) => { seconds = next.preview.seconds; });
    const requested = client.getState();
    await until(() => requestStarted && polls > 0);
    if (newerRequest) await requested;
    else await until(() => seconds === 5);
    delayed.release();
    await requested;
    await wait(5);
    assert.equal(seconds, 5);
  });
});

test('flat session and sharing responses cannot restore an invitation after a newer revocation', async (t) => {
  for (const sharingAction of [false, true]) await t.test(sharingAction ? 'sharing action' : 'session request', async (t) => {
    const delayed = gate();
    let started = false;
    let newer = false;
    const client = createBrowserClient({ token: 'test', pollInterval: 1, fetch: async (url) => {
      if (String(url).startsWith('/api/poll')) return response({ revision: newer ? 20 : 10, stateRevision: newer ? 20 : 10, state: state(newer ? 5 : 1), session: session(!newer), images: [], error: null });
      started = true;
      await delayed.pending;
      return response({ ...session(), stateRevision: 10 });
    } });
    t.after(() => client.dispose());
    let published: BrowserSession | undefined;
    client.onSession((next) => { published = next; });
    await until(() => published !== undefined);
    const pending = sharingAction ? client.setSharing(true, '192.168.1.2') : client.getSession();
    await until(() => started);
    newer = true;
    await until(() => published?.sharing === false);
    delayed.release();
    const result = await pending;
    assert.equal(result.sharing, false);
    assert.equal(published?.sharing, false);
    assert.equal(Object.hasOwn(result, 'stateRevision'), false);
  });
});

test('null-state polls still version session data and unversioned responses cannot overwrite known snapshots', async (t) => {
  const delayed = gate();
  let started = false;
  let newer = false;
  const client = createBrowserClient({ token: 'test', pollInterval: 1, fetch: async (url) => {
    if (String(url).startsWith('/api/poll')) return response({ revision: newer ? 20 : 10, stateRevision: newer ? 20 : 10, state: newer ? null : state(1), session: session(!newer), images: [], error: null });
    started = true;
    await delayed.pending;
    return response({ state: state(0), session: session() });
  } });
  t.after(() => client.dispose());
  let seconds = -1;
  let sharing = true;
  client.onState((next) => { seconds = next.preview.seconds; });
  client.onSession((next) => { sharing = next.sharing; });
  await until(() => seconds === 1);
  const pending = client.command({ type: 'thumbnails', indices: [] });
  await until(() => started);
  newer = true;
  await until(() => !sharing);
  delayed.release();
  await pending;
  assert.equal(seconds, 1);
  assert.equal(sharing, false);
});

test('session-only versions allow the first actual snapshot at the same version', async (t) => {
  let ready = false;
  const client = createBrowserClient({ token: 'test', pollInterval: 1000, fetch: async (url) => {
    if (String(url).startsWith('/api/poll')) return response({ revision: 20, stateRevision: 20, state: null, session: session(), images: [], error: null });
    if (url === '/api/session') return response({ ...session(), stateRevision: 20 });
    return response({ stateRevision: 20, state: state(5), session: session() });
  } });
  t.after(() => client.dispose());
  client.onSession(() => { ready = true; });
  await until(() => ready);
  const currentSession = await client.getSession();
  assert.equal(Object.hasOwn(currentSession, 'stateRevision'), false);
  assert.equal((await client.getState())?.preview.seconds, 5);
});

test('rejected lower-command-revision polls still deliver eligible images and errors, not stale project images', async (t) => {
  const delayed = gate();
  let polls = 0;
  let started = false;
  const urls: string[] = [];
  const eligible: ImageEvent = { event: 'image', target: 'thumbnail', projectGeneration: 2, index: 1, dataUrl: 'current-project' };
  const stale: ImageEvent = { ...eligible, projectGeneration: 1, dataUrl: 'old-project' };
  const client = createBrowserClient({ token: 'test', pollInterval: 1, fetch: async (url) => {
    if (String(url).startsWith('/api/poll')) {
      urls.push(String(url));
      if (++polls === 1) return response({ revision: 1, stateRevision: 1, state: state(1), session: session(true, 1), images: [], error: null });
      if (polls === 2) {
        started = true;
        await delayed.pending;
        return response({ revision: 3, stateRevision: 2, state: state(2), session: session(true, 1), images: [eligible, stale], error: 'Poll failure' });
      }
      return response({ revision: 11, stateRevision: 10, state: null, session: session(false, 2), images: [], error: null });
    }
    return response({ stateRevision: 10, state: { ...state(5), projectGeneration: 2 }, session: session(false, 2) });
  } });
  t.after(() => client.dispose());
  let current: AppState | null = null;
  const images: ImageEvent[] = [];
  const errors: string[] = [];
  client.onState((next) => { current = next; });
  client.onImage((next) => images.push(next));
  client.onError((next) => errors.push(next));
  await until(() => started);
  await client.command({ type: 'select', index: 0 });
  delayed.release();
  await until(() => polls >= 3);
  assert.equal((current as AppState | null)?.projectGeneration, 2);
  assert.equal((current as AppState | null)?.preview.seconds, 5);
  assert.deepEqual(images, [eligible]);
  const replayed: ImageEvent[] = [];
  client.onImage((next) => replayed.push(next));
  assert.deepEqual(replayed, [eligible]);
  assert.deepEqual(errors, ['Poll failure']);
  assert.equal(urls[2], '/api/poll?after=3');
});

test('a visually obsolete repeat response remains the exact baseline for its queued successor', async (t) => {
  const delayed = gate();
  let newer = false;
  const commands: { expectedSelection: number; commandRevision: number }[] = [];
  const client = createBrowserClient({ token: 'test', pollInterval: 1, fetch: async (url, init) => {
    if (String(url).startsWith('/api/poll')) return response({ revision: newer ? 30 : 10, stateRevision: newer ? 30 : 10, state: { ...state(1), selected: newer ? 2 : 0 }, session: session(true, newer ? 8 : 7), images: [], error: null });
    commands.push(JSON.parse(String(init?.body)));
    if (commands.length === 1) {
      await delayed.pending;
      return response({ stateRevision: 20, state: { ...state(1), selected: 1 }, session: session(true, 8) });
    }
    return new Response(JSON.stringify({ error: 'Selection changed' }), { status: 409 });
  } });
  t.after(() => client.dispose());
  let selected = -1;
  client.onState((next) => { selected = next.selected!; });
  await until(() => selected === 0);
  const first = client.command({ type: 'navigate', forward: true });
  const second = assert.rejects(client.command({ type: 'navigate', forward: true }), /Selection changed/);
  await until(() => commands.length === 1);
  newer = true;
  await until(() => selected === 2);
  delayed.release();
  await Promise.all([first, second]);
  assert.deepEqual(commands.map(({ expectedSelection, commandRevision }) => [expectedSelection, commandRevision]), [[0, 7], [1, 8]]);
  assert.equal(selected, 2);
});
