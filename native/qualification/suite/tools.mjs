import { strict as assert } from 'node:assert';
import { spawnSync } from 'node:child_process';
import { closeSync, mkdtempSync, openSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { resolve } from 'node:path';

export const root = resolve(import.meta.dirname, '../../..');
export const read = file => readFileSync(resolve(root, file), 'utf8');
export const json = file => JSON.parse(read(file));

// Invoke only release tools, without inheriting credentials or user profiles.
export function tool(name, ...requests) {
  const python = process.env.QUALIFICATION_PYTHON;
  assert.ok(python, 'Use scripts/qualify_checks.py with the locked interpreter');
  const env = Object.fromEntries(Object.entries(process.env).filter(([key]) =>
    /^(PATH|SYSTEMROOT|WINDIR|LANG|LC_ALL|TEMP|TMP|TMPDIR|LD_LIBRARY_PATH)$/i.test(key)));
  // Multi-MiB mutation batches can block spawnSync's stdin pipe on macOS.
  const scratch = mkdtempSync(resolve(tmpdir(), 'cu-proof-'));
  const input = resolve(scratch, 'requests.json');
  let fd;
  try {
    writeFileSync(input, JSON.stringify(requests), { mode: 0o600, flag: 'wx' });
    fd = openSync(input, 'r');
    const run = spawnSync(python, ['-IB', resolve(import.meta.dirname, 'fixtures/bridge.py'), name], {
      cwd: root, stdio: [fd, 'pipe', 'pipe'], encoding: 'utf8', env,
      maxBuffer: 4 * 1024 * 1024, timeout: 60000,
    });
    assert.ifError(run.error);
    assert.equal(run.status, 0, run.stderr || run.stdout);
    return JSON.parse(run.stdout);
  } finally {
    if (fd !== undefined) closeSync(fd);
    rmSync(scratch, { recursive: true, force: true });
  }
}
