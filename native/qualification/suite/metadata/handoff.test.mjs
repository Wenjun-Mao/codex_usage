import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import test from 'node:test';
import { json, read } from '../tools.mjs';

function reviewed(name, digest) {
  const body = read('scripts/verification/' + name + '.json').replaceAll('\r\n', '\n');
  assert.equal(createHash('sha256').update(body).digest('hex'), digest);
  return JSON.parse(body);
}

test('all prior Rust handoff witnesses still belong to the product and both native targets', () => {
  const history = reviewed('rust-retirement', '3a8732e24c97388113ba874c35d6c71d5e9361659d54ac289e4e8cefbc6fa627');
  const current = json('native/qualification/suite/rust-cases.json');
  const common = new Set(current.common.workspace);
  const moved = 'native/crates/dashboard/tests/allowance_replacement_gap_windows.rs';
  const owners = new Set();
  for (const [original, names] of Object.entries(history.suites)) {
    const file = original === moved ? 'native/crates/account/test-support/gaps.rs' : original;
    const cases = [...read(file).matchAll(/#\[test\]\s+fn (\w+)\(/g)].map(row => row[1]);
    for (const name of names) {
      assert.equal(cases.filter(n => n === name).length, 1, file + ': ' + name);
      assert.ok(common.has(original === moved ? 'gaps::' + name : name), name);
      assert.ok(!owners.has(name));
      owners.add(name);
    }
  }
  const prior = [...history.removed, ...history.supplemental, ...history.retained];
  assert.equal(owners.size, 196);
  assert.equal(prior.length, 413);
  assert.deepEqual(owners, new Set(prior.flatMap(row => row[2])));
});

test('the transfer retirement and its retained extension obligations remain intact', () => {
  const decision = reviewed('task-transfer-retirement', 'de257c66ecaeea01aaee010fda596c978a347fdee146628fe20c9c433b44cba8');
  const old = reviewed('extension-case-baseline', '1dbfc59d894e05393b185ab1e90f6a64e9117da44218ed86fdee9c4d416a70dc');
  const names = new Set(Object.values(json('native/qualification/suite/extension.json')).flat());
  assert.equal(decision.decision, '0076-retire-task-transfer');
  for (const name of old.required) assert.ok(names.has(name), name);
  for (const name of decision.extension.removed) assert.ok(!names.has(name), name);
});
