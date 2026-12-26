'use strict';

// Operational Node host bridge. Nothing in a report, URL, or peer export
// chooses the executable, the source ledger, a command argument or a path.
const { execFile } = require('node:child_process');
const { createHash } = require('node:crypto');
const fs = require('node:fs/promises');
const path = require('node:path');

function requireSafe(value) {
  if (!value) throw new Error('Invalid private review installation');
}

async function directory(name) {
  const info = await fs.lstat(name);
  requireSafe(info.isDirectory() && info.uid === process.getuid()
    && (info.mode & 0o7777) === 0o700 && await fs.realpath(name) === name);
}

async function readPrivate(file, mode, limit) {
  const { O_RDONLY, O_NOFOLLOW, O_NONBLOCK } = fs.constants;
  const f = await fs.open(file, O_RDONLY | O_NOFOLLOW | O_NONBLOCK);
  const stamp = info => [info.dev, info.ino, info.size, info.nlink, info.mode,
    info.uid, info.mtimeNs, info.ctimeNs].join(':');
  try {
    const before = await f.stat({ bigint: true });
    requireSafe(before.isFile() && before.uid === BigInt(process.getuid()) && before.nlink === 1n
      && (before.mode & 0o7777n) === BigInt(mode) && before.size > 0n && before.size <= BigInt(limit));
    const data = Buffer.alloc(Number(before.size));
    let read = 0;
    while (read < data.length) {
      const { bytesRead } = await f.read(data, read, data.length - read, read);
      requireSafe(bytesRead);
      read += bytesRead;
    }
    requireSafe(stamp(before) === stamp(await f.stat({ bigint: true }))
      && stamp(before) === stamp(await fs.lstat(file, { bigint: true })));
    return data;
  } finally { await f.close(); }
}

async function createWorker(root, config, peers) {
  const state = path.join(root, 'state');
  const file = path.join(root, 'codex-usage-private');
  const marker = path.join(root, 'native.json');
  await directory(root);
  await directory(state);
  const bytes = await readPrivate(marker, 0o600, 16384);
  const pin = JSON.parse(bytes);
  requireSafe(pin.version === 1 && typeof pin.sha256 === 'string' && /^[a-f0-9]{64}$/.test(pin.sha256)
    && !Object.hasOwn(config, 'python') && config.state === state
    && pin.ledger === config.ledger && path.resolve(pin.ledger) === pin.ledger
    && JSON.stringify(pin.peers) === JSON.stringify(peers)
    && [undefined, true, false].includes(pin.fixture)
    && (!pin.fixture || (config.sources?.fixture && !config.sources?.ssh)));
  const env = { PATH: path.join(root, 'no-executables'), HOME: state, TMPDIR: state,
    CODEX_USAGE_NATIVE_FLEET_PEERS: peers.join(',') };
  const children = new Set();
  let stopped = false;

  async function call(request) {
    const body = JSON.stringify(request);
    requireSafe(!stopped && Buffer.byteLength(body) <= 256 * 1024);
    await directory(root);
    await directory(state);
    requireSafe(bytes.equals(await readPrivate(marker, 0o600, 16384)));
    const exe = await readPrivate(file, 0o700, 64 * 1024 * 1024);
    requireSafe(createHash('sha256').update(exe).digest('hex') === pin.sha256 && !stopped);
    const large = request.operation === 'query' && request.path?.startsWith('/v1/report?');
    return new Promise((resolve, reject) => {
      const child = execFile(file, [], { cwd: root, env, encoding: 'buffer',
        maxBuffer: (large ? 80 : 24) * 1024 * 1024, killSignal: 'SIGKILL',
        timeout: request.operation === 'merge' ? 180000 : 120000 }, (error, stdout) => {
        children.delete(child);
        if (error) {
          const code = error.signal || error.code;
          return reject(Object.assign(new Error('Native review request failed'), { processCode: code }));
        }
        try { resolve(JSON.parse(new TextDecoder('utf-8', { fatal: true }).decode(stdout))); }
        catch { reject(new Error('Invalid native review response')); }
      });
      children.add(child);
      child.stdin.on('error', () => {});
      child.stdin.end(body);
    });
  }

  function stop() {
    stopped = true;
    for (const child of children) child.kill('SIGKILL');
  }
  requireSafe((await call({ operation: 'health' })).ready === true);
  return { call, stop };
}

module.exports = { createWorker, directory, readPrivate };
