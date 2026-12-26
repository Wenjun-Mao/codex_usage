'use strict';

const childProcess = require('node:child_process');
const { EventEmitter } = require('node:events');
const fs = require('node:fs/promises');
const os = require('node:os');
const path = require('node:path');

const unix = { skip: typeof process.getuid !== 'function' || !fs.constants.O_NOFOLLOW
  ? 'requires Unix ownership and no-follow opens' : false, timeout: 10000 };

async function scratch(t) {
  const base = await fs.realpath(os.tmpdir());
  const root = await fs.mkdtemp(path.join(base, 'host test-'));
  t.after(() => fs.rm(root, { recursive: true, force: true }));
  await fs.chmod(root, 0o700);
  return root;
}

// Both modules capture execFile at require time. Load a fresh copy under the
// double so even a failing configuration test cannot reach an actual program.
function host(t, name, respond) {
  const calls = [];
  t.mock.method(childProcess, 'execFile', (file, args, options, callback) => {
    const stdin = new EventEmitter();
    const call = { file, args, options, stdin, kills: [] };
    const finish = ({ error = null, stdout = Buffer.alloc(0) }) =>
      queueMicrotask(() => callback(error, stdout));
    stdin.end = body => {
      call.body = body;
      calls.push(call);
      const reply = respond?.(call);
      if (reply) finish(reply); // No reply leaves the child running until stop().
    };
    return {
      stdin,
      kill(signal) {
        call.kills.push(signal);
        finish({ error: { signal } });
      },
    };
  });
  const id = require.resolve('../' + name + '.cjs');
  const previous = require.cache[id];
  delete require.cache[id];
  try {
    return { calls, ...require(id) };
  } finally {
    if (previous) require.cache[id] = previous;
    else delete require.cache[id];
  }
}

module.exports = { host, scratch, unix };
