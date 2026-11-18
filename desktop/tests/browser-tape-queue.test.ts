import assert from 'node:assert/strict';
import { test } from 'node:test';
import { setTimeout as wait } from 'node:timers/promises';
import { createBrowserClient } from '../browser/client';
import type { AppState, BrowserSession, Command } from '../shared/protocol';

const tape = 'a'.repeat(64);
const response = (value: unknown, status = 200) => new Response(JSON.stringify(value), { status });
const controls = [
  { type: 'toggle_playback' },
  { type: 'step', forward: true },
  { type: 'navigate', forward: true },
] as const satisfies readonly Command[];
const seekSuccessors = [
  ...controls.slice(1),
  { type: 'source_tape_seek', seconds: 8, revision: tape },
] as const satisfies readonly Command[];
const snapshot = (selected: number, commandRevision: number, stateRevision: number, role: BrowserSession['role'] = 'host') => ({
  stateRevision,
  state: { projectGeneration: 1, selected, sourceTape: { revision: tape } } as AppState,
  session: { role, sharing: true, addresses: [], inviteUrl: null, commandRevision },
});
interface Request {
  command: Command;
  projectGeneration: number;
  expectedSelection: number | null;
  commandRevision: number;
}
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

test('tape seek successors use the successful seek and then their own repeat chain', async (t) => {
  for (const role of ['host', 'guest'] as const) for (const command of controls) for (const background of [false, true]) {
    await t.test(`${role} ${command.type}${background ? ' with thumbnail/viewport traffic' : ''}`, async (t) => {
      const delayed = gate();
      const requests: Request[] = [];
      let selected = 0;
      let revision = 1;
      const client = createBrowserClient({ token: 'test', pollInterval: 1000, fetch: async (url, init) => {
        if (String(url).startsWith('/api/poll')) return response({ revision: 1, ...snapshot(0, 1, 1, role), images: [], error: null });
        const request = JSON.parse(String(init?.body)) as Request;
        requests.push(request);
        if (request.command.type === 'source_tape_seek') {
          await delayed.pending;
          selected = 1;
          revision = 2;
        } else if (!['thumbnails', 'preview_width', 'preview_volume'].includes(request.command.type)) {
          if (request.projectGeneration !== 1 || request.expectedSelection !== selected || request.commandRevision !== revision) {
            return response({ error: 'Selection changed' }, 400);
          }
          selected++;
          revision++;
        }
        return response(snapshot(selected, revision, revision, role));
      } });
      t.after(() => client.dispose());
      let published = -1;
      client.onState((next) => { published = next.selected!; });
      await until(() => published === 0);
      const pending = [client.command({ type: 'source_tape_seek', seconds: 4, revision: tape })];
      if (background) pending.push(
        client.command({ type: 'thumbnails', indices: [0] }),
        client.command({ type: 'preview_width', width: 640 }),
      );
      if (background && role === 'host') pending.push(client.command({ type: 'preview_volume', volume: 10 }));
      pending.push(client.command(command));
      if (command.type !== 'toggle_playback') pending.push(client.command(command));
      const outcomes = Promise.allSettled(pending);
      await until(() => requests.length === 1);
      delayed.release();
      assert.deepEqual((await outcomes).map((result) => result.status), pending.map(() => 'fulfilled'));
      const successors = requests.filter((request) => request.command.type === command.type);
      assert.deepEqual(successors.map(({ expectedSelection, commandRevision }) => [expectedSelection, commandRevision]),
        command.type === 'toggle_playback' ? [[1, 2]] : [[1, 2], [2, 3]]);
      assert.equal(published, command.type === 'toggle_playback' ? 2 : 3);
      if (role === 'guest') assert.equal(requests.some((request) => request.command.type === 'preview_width'), false);
    });
  }
});

test('a failed tape seek cancels queued successor commands and their repeats', async (t) => {
  for (const command of seekSuccessors) await t.test(command.type, async (t) => {
    const delayed = gate();
    const writes: string[] = [];
    const client = createBrowserClient({ token: 'test', pollInterval: 1000, fetch: async (url, init) => {
      if (String(url).startsWith('/api/poll')) return response({ revision: 1, ...snapshot(0, 1, 1), images: [], error: null });
      const request = JSON.parse(String(init?.body)) as Request;
      writes.push(request.command.type);
      if (request.command.type === 'source_tape_seek') {
        await delayed.pending;
        return response({ error: 'Tape changed' }, 400);
      }
      return response(snapshot(0, 1, 1));
    } });
    t.after(() => client.dispose());
    let ready = false;
    client.onState(() => { ready = true; });
    await until(() => ready);
    const outcomes = Promise.allSettled([
      client.command({ type: 'source_tape_seek', seconds: 4, revision: tape }),
      client.command({ type: 'thumbnails', indices: [0] }),
      client.command(command),
      client.command(command),
    ]);
    await until(() => writes.length === 1);
    delayed.release();
    assert.deepEqual((await outcomes).map((result) => result.status), ['rejected', 'fulfilled', 'rejected', 'rejected']);
    assert.deepEqual(writes, ['source_tape_seek', 'thumbnails']);
  });
});

test('tape successors keep the raw seek response instead of a newer poll', async (t) => {
  for (const command of seekSuccessors) await t.test(command.type, async (t) => {
    const delayed = gate();
    const requests: Request[] = [];
    let newer = false;
    const client = createBrowserClient({ token: 'test', pollInterval: 1, fetch: async (url, init) => {
      if (String(url).startsWith('/api/poll')) return response({
        revision: newer ? 30 : 10,
        ...snapshot(newer ? 2 : 0, newer ? (command.type === 'source_tape_seek' ? 3 : 2) : 1, newer ? 30 : 10),
        images: [], error: null,
      });
      const request = JSON.parse(String(init?.body)) as Request;
      requests.push(request);
      if (requests.length === 1) {
        await delayed.pending;
        return response(snapshot(1, 2, 20));
      }
      return response({ error: command.type === 'source_tape_seek' ? 'Workspace changed' : 'Selection changed' }, 400);
    } });
    t.after(() => client.dispose());
    const published: number[] = [];
    client.onState((next) => { published.push(next.selected!); });
    await until(() => published.at(-1) === 0);
    const seeking = client.command({ type: 'source_tape_seek', seconds: 4, revision: tape });
    const successor = assert.rejects(client.command(command), /changed/);
    await until(() => requests.length === 1);
    newer = true;
    await until(() => published.at(-1) === 2);
    delayed.release();
    await Promise.all([seeking, successor]);
    assert.equal(requests[1].expectedSelection, 1);
    assert.equal(requests[1].commandRevision, 2);
    assert.equal(published.includes(1), false);
    assert.equal(published.at(-1), 2);
  });
});

test('commands invoked after a project or tape change do not inherit a pending seek', async (t) => {
  for (const command of seekSuccessors) for (const changed of ['project', 'tape']) await t.test(`${command.type} ${changed}`, async (t) => {
    const delayed = gate();
    const requests: Request[] = [];
    let newer = false;
    const client = createBrowserClient({ token: 'test', pollInterval: 1, fetch: async (url, init) => {
      if (String(url).startsWith('/api/poll')) {
        const next = snapshot(newer ? 3 : 0, newer ? 3 : 1, newer ? 30 : 10);
        if (newer && changed === 'project') next.state.projectGeneration = 2;
        if (newer && changed === 'tape') next.state.sourceTape.revision = 'b'.repeat(64);
        return response({ revision: next.stateRevision, ...next, images: [], error: null });
      }
      const request = JSON.parse(String(init?.body)) as Request;
      requests.push(request);
      if (requests.length === 1) {
        await delayed.pending;
        return response(snapshot(1, 2, 20));
      }
      return response({ ok: true });
    } });
    t.after(() => client.dispose());
    let selected = -1;
    client.onState((next) => { selected = next.selected!; });
    await until(() => selected === 0);
    const seeking = client.command({ type: 'source_tape_seek', seconds: 4, revision: tape });
    await until(() => requests.length === 1);
    newer = true;
    await until(() => selected === 3);
    const supplied = command.type === 'source_tape_seek' && changed === 'tape'
      ? { ...command, revision: 'b'.repeat(64) } : command;
    const successor = client.command(supplied);
    delayed.release();
    await Promise.all([seeking, successor]);
    assert.equal(requests[1].projectGeneration, changed === 'project' ? 2 : 1);
    assert.equal(requests[1].expectedSelection, 3);
    assert.equal(requests[1].commandRevision, 3);
    assert.deepEqual(requests[1].command, supplied);
  });
});

test('two or three queued tape seeks preserve their targets and chain exact successful guards', async (t) => {
  for (const role of ['host', 'guest'] as const) for (const count of [2, 3]) await t.test(`${role} ${count} seeks`, async (t) => {
    const delayed = gate();
    const requests: Request[] = [];
    let selected = 0;
    let revision = 1;
    const client = createBrowserClient({ token: 'test', pollInterval: 1000, fetch: async (url, init) => {
      if (String(url).startsWith('/api/poll')) return response({ revision: 1, ...snapshot(0, 1, 1, role), images: [], error: null });
      const request = JSON.parse(String(init?.body)) as Request;
      requests.push(request);
      if (request.command.type === 'source_tape_seek') {
        if (requests.length === 1) await delayed.pending;
        if (request.projectGeneration !== 1 || request.command.revision !== tape || request.commandRevision !== revision) {
          return response({ error: 'Workspace changed' }, 400);
        }
        selected++;
        revision++;
      }
      return response(snapshot(selected, revision, revision, role));
    } });
    t.after(() => client.dispose());
    let published = -1;
    client.onState((next) => { published = next.selected!; });
    await until(() => published === 0);
    const pending: Promise<void>[] = [];
    for (let index = 0; index < count; index++) {
      if (index > 0 && count === 3) pending.push(
        client.command({ type: 'thumbnails', indices: [index] }),
        client.command({ type: 'preview_width', width: 640 }),
      );
      pending.push(client.command({ type: 'source_tape_seek', seconds: 4 * (index + 1), revision: tape }));
    }
    const outcomes = Promise.allSettled(pending);
    await until(() => requests.length === 1);
    delayed.release();
    assert.deepEqual((await outcomes).map((result) => result.status), pending.map(() => 'fulfilled'));
    const seeks = requests.filter((request) => request.command.type === 'source_tape_seek');
    assert.deepEqual(seeks.map(({ expectedSelection, commandRevision }) => [expectedSelection, commandRevision]),
      Array.from({ length: count }, (_, index) => [index, index + 1]));
    assert.deepEqual(seeks.map(({ command }) => command), Array.from({ length: count }, (_, index) => ({ type: 'source_tape_seek', seconds: 4 * (index + 1), revision: tape })));
    assert.equal(published, count);
  });
});

test('consecutive tape seeks do not rebase intervening metadata or differently rendered seek signatures', async (t) => {
  for (const intervening of ['metadata', 'signature'] as const) await t.test(intervening, async (t) => {
    const delayed = gate();
    const requests: Request[] = [];
    const client = createBrowserClient({ token: 'test', pollInterval: 1000, fetch: async (url, init) => {
      if (String(url).startsWith('/api/poll')) return response({ revision: 1, ...snapshot(0, 1, 1), images: [], error: null });
      const request = JSON.parse(String(init?.body)) as Request;
      requests.push(request);
      if (requests.length === 1) {
        await delayed.pending;
        return response(snapshot(1, 2, 2));
      }
      return response({ error: 'Original guard rejected' }, 400);
    } });
    t.after(() => client.dispose());
    let ready = false;
    client.onState(() => { ready = true; });
    await until(() => ready);
    const pending = [client.command({ type: 'source_tape_seek', seconds: 4, revision: tape })];
    if (intervening === 'metadata') pending.push(client.command({ type: 'manual_date', value: '20261102' }));
    const supplied = { type: 'source_tape_seek', seconds: 8, revision: intervening === 'signature' ? 'b'.repeat(64) : tape } as const;
    pending.push(client.command(supplied));
    const outcomes = Promise.allSettled(pending);
    await until(() => requests.length === 1);
    delayed.release();
    assert.deepEqual((await outcomes).map((result) => result.status), pending.map((_, index) => index === 0 ? 'fulfilled' : 'rejected'));
    assert.deepEqual(requests.slice(1).map(({ expectedSelection, commandRevision }) => [expectedSelection, commandRevision]), requests.slice(1).map(() => [0, 1]));
    assert.deepEqual(requests.at(-1)?.command, supplied);
  });
});
