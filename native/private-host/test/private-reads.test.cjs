'use strict';

const assert = require('node:assert/strict');
const fs = require('node:fs/promises');
const path = require('node:path');
const test = require('node:test');
const { host, scratch, unix } = require('./host-fixture.cjs');
const { readPrivate } = require('../native-worker.cjs');

const peers = ['red', 'blue'];
const data = Buffer.from([0x1f, 0x8b, 0x00, 0x80, 0xff]);
const invalid = /Invalid private review installation/;

async function fixture(t) {
  const root = await scratch(t);
  const dir = path.join(root, 'exports');
  const file = path.join(dir, 'red.json.gz');
  await fs.mkdir(dir, { mode: 0o700 });
  await fs.writeFile(file, data, { mode: 0o600 });
  const { transport, calls } = host(t, 'native-transport');
  t.after(() => assert.equal(calls.length, 0));
  const open = (names = peers, target = dir) => transport(root, { fixture: target }, names);
  return { root, dir, file, open };
}

test('fixture names are restricted both at setup and on every read', unix, async t => {
  const { root, open } = await fixture(t);
  await fs.writeFile(path.join(root, 'outside.json.gz'), data, { mode: 0o600 });
  for (const bad of [
    [], ['red'], ['red', 'red'], ['red', 'blue', 'green'], ['red', 'a'.repeat(33)],
    ...['../outside', '.', '/red', 'a/b', 'blue\n', 'Blue', '-red', 'red\0'].map(n => ['red', n]),
  ]) await assert.rejects(open(bad), /Invalid private export/);
  const reader = await open();
  assert.deepEqual(await reader.read('red'), data);
  for (const name of ['../outside', 'red/../red', 'red.json.gz', 'green', '', ['red']]) {
    await assert.rejects(async () => reader.read(name), /Invalid private export/);
  }
  reader.stop();
  await assert.rejects(async () => reader.read('red'), /Invalid private export/);
});

test('validated fixture peers cannot be redirected after setup', unix, async t => {
  const { root, dir, open } = await fixture(t);
  const mutable = [...peers];
  const reader = await open(mutable);
  mutable[0] = '../outside';
  await fs.writeFile(path.join(root, 'outside.json.gz'), data, { mode: 0o600 });
  await assert.rejects(reader.read(mutable[0]), /Invalid private export/);
  assert.deepEqual(await reader.read('red'), data);
  await fs.rename(dir, dir + '-other');
  await fs.symlink(dir + '-other', dir);
  await assert.rejects(reader.read('red'), invalid);
  reader.stop();
});

test('fixture setup requires a canonical, private directory, including ancestors without symlinks',
  unix, async t => {
    const { root, dir, file, open } = await fixture(t);
    await fs.chmod(dir, 0o750);
    await assert.rejects(open(), invalid);
    await fs.chmod(dir, 0o700);
    const link = path.join(root, 'alias');
    await fs.symlink(root, link);
    for (const target of [link, path.join(link, 'exports'), file]) {
      await assert.rejects(open(peers, target), invalid);
    }
  });

test('fixture reads refuse links, non-files, wrong modes, empty and oversized input', unix, async t => {
  const { root, file, open } = await fixture(t);
  const reader = await open();
  const read = () => reader.read('red');
  await fs.chmod(file, 0o640);
  await assert.rejects(read(), invalid);
  await fs.chmod(file, 0o600);
  const alias = path.join(root, 'second');
  await fs.link(file, alias);
  await assert.rejects(read(), invalid);
  await fs.unlink(file);
  await fs.symlink(alias, file);
  await assert.rejects(read(), { code: 'ELOOP' });
  await fs.unlink(file);
  await fs.mkdir(file);
  await assert.rejects(read(), invalid);
  await fs.rmdir(file);
  await fs.writeFile(file, '', { mode: 0o600 });
  await assert.rejects(read(), invalid);
  await fs.truncate(file, 48 * 1024 * 1024 + 1);
  await assert.rejects(read(), invalid);
  reader.stop();
});

// Keep real file descriptors and stat calls. Interpose exactly at the read
// boundary so neither filesystem timestamp resolution nor scheduling matters.
function interceptOpen(t, inspect) {
  const open = fs.open;
  t.mock.method(fs, 'open', async (file, flags) => {
    const handle = await open(file, flags);
    inspect(handle, flags);
    return handle;
  });
}

test('private reads require the current owner even when path and fd metadata agree', unix, async t => {
  const { file } = await fixture(t);
  const wrongOwner = stat => async (...args) => {
    const info = await stat(...args);
    info.uid += 1n;
    return info;
  };
  interceptOpen(t, handle => t.mock.method(handle, 'stat', wrongOwner(handle.stat.bind(handle))));
  t.mock.method(fs, 'lstat', wrongOwner(fs.lstat));
  await assert.rejects(readPrivate(file, 0o600, data.length), invalid);
});

test('private reads complete short chunks up to the exact limit and close the handle', unix, async t => {
  const { file } = await fixture(t);
  await assert.rejects(readPrivate(file, 0o600, data.length - 1), invalid);
  let descriptor;
  interceptOpen(t, (handle, flags) => {
    descriptor = handle;
    assert.ok(flags & fs.constants.O_NOFOLLOW);
    assert.ok(flags & fs.constants.O_NONBLOCK);
    const read = handle.read.bind(handle);
    t.mock.method(handle, 'read', (buffer, offset, length, position) =>
      read(buffer, offset, Math.min(2, length), position));
  });
  assert.deepEqual(await readPrivate(file, 0o600, data.length), data);
  assert.equal(descriptor.fd, -1);
});

for (const change of ['early EOF', 'growth', 'replacement']) {
  test('private reads reject ' + change + ' during a read and close the handle', unix, async t => {
    const { file } = await fixture(t);
    let descriptor;
    if (change === 'replacement') {
      // Swap after the last descriptor stat: only the pathname check can catch it.
      const replacement = file + '.next';
      await fs.writeFile(replacement, data, { mode: 0o600 });
      const lstat = fs.lstat;
      t.mock.method(fs, 'lstat', async (name, options) => {
        if (name === file) await fs.rename(replacement, file);
        return lstat(name, options);
      });
    }
    interceptOpen(t, handle => {
      descriptor = handle;
      const read = handle.read.bind(handle);
      t.mock.method(handle, 'read', async (...args) => {
        if (change === 'early EOF') await fs.truncate(file, 0);
        const chunk = await read(...args);
        if (change === 'growth') await fs.appendFile(file, data);
        return chunk;
      });
    });
    await assert.rejects(readPrivate(file, 0o600, data.length), invalid);
    assert.equal(descriptor.fd, -1);
  });
}
