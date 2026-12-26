'use strict';

const assert = require('node:assert/strict');
const { createHash } = require('node:crypto');
const fs = require('node:fs/promises');
const path = require('node:path');
const test = require('node:test');
const { host, scratch, unix } = require('./host-fixture.cjs');

const invalid = /Invalid private review installation/;
const peers = ['red', 'blue'];
const binary = Buffer.from('synthetic worker, not an executable');
const ready = { stdout: Buffer.from('{"ready":true,"version":"test"}\n') };
const health = { operation: 'health' };
const query = { operation: 'query', generation: 'snapshot-test', path: '/v1/report?x=1' };

async function installation(t, respond = () => ready) {
  const { createWorker, calls } = host(t, 'native-worker', respond);
  const root = await scratch(t);
  const state = path.join(root, 'state');
  const exe = path.join(root, 'codex-usage-private');
  const marker = path.join(root, 'native.json');
  const ledger = path.join(root, 'source', 'synthetic.sqlite');
  const config = { ledger, state, sources: { fixture: path.join(root, 'exports') } };
  const pin = { version: 1, ledger, peers, fixture: true,
    sha256: createHash('sha256').update(binary).digest('hex') };
  await fs.mkdir(state, { mode: 0o700 });
  await fs.writeFile(exe, binary, { mode: 0o700 });
  await fs.writeFile(marker, JSON.stringify(pin), { mode: 0o600 });
  const start = (options = config) => createWorker(root, options, peers);
  return { root, state, config, pin, marker, exe, start, calls };
}

test('refuse mismatched installations and bad pins before even sending health', unix, async t => {
  const { start, config, pin, marker, exe, calls } = await installation(t);
  for (const override of [
    { python: null }, { ledger: config.ledger + '.other' }, { state: config.state + '.other' },
    { sources: {} }, { sources: { ssh: {}, fixture: config.sources.fixture } },
  ]) await assert.rejects(start({ ...config, ...override }), invalid);
  for (const override of [
    { version: 2 }, { peers: peers.toReversed() }, { fixture: 1 },
    { sha256: '0'.repeat(64) }, { sha256: pin.sha256.toUpperCase() }, { sha256: [pin.sha256] },
  ]) {
    await fs.writeFile(marker, JSON.stringify({ ...pin, ...override }));
    await assert.rejects(start(), invalid);
  }
  for (const ledger of ['relative', config.ledger + '/../ledger']) {
    await fs.writeFile(marker, JSON.stringify({ ...pin, ledger }));
    await assert.rejects(start({ ...config, ledger }), invalid);
  }
  await fs.writeFile(marker, JSON.stringify(pin).padEnd(16385));
  await assert.rejects(start(), invalid);
  await fs.writeFile(marker, JSON.stringify(pin));
  await fs.chmod(marker, 0o640);
  await assert.rejects(start(), invalid);
  await fs.chmod(marker, 0o600);
  await fs.chmod(exe, 0o755);
  await assert.rejects(start(), invalid);
  await fs.chmod(exe, 0o700);
  await fs.truncate(exe, 64 * 1024 * 1024 + 1);
  // A digest mismatch would also reject this file. Require rejection before I/O.
  const open = fs.open;
  t.mock.method(fs, 'open', async (file, ...args) => {
    const handle = await open(file, ...args);
    if (file === exe) t.mock.method(handle, 'read', () => assert.fail('read oversized executable'));
    return handle;
  });
  await assert.rejects(start(), invalid);
  assert.equal(calls.length, 0);
});

test('startup requires explicit boolean readiness and rejects bad UTF-8 or JSON', unix, async t => {
  let response;
  const { start, calls } = await installation(t, () => response);
  for (const text of ['{}', '{"ready":false}', '{"ready":"true"}', '{"ready":1}', '[]']) {
    response = { stdout: Buffer.from(text) };
    await assert.rejects(start(), invalid);
  }
  for (const text of ['', '{"ready":true}{}', '{"ready":true,"x":"\xff"}']) {
    response = { stdout: Buffer.from(text, 'latin1') };
    await assert.rejects(start(), /Invalid native review response/);
  }
  response = { ...ready, error: { code: 2, message: 'synthetic private error' } };
  await assert.rejects(start(), { message: 'Native review request failed', processCode: 2 });
  assert.equal(calls.length, 9);
  for (const call of calls) assert.deepEqual(JSON.parse(call.body), health);
});

test('fixed worker executable, empty argv, isolated environment and per-operation limits', unix, async t => {
  const { start, root, state, exe, calls } = await installation(t, ({ body }) =>
    JSON.parse(body).operation === 'health' ? ready : { stdout: Buffer.from('{"ok":true}') });
  const worker = await start();
  const requests = [
    [health, 24, 120000],
    [query, 80, 120000],
    [{ ...query, path: '/v1/report-extra?cmd=$(ignored)' }, 24, 120000],
    [{ operation: 'merge', folder: 'fleet-test', name: 'red' }, 24, 180000],
  ];
  for (const [request] of requests.slice(1)) assert.deepEqual(await worker.call(request), { ok: true });
  worker.stop();
  assert.equal(calls.length, requests.length);
  for (const [index, [request, mib, timeout]] of requests.entries()) {
    const call = calls[index];
    assert.equal(call.file, exe);
    assert.deepEqual(call.args, []);
    assert.deepEqual(JSON.parse(call.body), request);
    assert.deepEqual(call.options, {
      cwd: root, encoding: 'buffer', maxBuffer: mib * 1024 * 1024, killSignal: 'SIGKILL', timeout,
      env: { PATH: path.join(root, 'no-executables'), HOME: state, TMPDIR: state,
        CODEX_USAGE_NATIVE_FLEET_PEERS: 'red,blue' },
    });
    assert.deepEqual(call.kills, []);
  }
});

test('the 256 KiB input limit counts serialized UTF-8 bytes, including framing', unix, async t => {
  const { start, calls } = await installation(t);
  const worker = await start();
  const request = { ...query, path: query.path + '\u00e9' };
  const limit = 256 * 1024;
  request.path += 'a'.repeat(limit - Buffer.byteLength(JSON.stringify(request)));
  await worker.call(request);
  assert.equal(Buffer.byteLength(calls[1].body), limit);
  request.path += 'a';
  assert.equal(JSON.stringify(request).length, limit);
  await assert.rejects(worker.call(request), invalid);
  assert.equal(calls.length, 2);
  worker.stop();
});

test('every call rechecks marker bytes, binary digest, directory modes and links', unix, async t => {
  const { start, root, marker, exe, state, calls, pin } = await installation(t);
  const worker = await start();
  for (const dir of [state, root]) {
    await fs.chmod(dir, 0o750);
    await assert.rejects(worker.call(query), invalid);
    await fs.chmod(dir, 0o700);
  }
  await fs.appendFile(marker, '\n');
  await assert.rejects(worker.call(query), invalid);
  await fs.writeFile(marker, JSON.stringify(pin));
  await fs.writeFile(exe, Buffer.alloc(binary.length, 0x61));
  await assert.rejects(worker.call(query), invalid);
  await fs.writeFile(exe, binary);
  await fs.rename(exe, exe + '.moved');
  await fs.symlink(exe + '.moved', exe);
  await assert.rejects(worker.call(query), { code: 'ELOOP' });
  assert.equal(calls.length, 1);
  worker.stop();
});

test('shutdown during async preflight prevents a late launch', unix, async t => {
  const { start, calls } = await installation(t);
  const worker = await start();
  const pending = worker.call(query);
  worker.stop();
  await assert.rejects(pending, invalid);
  assert.equal(calls.length, 1);
});

test('shutdown reaps outstanding workers, not completed or failed calls', unix, async t => {
  const started = Promise.withResolvers();
  const { start, calls } = await installation(t, ({ body }) => {
    switch (JSON.parse(body).operation) {
      case 'health': return ready;
      case 'merge': return { error: { code: 'ERR_CHILD_PROCESS_STDIO_MAXBUFFER' } };
      default:
        if (calls.length === 4) started.resolve();
        return null;
    }
  });
  const worker = await start();
  await assert.rejects(worker.call({ operation: 'merge' }), {
    processCode: 'ERR_CHILD_PROCESS_STDIO_MAXBUFFER', message: 'Native review request failed',
  });
  const pending = [query, query].map(request => assert.rejects(worker.call(request),
    { processCode: 'SIGKILL', message: 'Native review request failed' }));
  await started.promise;
  calls.at(-1).stdin.emit('error', new Error('simulated broken pipe'));
  worker.stop();
  await Promise.all(pending);
  worker.stop();
  await assert.rejects(worker.call(query), invalid);
  assert.deepEqual(calls.map(call => call.kills), [[], [], ['SIGKILL'], ['SIGKILL']]);
});
