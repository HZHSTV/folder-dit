import assert from 'node:assert/strict';
import { test } from 'node:test';
import { setTimeout as wait } from 'node:timers/promises';
import { createBrowserClient } from '../browser/client';
import type { AppState, BrowserSession, Command, ImageEvent } from '../shared/protocol';

const state = (generation: number) => ({ projectGeneration: generation } as AppState);
const response = (value: unknown, status = 200) => new Response(JSON.stringify(value), { status });
async function until(condition: () => boolean) {
  for (let attempt = 0; attempt < 100; attempt++) {
    if (condition()) return;
    await wait(5);
  }
  assert.fail('Timed out waiting for browser bridge');
}

function gate() {
  let release!: () => void;
  const pending = new Promise<void>((resolve) => { release = resolve; });
  return { pending, release };
}
const sharedSession = (commandRevision: number, role: BrowserSession['role'] = 'host'): BrowserSession => ({
  role, sharing: true, addresses: [], inviteUrl: null, commandRevision,
});
interface GuardedCommand {
  command: Command;
  projectGeneration: number;
  expectedSelection: number | null;
  commandRevision: number;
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

test('awaited native actions publish their resulting session before immediate follow-up edits', async (t) => {
  const commands: GuardedCommand[] = [];
  const initial = { ...state(1), selected: 0 };
  const changed = { ...state(1), selected: 1 };
  const client = createBrowserClient({ token: 'host-token', pollInterval: 1000, fetch: async (url, init) => {
    if (String(url).startsWith('/api/poll')) return response({ revision: 1, state: initial, session: sharedSession(1), images: [], error: null });
    if (url === '/api/action') return response({ ok: true, state: changed, session: sharedSession(2) });
    commands.push(JSON.parse(String(init?.body)));
    return response({ ok: true, state: changed, session: sharedSession(3) });
  } });
  t.after(() => client.dispose());
  let publishedRevision = 0;
  client.onSession((next) => { publishedRevision = next.commandRevision; });
  await until(() => publishedRevision === 1);
  await client.chooseProxyLocation(true);
  assert.equal(publishedRevision, 2);
  await client.command({ type: 'manual_date', value: '20261101' });
  assert.equal(commands[0].commandRevision, 2);
  assert.equal(commands[0].expectedSelection, 1);
});

test('pending native actions do not rebase previously invoked edits or overwrite newer polls', async (t) => {
  const actionGate = gate();
  let actionStarted = false;
  let pollRevision = 1;
  const commands: GuardedCommand[] = [];
  const client = createBrowserClient({ token: 'host-token', pollInterval: 1, fetch: async (url, init) => {
    if (String(url).startsWith('/api/poll')) return response({ revision: pollRevision, state: { ...state(1), selected: pollRevision }, session: sharedSession(pollRevision), images: [], error: null });
    if (url === '/api/action') {
      actionStarted = true;
      await actionGate.pending;
      return response({ ok: true, state: { ...state(1), selected: 2 }, session: sharedSession(2) });
    }
    commands.push(JSON.parse(String(init?.body)));
    return response({ ok: true });
  } });
  t.after(() => client.dispose());
  let publishedRevision = 0;
  let selected = 0;
  client.onSession((next) => { publishedRevision = next.commandRevision; });
  client.onState((next) => { selected = next.selected!; });
  await until(() => publishedRevision === 1);
  const action = client.exportDatabase();
  await until(() => actionStarted);
  await client.command({ type: 'manual_date', value: '20261101' });
  assert.equal(commands[0].commandRevision, 1);
  assert.equal(commands[0].expectedSelection, 1);
  pollRevision = 3;
  await until(() => publishedRevision === 3);
  actionGate.release();
  await action;
  assert.equal(publishedRevision, 3);
  assert.equal(selected, 3);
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

test('queued frame steps and navigation advance guards only through their successful local repeats', async (t) => {
  for (const role of ['host', 'guest'] as const) {
    for (const type of ['step', 'navigate'] as const) {
      await t.test(`${role} ${type}`, async (t) => {
        let selected = 0;
        let commandRevision = 0;
        const firstGate = gate();
        const secondGate = gate();
        const commands: GuardedCommand[] = [];
        const repeats: GuardedCommand[] = [];
        const snapshot = () => ({ state: { ...state(1), selected }, session: sharedSession(commandRevision, role) });
        const client = createBrowserClient({ token: 'shared', pollInterval: 1, fetch: async (url, init) => {
          if (String(url).startsWith('/api/poll')) return response({ revision: commandRevision + 1, images: [], error: null, ...snapshot() });
          const next: GuardedCommand = JSON.parse(String(init?.body));
          commands.push(next);
          if (next.command.type === 'thumbnails') return response({ ok: true, ...snapshot() });
          repeats.push(next);
          if (next.commandRevision !== commandRevision || next.expectedSelection !== selected) return response({ error: 'Stale shared edit' }, 409);
          if (repeats.length === 1) await firstGate.pending;
          if (repeats.length === 2) await secondGate.pending;
          if (next.command.type === 'navigate') selected += next.command.forward ? 1 : -1;
          commandRevision++;
          return response({ ok: true, ...snapshot() });
        } });
        t.after(() => client.dispose());
        let publishedRevision = -1;
        client.onSession((next) => { publishedRevision = next.commandRevision; });
        await until(() => publishedRevision === 0);
        const first = client.command({ type, forward: true });
        const second = client.command({ type, forward: true });
        await until(() => repeats.length === 1);
        firstGate.release();
        await first;
        await until(() => repeats.length === 2);
        assert.equal(publishedRevision, 1);
        // A later key repeat sees the first reply while the second is pending.
        // Background thumbnails must not break that pending repeat sequence.
        const thumbnails = client.command({ type: 'thumbnails', indices: [0, 1, 2] });
        const third = client.command({ type, forward: false });
        secondGate.release();
        await Promise.all([second, thumbnails, third]);
        assert.deepEqual(repeats.map(({ expectedSelection, commandRevision }) => [expectedSelection, commandRevision]),
          type === 'navigate' ? [[0, 0], [1, 1], [2, 2]] : [[0, 0], [0, 1], [0, 2]]);
        assert.deepEqual(commands.map(({ command }) => command.type), [type, type, 'thumbnails', type]);
        assert.equal(commandRevision, 3);
        assert.equal(selected, type === 'navigate' ? 1 : 0);
      });
    }
  }
});

test('a repeat uses its exact predecessor reply and rejects a newer collaborator selection', async (t) => {
  let selected = 0;
  let commandRevision = 0;
  const firstGate = gate();
  const commands: GuardedCommand[] = [];
  const snapshot = () => ({ state: { ...state(1), selected }, session: sharedSession(commandRevision) });
  const client = createBrowserClient({ token: 'shared', pollInterval: 1, fetch: async (url, init) => {
    if (String(url).startsWith('/api/poll')) return response({ revision: commandRevision + 1, images: [], error: null, ...snapshot() });
    const next: GuardedCommand = JSON.parse(String(init?.body));
    commands.push(next);
    if (next.commandRevision !== commandRevision || next.expectedSelection !== selected) return response({ error: 'Stale shared edit' }, 409);
    selected = 1; commandRevision = 1;
    const result = { ok: true, ...snapshot() };
    await firstGate.pending;
    return response(result);
  } });
  t.after(() => client.dispose());
  let published = -1;
  client.onState((next) => { published = next.selected ?? -1; });
  await until(() => published === 0);
  const first = client.command({ type: 'navigate', forward: true });
  const second = assert.rejects(client.command({ type: 'navigate', forward: true }), /Stale shared edit/);
  await until(() => commands.length === 1);
  selected = 9; commandRevision = 2;
  await until(() => published === 9);
  firstGate.release();
  await Promise.all([first, second]);
  assert.deepEqual(commands.map(({ expectedSelection, commandRevision }) => [expectedSelection, commandRevision]), [[0, 0], [1, 1]]);
  assert.equal(published, 9);
});

test('a failed repeat cancels its dependent queued repeats without sending them', async (t) => {
  const firstGate = gate();
  let count = 0;
  const client = createBrowserClient({ token: 'shared', pollInterval: 1, fetch: async (url) => {
    if (String(url).startsWith('/api/poll')) return response({ revision: 1, state: { ...state(1), selected: 0 }, images: [], error: null, session: sharedSession(0) });
    count++;
    await firstGate.pending;
    return response({ error: 'Playback failed' }, 400);
  } });
  t.after(() => client.dispose());
  let ready = false;
  client.onSession(() => { ready = true; });
  await until(() => ready);
  const results = Promise.allSettled([
    client.command({ type: 'step', forward: true }),
    client.command({ type: 'step', forward: true }),
    client.command({ type: 'step', forward: true }),
  ]);
  await until(() => count === 1);
  firstGate.release();
  for (const result of await results) {
    assert.equal(result.status, 'rejected');
    if (result.status === 'rejected') assert.match(String(result.reason), /Playback failed/);
  }
  assert.equal(count, 1);
});

test('a repeat invoked after a project switch keeps its new project scope', async (t) => {
  let generation = 1;
  let selected = 0;
  let commandRevision = 0;
  const firstGate = gate();
  const commands: GuardedCommand[] = [];
  const snapshot = () => ({ state: { ...state(generation), selected }, session: sharedSession(commandRevision) });
  const client = createBrowserClient({ token: 'shared', pollInterval: 1, fetch: async (url, init) => {
    if (String(url).startsWith('/api/poll')) return response({ revision: commandRevision + 1, images: [], error: null, ...snapshot() });
    const next: GuardedCommand = JSON.parse(String(init?.body));
    commands.push(next);
    if (commands.length === 1) {
      await firstGate.pending;
      return response({ ok: true, state: { ...state(1), selected: 1 }, session: sharedSession(1) });
    }
    if (next.projectGeneration !== generation || next.expectedSelection !== selected || next.commandRevision !== commandRevision) return response({ error: 'Stale shared edit' }, 409);
    return response({ ok: true, ...snapshot() });
  } });
  t.after(() => client.dispose());
  let publishedGeneration = 0;
  client.onState((next) => { publishedGeneration = next.projectGeneration; });
  await until(() => publishedGeneration === 1);
  const first = client.command({ type: 'navigate', forward: true });
  await until(() => commands.length === 1);
  generation = 2; selected = 5; commandRevision = 2;
  await until(() => publishedGeneration === 2);
  const second = client.command({ type: 'navigate', forward: true });
  firstGate.release();
  await Promise.all([first, second]);
  assert.deepEqual(commands.map(({ projectGeneration, expectedSelection, commandRevision }) => [projectGeneration, expectedSelection, commandRevision]), [[1, 0, 0], [2, 5, 2]]);
});

test('metadata, settings and different actions do not inherit a pending repeat guard', async (t) => {
  for (const command of [
    { type: 'manual_date', value: '20260101' },
    { type: 'autoplay', enabled: false },
    { type: 'step', forward: true },
  ] satisfies Command[]) {
    await t.test(command.type, async (t) => {
      const firstGate = gate();
      let selected = 0;
      let commandRevision = 0;
      const commands: GuardedCommand[] = [];
      const snapshot = () => ({ state: { ...state(1), selected }, session: sharedSession(commandRevision) });
      const client = createBrowserClient({ token: 'shared', pollInterval: 1, fetch: async (url, init) => {
        if (String(url).startsWith('/api/poll')) return response({ revision: commandRevision + 1, images: [], error: null, ...snapshot() });
        const next: GuardedCommand = JSON.parse(String(init?.body));
        commands.push(next);
        if (next.commandRevision !== commandRevision || next.expectedSelection !== selected) return response({ error: 'Stale shared edit' }, 409);
        await firstGate.pending;
        selected++; commandRevision++;
        return response({ ok: true, ...snapshot() });
      } });
      t.after(() => client.dispose());
      let ready = false;
      client.onSession(() => { ready = true; });
      await until(() => ready);
      const first = client.command({ type: 'navigate', forward: true });
      const next = assert.rejects(client.command(command), /Stale shared edit/);
      // The intervening nonmatching command also ends the navigation sequence.
      const later = assert.rejects(client.command({ type: 'navigate', forward: true }), /Stale shared edit/);
      await until(() => commands.length === 1);
      firstGate.release();
      await Promise.all([first, next, later]);
      assert.deepEqual(commands.map(({ expectedSelection, commandRevision }) => [expectedSelection, commandRevision]), [[0, 0], [0, 0], [0, 0]]);
    });
  }
});
