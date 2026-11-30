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

test('preset imports report cancellation separately from a completed import', async (t) => {
  let applied: boolean | undefined;
  let fail = false;
  let publishedRevision = 0;
  const client = createBrowserClient({ token: 'host-token', pollInterval: 1000, fetch: async (url, init) => {
    if (String(url).startsWith('/api/poll')) return response({ revision: 1, state: state(1), images: [], error: null });
    assert.equal(url, '/api/action');
    assert.equal(JSON.parse(String(init?.body)).name, 'importPreset');
    return fail ? response({ error: 'Invalid tag preset' }, 400) :
      response({ ok: true, applied, state: state(1), session: sharedSession(2) });
  } });
  t.after(() => client.dispose());
  client.onSession((next) => { publishedRevision = next.commandRevision; });
  assert.equal(await client.importPreset(), false);
  applied = false;
  assert.equal(await client.importPreset(), false);
  applied = true;
  assert.equal(await client.importPreset(), true);
  assert.equal(publishedRevision, 2);
  fail = true;
  await assert.rejects(client.importPreset(), /Invalid tag preset/);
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

test('rapid identical tag toggles use the previous acknowledgement and keep collaborator guards', async (t) => {
  for (const interfere of [false, true]) {
    await t.test(interfere ? 'intervening shared edit' : 'two consecutive presses', async (t) => {
      const firstGate = gate();
      let revision = 0;
      const commands: GuardedCommand[] = [];
      const result = () => ({ state: { ...state(1), selected: 0 }, session: sharedSession(revision, 'guest') });
      const client = createBrowserClient({ token: 'shared', pollInterval: 1, fetch: async (url, init) => {
        if (String(url).startsWith('/api/poll')) return response({ revision, images: [], error: null, ...result() });
        const request: GuardedCommand = JSON.parse(String(init?.body));
        commands.push(request);
        if (request.commandRevision !== revision) return response({ error: 'Stale shared edit' }, 409);
        revision++;
        const acknowledged = result();
        if (commands.length === 1) await firstGate.pending;
        return response(acknowledged);
      } });
      t.after(() => client.dispose());
      let ready = false;
      client.onSession(() => { ready = true; });
      await until(() => ready);
      const toggle = { type: 'apply_tag', id: 7, toggle: true } as const;
      const first = client.command(toggle);
      const second = client.command(toggle);
      await until(() => commands.length === 1);
      if (interfere) revision++;
      firstGate.release();
      await first;
      if (interfere) await assert.rejects(second, /Stale shared edit/);
      else await second;
      assert.deepEqual(commands.map((request) => [request.expectedSelection, request.commandRevision]), [[0, 0], [0, 1]]);
    });
  }
});

test('rapid Map entry and selection use the exact local pause acknowledgement', async (t) => {
  for (const guestEdit of [false, true]) {
    await t.test(guestEdit ? 'intervening guest edit' : 'two map entries followed by selection', async (t) => {
      let selected = 0;
      let revision = 0;
      const pauseReply = gate();
      const commands: GuardedCommand[] = [];
      const snapshot = () => ({ state: { ...state(1), selected }, session: sharedSession(revision) });
      const client = createBrowserClient({ token: 'host', pollInterval: 1, fetch: async (url, init) => {
        if (String(url).startsWith('/api/poll')) return response({ revision: revision + 1, images: [], error: null, ...snapshot() });
        const next: GuardedCommand = JSON.parse(String(init?.body));
        commands.push(next);
        if (next.commandRevision !== revision || next.expectedSelection !== selected) return response({ error: 'Stale shared edit' }, 409);
        if (next.command.type === 'select') selected = next.command.index;
        revision++;
        const result = { ok: true, ...snapshot() };
        if (commands.length === 1) await pauseReply.pending;
        return response(result);
      } });
      t.after(() => client.dispose());
      let published = -1;
      client.onState((next) => { published = next.selected ?? -1; });
      await until(() => published === 0);
      const first = client.command({ type: 'pause_preview' });
      const second = guestEdit ? Promise.resolve() : client.command({ type: 'pause_preview' });
      const select = client.command({ type: 'select', index: 1, previewPaused: true });
      await until(() => commands.length === 1);
      if (guestEdit) {
        selected = 2;
        revision++;
        await until(() => published === 2);
      }
      pauseReply.release();
      await Promise.all([first, second, guestEdit ? assert.rejects(select, /Stale shared edit/) : select]);
      assert.deepEqual(commands.map(({commandRevision}) => commandRevision), guestEdit ? [0, 1] : [0, 1, 2]);
      assert.equal(selected, guestEdit ? 2 : 1);
    });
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
  const filtering = client.command({ type: 'filters', query: 'second', tagQuery: '', dateFrom: '', dateTo: '', expectedRevision: 'filters-before-edit' });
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
  await assert.rejects(client.command({ type: 'toggle_preview_mute' }), /主机/);
  await assert.rejects(client.command({ type: 'preview_volume', volume: 75 }), /主机/);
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

test('idle delay and preview volume validate integer bounds before sending host preferences', async (t) => {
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
  for (const volume of [-1, 101, 2.5, NaN, Infinity]) {
    await assert.rejects(client.command({ type: 'preview_volume', volume }), /0 到 100/);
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

test('a tape seek keeps its exact Space predecessor without rolling back an equal-command-revision newer snapshot', async (t) => {
  const tape = 'a'.repeat(64);
  const next = (selected: number) => ({ ...state(1), selected, sourceTape: { revision: tape } });
  const seekGate = gate();
  let currentSelected = 0;
  let commandRevision = 1;
  let stateRevision = 10;
  const commands: GuardedCommand[] = [];
  const client = createBrowserClient({ token: 'host-token', pollInterval: 1, fetch: async (url, init) => {
    if (String(url).startsWith('/api/poll')) return response({
      revision: stateRevision,
      stateRevision,
      state: next(currentSelected),
      session: sharedSession(commandRevision),
      images: [],
      error: null,
    });
    commands.push(JSON.parse(String(init?.body)));
    if (commands.length === 1) {
      await seekGate.pending;
      return response({ ok: true, stateRevision: 20, state: next(1), session: sharedSession(2) });
    }
    return response({ ok: true });
  } });
  t.after(() => client.dispose());
  const published: (number | null)[] = [];
  client.onState((value) => { published.push(value.selected); });
  await until(() => published.at(-1) === 0);
  const seeking = client.command({ type: 'source_tape_seek', seconds: 4, revision: tape });
  const toggle = client.command({ type: 'toggle_playback' });
  await until(() => commands.length === 1);
  // The seek was acknowledged at selection 1, but an autonomous tape transition
  // has already published selection 2 without another command revision.
  currentSelected = 2;
  commandRevision = 2;
  stateRevision = 30;
  await until(() => published.at(-1) === 2);
  seekGate.release();
  await Promise.all([seeking, toggle]);
  assert.deepEqual(commands.map(({ command, projectGeneration, expectedSelection, commandRevision }) =>
    [command.type, projectGeneration, expectedSelection, commandRevision]), [
    ['source_tape_seek', 1, 0, 1],
    ['toggle_playback', 1, 1, 2],
  ]);
  assert.equal(published.includes(1), false, 'a stale seek reply must never publish over the newer autonomous snapshot');
  assert.equal(published.at(-1), 2);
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
