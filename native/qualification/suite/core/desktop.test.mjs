import assert from 'node:assert/strict';
import { test } from 'node:test';
import { tool } from '../tools.mjs';

const request = (op, ...inputs) => tool('desktop', ...inputs.map(params => ({ op, ...params })));
const rejected = item => assert.match(item.rejected ?? '', /\S/);
const sandbox = 'local-only.codex-usage-rust-local-only';
const companion = 'synthetic.codex-usage-dashboard';

test('Windows modes reject overrides and session zero unless explicitly hosted', () => {
  const [hosted, ...invalid] = request('options', ...[['--hosted'], ['--interactive'],
    ['--hosted', '--host-zip', 'other'], ['--hosted', '--release']].map(args => ({ args })));
  assert.equal(hosted, true);
  assert.deepEqual(invalid, Array(3).fill({ exit: 2 }));
  const env = { PROCESSOR_ARCHITECTURE: 'AMD64', GITHUB_ACTIONS: 'true', RUNNER_OS: 'Windows',
    RUNNER_ARCH: 'X64', RUNNER_ENVIRONMENT: 'self-hosted' };
  const [manual, own, queries] = request('mode', { hosted: false, env }, { hosted: true, env },
    { hosted: true, env: { ...env, RUNNER_ENVIRONMENT: 'github-hosted' } });
  assert.match(manual.rejected, /session zero/);
  assert.match(own.rejected, /expected hosted/);
  assert.equal(queries, 0);
});

test('Windows short scratch names retain the same directory and every ancestor is checked', () => {
  const short = 'C:/Users/RUNNER~1/Temp';
  const expanded = 'C:/Users/runneradmin/Temp';
  const [valid, moved] = request('scratch', { short, expanded, same: true }, { short, expanded, same: false });
  assert.deepEqual(valid, { expanded, checked: ['C:/', 'C:/Users', 'C:/Users/RUNNER~1', short] });
  assert.match(moved.rejected, /changed/);
});

test('Windows unpacking refuses ambiguous paths, invalid pins, private builds and changed binaries', () => {
  const paths = ['file', '/absolute', 'a/../b', 'a\\b', 'a:b', 'con.txt', 'dir/nul',
    'dir/aux.png', 'trailing.', 'trailing ', 'x//y', 'file/./one', 'FIRST'];
  const [ok, ...bad] = request('inventory', ...paths.map(path => ({ entries: ['first', path] })));
  assert.equal(ok, true);
  bad.forEach(rejected);
  const [managed, rehearsal, ...invalid] = request('package', {}, { private: true }, { notices: false },
    { private: true, release: true }, { pin: '0'.repeat(64) }, { tamper: true });
  assert.deepEqual(managed, [companion, '3.0.0']);
  assert.deepEqual(rehearsal, [sandbox, '0.0.0']);
  invalid.forEach(rejected);
});

test('synthetic desktop profiles isolate settings, credentials, launch flags and managed selectors', () => {
  for (const [id, version, managed] of [[sandbox, '0.0.0', false], [companion, '3.0.0', true]]) {
    const [ok, bad] = request('profile', { id, version, managed }, { id, version, managed: !managed });
    rejected(bad);
    assert.equal(ok.managed, managed);
    assert.equal(ok.marker, !managed);
    assert.equal(Object.hasOwn(ok.env, 'CODEX_USAGE_NATIVE_SANDBOX'), !managed);
    const external = Object.keys(ok.env).filter(n => ok.env[n] === 'external' && n !== 'CODEX_USAGE_NATIVE_SANDBOX');
    assert.deepEqual(external.sort(), ['SystemRoot', 'WINDIR', 'DESKTOP_ID', 'DESKTOP_VERSION', 'TZ',
      'PYTHONNOUSERSITE', 'PYTHONDONTWRITEBYTECODE'].sort());
    assert.equal(ok.env.CODEX_HOME, 'trial/codex');
    assert.equal(ok.interval, null);
    assert.ok(ok.home && !ok.cli);
    assert.ok(ok.args.includes('--remote-debugging-port=0') && ok.args.includes('--remote-debugging-address=127.0.0.1'));
    assert.ok(!ok.args.some(a => /^--(headless|install|no-sandbox)/.test(a)));
    assert.equal(ok.editor['codexUsage.range'], 'all');
    assert.equal(ok.editor['telemetry.telemetryLevel'], 'off');
  }
});

test('listener tables retain address, byte order, owning process and exact loopback ports', () => {
  const ip = '7f000001';
  const ip6 = '00'.repeat(15) + '01';
  const v4 = { ipv6: false, raw: '0100000002000000' + ip + '2329' + '00'.repeat(10) + '08000000',
    ports: [9001], owners: [] };
  const v6 = { ipv6: true, raw: '01000000' + ip6 + '00000000238c' + '00'.repeat(26) + '0200000007000000',
    ports: [], owners: [7] };
  const [a, b, c, broken] = request('match', v4, { ...v4, ports: [9002] }, v6, { ...v6, raw: v6.raw.slice(0, -2) });
  assert.deepEqual(a, [[8, ip, 9001]]);
  assert.deepEqual(b, []);
  assert.deepEqual(c, [[7, ip6, 9100]]);
  rejected(broken);
  const [valid, ...bad] = request('confirm', ...[[8, ip, 4567], [9, ip, 4567], [8, '00000000', 4567],
    [8, ip, 4569]].map(row => ({ rows: [row, [7, ip, 4568]], ports: [4567, 4568], owners: [8, 7] })));
  assert.equal(valid, true);
  bad.forEach(rejected);
});

test('desktop receipt refuses adoption drift, changed trigger definitions and an unfenced writer', () => {
  const [good, ...bad] = request('ledger', {}, { identity: '4:2:1' }, { receipt: { key: 'native_v3_pending' } },
    { receipt: { initial: 1 } }, { replace: true }, { changed: true }, { managed: false }, { previous: 'different' },
    { mutate: true });
  assert.deepEqual(good, { managed_rollout: true, native_v3_adopted: true, native_v3_guards: 108,
    native_v3_guard_sha256: '2a99e45f99a54abd12f2a2874616adf882fb75e5ebd449dbbc65c4b6ddfc4a2d', adoption: 'fresh' });
  bad.forEach(rejected);
  assert.match(bad.at(-1).rejected, /codex_usage_native_v3/);
});

test('desktop capture evidence requires one clean append on startup and restart', () => {
  const stats = { files_appended: 1, files_reused: 3, file_errors: 0 };
  const runs = [4, 1, 0, 1].map((count, i) => [i, i % 2 ? 'manual' : 'startup', i + 1, count, stats]);
  const [first, second, ...bad] = request('captures', { step: 1, runs: runs.slice(0, 2) }, { step: 2, runs },
    ...[[1, 'startup'], [2, 3], [3, 0], [4, { ...stats, files_reused: 2 }]].map(([i, v]) =>
      ({ step: 2, runs: runs.with(3, runs[3].with(i, v)) })));
  assert.deepEqual(first.parsed_files, [4, 1]);
  assert.deepEqual(second, { requests: ['startup', 'manual'], revisions: [3, 4], parsed_files: [0, 1] });
  bad.forEach(rejected);
});

test('a disposable desktop journey detects leaked jobs, sockets, descriptors and a foreign host', () => {
  const [good, ...bad] = request('journey', ...['', 'job', 'port', 'descriptor', 'host'].map(fault => ({ fault })));
  assert.deepEqual(good, [291000, 326000].map(visible => ({ visible, retired: true, gone: true, appended: true })));
  [/unclean exit/, /port still listening/, /descriptor left behind/, /foreign collector or host/]
    .forEach((pattern, i) => assert.match(bad[i].rejected, pattern));
});
