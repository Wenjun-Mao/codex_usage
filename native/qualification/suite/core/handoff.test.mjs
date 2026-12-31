import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { existsSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { root } from '../tools.mjs';

test('the native theme handoff publishes only a complete record, including after a fault', () => {
  for (const fault of ['ok', 'write', 'rename']) {
    for (const exists of [false, true]) {
      const dir = mkdtempSync(join(tmpdir(), 'cu-handoff-'));
      try {
        const assigned = join(dir, 'theme-assigned.json');
        const old = exists ? JSON.stringify({ phase: 'unrequested', serial: 1, theme: 'day' }) : null;
        if (exists) writeFileSync(assigned, old);
        const probes = execFileSync(process.execPath, [
          join(root, 'tests/native_signal_fixture.cjs'), dir, fault,
        ], { cwd: root, timeout: 10000, encoding: 'utf8' });
        assert.deepEqual(JSON.parse(probes), [old, old]);
        assert.ok(!readdirSync(dir).some(name => name.startsWith('theme-assigned.json.')));
        const result = existsSync(assigned) ? readFileSync(assigned, 'utf8') : null;
        if (fault === 'ok') {
          const { phase, serial, theme } = JSON.parse(result);
          assert.deepEqual([phase, serial, theme], ['loaded', 1, 'night']);
        } else {
          assert.equal(result, old);
          assert.ok(readFileSync(join(dir, 'failure.txt'), 'utf8').includes('injected ' + fault + ' failure'));
        }
      } finally {
        rmSync(dir, { recursive: true, force: true });
      }
    }
  }
});
