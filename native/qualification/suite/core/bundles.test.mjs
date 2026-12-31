import assert from 'node:assert/strict';
import test from 'node:test';
import { tool } from '../tools.mjs';

const file = name => [name, 0o644];
const link = name => [name, 0o120777];

test('ZIP and build inputs reject ambiguous locations and links, then reuse only verified source bytes', () => {
  const safe = [file('tools/module')];
  const invalid = [file('../untrusted'), file('/foreign'), link('tools/alias')];
  const windows = [file('tools\\alias'), file('tools/file:stream'), file('c:/file')];
  for (const type of ['zip', 'windows', 'upstream']) {
    const bad = type === 'upstream' ? [...invalid, file('wrong/module')] : [...invalid, ...windows];
    if (type === 'zip') bad.push(file('tools/module'));
    const [valid, ...rejected] = tool('bundle', { type, rows: safe },
      ...bad.map(row => ({ type, rows: [...safe, row] })));
    if (type === 'zip') assert.deepEqual(valid, ['tools/module']);
    else {
      assert.deepEqual(valid, { first: 'tainted', fresh: 'original', same: false });
      const [corrupt] = tool('bundle', { type, rows: safe, corrupt: true });
      assert.match(corrupt.rejected, /checksum mismatch/);
    }
    assert.equal(rejected.length, bad.length);
    rejected.forEach(result => assert.match(result.rejected, /Unsafe|Duplicate|symlink/));
  }
});

test('Linux runtime archives require exact producer, complete tree, safe modes and internal file targets', () => {
  const original = ['install/bin', 0o755, 'file', ''];
  const alias = ['install/link', 0o777, 'link', 'bin'];
  const faults = [
    ['install/BIN', 0o644, 'file', ''], ['install/file', 0o666, 'file', ''],
    ['install/link', 0o777, 'link', 'absent'], ['install/dir/child', 0o644, 'file', ''],
    ['install/bin/child', 0o755, 'file', ''], ['install/hard', 0o644, 'hard', 'bin'],
    ['../file', 0o644, 'file', ''], ['install/set', 0o4755, 'file', ''],
  ];
  const [good, ...bad] = tool('bundle', ...[alias, ...faults].map(row => ({ type: 'tar', rows: [original, row] })));
  assert.deepEqual(good, ['install', 'install/bin', 'install/link']);
  assert.equal(bad.length, faults.length);
  bad.forEach(result => assert.ok(result.rejected));
  // POSIX mode and symlink preservation is specific to the Linux runtime producer.
  if (process.platform !== 'win32') {
    const [trees, inputs, producer] = tool('bundle', { type: 'runtime' },
      { type: 'runtime', inputs: 'other' }, { type: 'runtime', producer: 'changed' });
    assert.deepEqual(trees[0], trees[1]);
    assert.equal(trees[0].tool.mode, 0o700);
    assert.equal(trees[0].alias.target, 'tool');
    for (const fault of [inputs, producer]) assert.match(fault.rejected, /inputs or producer changed/);
  }
});
