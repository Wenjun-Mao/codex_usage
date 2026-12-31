import assert from 'node:assert/strict';
import { test } from 'node:test';
import { tool } from '../tools.mjs';

// Exercise the producer against clean then independently altered data. Every
// rejected input must reach the validator; bridge exceptions fail the test.
function evidence(gate) {
  const records = tool('payload', gate);
  const mutations = [];
  const change = (file, why, alter, reason = /\S/) => {
    assert.ok(Object.hasOwn(records, file), file);
    const value = alter(structuredClone(records[file]));
    assert.notDeepEqual(value, records[file], why);
    mutations.push({ delta: { [file]: value }, why, reason });
  };
  const set = (file, paths) => {
    for (const [path, value] of Object.entries(paths)) {
      change(file, file + ':' + path, data => {
        const parts = path.split('.');
        const key = parts.pop();
        const parent = parts.reduce((obj, field) => obj[field], data);
        assert.ok(Object.hasOwn(parent, key), path);
        parent[key] = value;
        return data;
      });
    }
  };
  function verify(required) {
    const [accepted, ...results] = tool('payload', gate, {}, ...mutations.map(m => m.delta));
    assert.deepEqual(accepted, [...required, 'files', 'source'].sort());
    assert.equal(results.length, mutations.length);
    results.forEach((result, i) => {
      const { why, reason } = mutations[i];
      assert.match(result.rejected ?? '', reason, why + ': ' + JSON.stringify(result));
    });
  }
  return { records, mutations, change, set, verify };
}

const win = 'package-win32-x64';
const mac = 'package-darwin-arm64';
const expected = gate => ['collector_native', 'extension_tests', 'native_runtime', 'package',
  'native_reports', 'rust_tests', 'wal', ...(gate === win ? ['windows_desktop'] : [])];

for (const gate of [mac, win]) {
  test(gate + ' rejects missing proof, obsolete proof and count-preserving native substitutions', () => {
    const { records, mutations, change, verify } = evidence(gate);
    for (const file of Object.keys(records).filter(n => n !== 'package.vsix')) {
      change(file, 'missing ' + file, () => null);
    }
    for (const file of ['runtime-preparation.json', 'collector-parallel.json']) {
      mutations.push({ delta: { [file]: {} }, why: file, reason: /Python package/ });
    }
    const rust = 'rust-tests.json';
    for (const group of ['marketplace', 'workspace', 'upgrade']) {
      for (const operation of ['renamed', 'ignored', 'filtered', 'extra', 'miscount', 'truncated', 'interleaved']) {
        change(rust, group + ' ' + operation, data => {
          const raw = data.runs[group];
          const line = raw.match(/^test [a-z0-9_:]+ \.\.\. ok$/m)[0];
          data.runs[group] = {
            renamed: raw.replace(line, 'test looks_successful ... ok'),
            ignored: raw.replace(line, line.replace('... ok', '... ignored')),
            filtered: raw.replace('0 filtered out', '1 filtered out'),
            extra: raw.replace(line, line + '\n' + line),
            miscount: raw.replace(/running \d+ test/, 'running 90000 test'),
            truncated: raw.slice(0, raw.lastIndexOf('test result:')),
            interleaved: raw.replace(line, 'running 1 test\n' + line),
          }[operation];
          return data;
        }, /native/i);
      }
    }
    change(rust, 'same count, duplicated name', data => {
      const [a, b] = data.runs.workspace.match(/^test .* \.\.\. ok$/gm);
      data.runs.workspace = data.runs.workspace.replace(b, a);
      return data;
    }, /duplicates/);
    verify(expected(gate));
  });
}

test('libtest slow notices require a later named success within the same suite', () => {
  const file = 'rust-tests.json';
  const rust = tool('payload', win)[file];
  const raw = rust.runs.workspace;
  const name = 'each_additive_upgrade_is_backed_up_fenced_and_preserves_events';
  const ok = 'test ' + name + ' ... ok';
  const note = 'test ' + name + ' has been running for over 60 seconds';
  assert.ok(raw.includes(ok));
  const first = raw.match(/^test ([a-z0-9_:]+) \.\.\. ok$/m);
  assert.notEqual(first[1], name);
  const split = 'running 1 test\n' + note + '\n' + first[0] + '\n' +
    'test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.1s\n' +
    raw.replace(first[0] + '\n', '').replace(/(running |result: ok\. )(\d+)/g, (_, p, n) => p + (n - 1));
  const update = workspace => ({ [file]: { ...rust, runs: { ...rust.runs, workspace } } });
  const bad = [
    note + '\n' + raw, raw + note + '\n',
    raw.replace(ok, note),
    raw.replace(ok, ok + '\n' + note),
    raw.replace(ok, [note, note, ok].join('\n')),
    raw.replace(ok, note.replace(name, 'not_a_test') + '\n' + ok),
    raw.replace(ok, note + ' extra\n' + ok),
    raw.replace(ok, note + '\n' + ok.replace('ok', 'FAILED')),
    split,
  ];
  const interleaved = raw.replace(first[0], [note, note.replace(name, first[1]), first[0]].join('\n'));
  const [accepted, concurrent, control, ...results] = tool('payload', win,
    update(raw.replace(ok, note + '\n' + ok)), update(interleaved),
    update(split.replace(note + '\n', '')), ...bad.map(update));
  assert.deepEqual(accepted, [...expected(win), 'files', 'source'].sort());
  assert.deepEqual(concurrent, accepted);
  assert.deepEqual(control, accepted);
  assert.equal(results.length, bad.length);
  results.forEach((result, i) => assert.match(result.rejected ?? '', /native/i, 'case ' + i));
});

test('JUnit, collector events and final runner summaries must describe the same named executions', () => {
  for (const [gate, scope] of [['metadata', 'metadata'], ['core', 'core'], [win, 'extension']]) {
    const { change, set, verify } = evidence(gate);
    const xml = scope + '-tests.xml';
    const inventory = scope + '-inventory.json';
    for (const [why, replace] of [
      ['file', text => text.replace('file="', 'file="not-')],
      ['skip', text => text.replace('/>', '><skipped/></testcase>')],
      ['count', text => text.replace(/tests="\d+"/, 'tests="0"')],
      ['case', text => text.replace('name="', 'name="extra-')],
    ]) change(xml, why, replace, /JUnit/);
    set(inventory, {
      complete: false, schema: true, 'cases.0.todo': true, 'cases.0.outcome': 'failed',
      'cases.0.skipped': true, 'cases.0.identity.0': 'changed.js', 'collected.0.1': 'unrelated',
      'summaries.0.success': false, 'summaries.0.counts.cancelled': 1, 'summaries.0.counts.tests': 0,
    });
    if (gate === 'core') {
      set('linux-rust.json', { platform: 'darwin', crates: [], run: 'running 0 tests\n' });
      set('runtime-preparation.json', { target: 'macos-package', reason: 'unsafe diagnostics' });
    }
    verify(gate === win ? expected(win) : gate === 'core' ? ['runtime_preparation', 'tests'] : ['tests']);
  }
});

test('native runtime, checkpoint, adoption, process and desktop proofs stay bound to the Windows VSIX', () => {
  const { set, verify } = evidence(win);
  const digest = '9'.repeat(64);
  set('native-runtime.json', {
    collector_sha256: digest, cargo_lock_sha256: digest, rustc: 'unknown', triple: 'x86_64-pc-windows-gnu',
    imports: ['kernel32.dll', 'VCRUNTIME140.dll'], 'engine.managed_rollout': false,
    'engine.collector_version': '2.14.0', 'engine.source_id': 'stale', 'engine.compile_options': ['THREADSAFE=1'],
  });
  set('sqlite-maintenance.json', {
    collector_sha256: digest, 'restarted.log_frames': 2, 'completed.wal_after': 1,
    source_unchanged: false, records_equal: 1, integrity: 'corrupt',
  });
  set('collector-native.json', {
    collector_sha256: digest, 'migration.backup_verified': false, 'migration.usage_equal': false,
    'migration.retired_transfer_routes': 'accepted', 'cold.files_parsed': 0,
    'unchanged.source_bytes_read': 1, 'append.files_appended': 0,
    'restart.oracle_equal': false, 'checks.clean_shutdown': false, 'checks.second_writer_refused': false,
    'checks.stale_action_rejected': false, 'checks.restart_csv_equal': false, 'checks.storage_exact': false,
    'cleanup.collector_observed_exited': false,
  });
  set('windows-desktop.json', {
    package_sha256: digest, 'host.commit': '4'.repeat(40), source_sha: '5'.repeat(40), mode: 'local',
    passes: [], temporary_tree_removed: false, 'passes.0.wal_bytes': false,
    'passes.0.job_retired': false, 'passes.0.ports_closed': false, 'passes.1.descriptor_absent': false,
    'passes.1.parsed_files': [4, 1], 'passes.1.revisions': [2, 3], 'passes.0.trusted_tokens': 0,
  });
  verify(expected(win));
});

test('no platform accepts a foreign agent, loose runtime, invalid manifest or unsigned archive member paths', () => {
  for (const gate of [win, mac]) {
    const { records, change, verify } = evidence(gate);
    const agent = records['package.vsix'].find(name => name.startsWith('extension/bin/'));
    for (const path of ['../escape', '/absolute', 'extension/../escape', 'D:/escape', 'extension/bin/other/agent',
      'extension/debug.PDB', 'extension/shim.py', 'extension/foo.DLL', 'extension/foreign.node',
      'extension/apps/desktop/README', 'extension/agent.exe', 'extension/legacy.pyc']) {
      change('package.vsix', path, () => ({ [path]: 'foreign' }));
    }
    for (const path of [agent, 'extension.vsixmanifest', 'extension/out/extension.js',
      'extension/package.json', 'extension/THIRD_PARTY_NOTICES.txt']) {
      change('package.vsix', 'absent ' + path, () => ({ [path]: null }));
    }
    change('package.vsix', 'wrong publisher', () => ({ 'extension/package.json': '{"publisher":"different"}' }));
    change('package.vsix', 'wrong target', () => ({ 'extension.vsixmanifest': '<PackageManifest/>' }));
    verify(expected(gate));
  }
});

test('the report contract requires complete ranking, matching calendar links and inspected CSV rows', () => {
  for (const gate of [mac, win]) {
    const { set, verify } = evidence(gate);
    set('native-reports.json', {
      schema: 1, collector_sha256: '1'.repeat(64), contract: 'replay-only',
      'scenarios.mixed.calendar.today': [0, 0], 'scenarios.history.calendar.month': [1, 2],
      'scenarios.partial.reports': 0, 'scenarios.ranking.cases': 0, 'scenarios.ranking.commands': 0,
      'scenarios.ranking.exports': 0, 'scenarios.ranking.failed': 1, 'scenarios.empty.failed': false,
    });
    verify(expected(gate));
  }
});

test('each visual gate rejects missing or substituted cases and warm work regressions', () => {
  for (const lane of ['screenshots-allowance', 'breakdown', 'speed', 'overlay', 'hover']) {
    const { records, change, set, verify } = evidence('visual-' + lane);
    for (const file of Object.keys(records).filter(name => name.endsWith('/verification.json'))) {
      set(file, { synthetic_only: false, status: 'pending', assertions: [], completed: [] });
      change(file, 'substituted case', data => {
        data.completed[0] = data.completed[1];
        return data;
      });
    }
    if (lane === 'speed') set('speed/evidence.json', { 'performance.warm_monetary_materializations': 1 });
    if (lane === 'breakdown') set('breakdown/evidence.json', { 'performance.warm_history_materializations_fits_reprices': 1 });
    if (lane === 'hover') {
      set('hover/process.json', { ownership: 'unknown', seconds: 9999, status: 'timeout' });
      set('hover/verification.json', {
        'timing_context.origin.run': 45, 'timing_context.execution': 'local', observations: [],
        'observations.0.seconds': 2, 'observations.0.baseline.visible': true,
        'observations.0.matched.hover': false, 'observations.0.disposition': 'deferred',
      });
    }
    verify(['visual']);
  }
});
