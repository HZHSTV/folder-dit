import assert from 'node:assert/strict';
import { test } from 'node:test';
import { setTimeout as wait } from 'node:timers/promises';
import { createBrowserClient } from '../browser/client';
import { createPreferenceSaver, type PreferenceCommand } from '../renderer/preferenceSaves';

function gate() {
  let release!: () => void;
  const promise = new Promise<void>((resolve) => { release = resolve; });
  return { promise, release };
}

test('all Preferences edits share a synchronous pending gate and refuse overlapping saves', async () => {
  const first = gate();
  const sent: PreferenceCommand[] = [];
  const pending: boolean[] = [];
  const save = createPreferenceSaver(async (command) => { sent.push(command); await first.promise; }, (value) => pending.push(value));
  const active = save({ type: 'idle_render', enabled: false });
  // These arrive in the same event turn, before disabled controls can repaint.
  for (const command of [
    { type: 'idle_delay', seconds: 60 },
    { type: 'autoplay', enabled: false },
    { type: 'appearance', mode: 'dark' },
    { type: 'language', language: 'en' },
  ] satisfies PreferenceCommand[]) assert.equal(await save(command), false);
  assert.deepEqual(sent, [{ type: 'idle_render', enabled: false }]);
  assert.deepEqual(pending, [true]);
  first.release();
  assert.equal(await active, true);
  assert.deepEqual(pending, [true, false]);
});

test('an explicit retry after the previous reply uses the current transport guard', async (t) => {
  const first = gate();
  let revision = 0;
  const sent: { command: PreferenceCommand; commandRevision: number }[] = [];
  const snapshot = () => ({
    state: { projectGeneration: 3, selected: 0 },
    session: { role: 'host', sharing: true, addresses: [], inviteUrl: null, commandRevision: revision },
  });
  const response = (body: unknown, status = 200) => new Response(JSON.stringify(body), { status });
  const client = createBrowserClient({ token: 'fixture', pollInterval: 1000, fetch: async (url, init) => {
    if (String(url).startsWith('/api/poll')) return response({ revision: revision + 1, images: [], error: null, ...snapshot() });
    const command = JSON.parse(String(init?.body));
    sent.push(command);
    if (command.commandRevision !== revision) return response({ error: 'stale revision' }, 400);
    if (sent.length === 1) await first.promise;
    revision++;
    return response({ ok: true, ...snapshot() });
  } });
  t.after(() => client.dispose());
  let ready = false;
  client.onSession(() => { ready = true; });
  for (let attempt = 0; !ready && attempt < 100; attempt++) await wait(5);
  assert.ok(ready);
  const save = createPreferenceSaver((command) => client.command(command), () => {});
  const toggling = save({ type: 'idle_render', enabled: false });
  assert.equal(await save({ type: 'idle_delay', seconds: 60 }), false);
  first.release();
  assert.equal(await toggling, true);
  assert.equal(await save({ type: 'idle_delay', seconds: 60 }), true);
  assert.deepEqual(sent.map(({ command, commandRevision }) => [command.type, commandRevision]), [['idle_render', 0], ['idle_delay', 1]]);
});

test('failed saves propagate the error and release the gate for an explicit retry', async () => {
  const failure = new Error('Other collaborator changed the workspace');
  const pending: boolean[] = [];
  let attempts = 0;
  const save = createPreferenceSaver(async () => { if (++attempts === 1) throw failure; }, (value) => pending.push(value));
  const draft = { type: 'idle_delay', seconds: 90 } as const;
  await assert.rejects(save(draft), (error) => error === failure);
  assert.deepEqual(pending, [true, false]);
  assert.equal(await save(draft), true);
  assert.deepEqual(pending, [true, false, true, false]);
});
