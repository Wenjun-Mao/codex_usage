import assert from 'node:assert/strict';
import test from 'node:test';
import { tool } from '../tools.mjs';

const check = (kind, ...values) => tool('assurance', ...values.map(value => ({ check: kind, ...value })));

function editorCases(faults) {
  const [record] = check('desktop', {});
  const altered = faults.map(([edit]) => {
    const changed = structuredClone(record);
    edit(changed);
    assert.notDeepEqual(changed, record);
    return { record: changed };
  });
  const [passed, ...results] = check('desktop', { record }, ...altered);
  assert.deepEqual(passed, { accepted: true });
  assert.equal(results.length, faults.length);
  results.forEach((result, i) => assert.match(result.rejected ?? '', faults[i][1], 'mutation ' + i));
}

test('editor navigation rejects two matching but incorrect states at every step', () => {
  const both = (n, patch) => e => {
    const action = e.rendered_input[n];
    Object.assign(action.requested.state, patch);
    Object.assign(action.rendered.state, patch);
  };
  editorCases([
    ...Array.from({ length: 21 }, (_, n) =>
      [both(n, { group: 'foreign' }), new RegExp('at ' + n + ':')]),
    [both(3, { metric: 'tokens' }), /API cost/],
    [both(10, { day: '2027-01-01' }), /Previous/],
    [both(16, { day: '2026-12-21', detail: 'day:2026-12-21' }), /Yesterday/],
    [both(17, { detail: 'hour:2026-12-31T06:00:00+00:00' }), /01:00 UTC/],
    [both(19, { project: '/synthetic/project-01' }), /project-00/],
    [e => e.rendered_input.pop(), /Missing native inputs/],
    [e => { e.rendered_input[9].label = 'Daily'; }, /Hourly/],
    [e => { e.rendered_input[2].requested.scope = 'f'.repeat(64); }, /scope/],
    [e => { e.rendered_input[1].rendered.state.metric = 'credits'; }, /Project/],
    [e => { e.rendered_input.at(-1).keyboard = false; }, /keyboard/],
    [e => { e.rendered_input.at(-1).before = {}; }, /keyboard/],
  ]);
});

test('editor receipts bind the package, host, hover limits and visible theme history', () => {
  editorCases([
    [e => { e.qualified_package.sha256 = 'b'.repeat(64); }, /VSIX/],
    [e => { e.binary_sha256 = '0'.repeat(64); }, /collector/],
    [e => { e.qualification_input.hosted.receipt_id++; }, /another hosted/],
    [e => { e.native_host.commit = 'a'.repeat(40); }, /Foreign native/],
    [e => { e.harness.metadata_patch = { enableScripts: true }; }, /harness patch/],
    [e => { e.no_scripts_or_csp_relaxation = false; }, /safety/],
    [e => { e.credential_isolation = 'user'; }, /credentials/],
    ...[0.25, true, -0.1, null].map(v => [e => { e.hover_and_tab.hover_seconds[0] = v; }, /hover/]),
    [e => { e.hover_and_tab.tab_traversal = 'unknown'; }, /focus/],
    [e => { e.theme_journey.initial_allowance.has_observations = false; }, /native/i],
    [e => { e.theme_journey.updates[0].color = 'transparent'; }, /colors/],
    [e => { e.theme_journey.updates[1].configuration_persisted = false; }, /persistence/],
    [e => { e.theme_journey.deferred_history.issued_origin_verified = false; }, /deferred/i],
    [e => { e.theme_journey.allowance.rendered.inspection_sha256 = 'f'.repeat(64); }, /visibly/],
    [e => { e.theme_journey.speed.rendered.granularity = 'hourly'; }, /speed action/],
  ]);
});

test('old timing authority cannot change scope, survive replacement or apply to newer releases', () => {
  const [legacy, qualification, current, ...bad] = check('timing',
    { intent: 'win32-x64' },
    { purpose: 'nonpublishing', publish: false },
    { source: { version: '3.1.5' }, bound: false },
    { purpose: 'nonpublishing' },
    { source: { probe: true } },
    { source: { version: '3.1.5' } },
    { source: { sha: 'e'.repeat(40) } },
    { scope: { engine: 'chromium' } },
    { reference: { binding_sha256: 'a'.repeat(64) } },
    { replace: true },
    { intent: 'win32-x64', intent_patch: { sequence: 2 } },
    { intent: 'win32-x64', replace: true },
    { intent: 'darwin-arm64', replace: true });
  assert.deepEqual(legacy, { policy: 'deferred-known-latency', events: 2 });
  assert.deepEqual(qualification, { policy: 'deferred-known-latency', events: 1 });
  assert.deepEqual(current, { policy: 'hosted-webkit-observed', events: 1 });
  const reasons = [/cannot authorize publication/, /cannot authorize publication/, /legacy exception/,
    /another source/, /scope/, /current retained/, /another source/, /current D4/, /freezes/, /freezes/];
  assert.equal(bad.length, reasons.length);
  bad.forEach((result, index) => assert.match(result.rejected ?? '', reasons[index]));
});

test('restored runtime requires its independent producer, target, artifact and exact bytes', () => {
  const common = { schema: 1, target: 'linux-core', input_sha256: 'e'.repeat(64), seconds: 1.2 };
  const fresh = { ...common, mode: 'built', reason: 'unconfigured', input_sha256: null };
  const producer = { run: 76, attempt: 1, source: 'e'.repeat(40),
    workflow: '.github/workflows/qualification-runtime.yml' };
  const restored = { ...common, mode: 'restored', producer, artifact_id: 123, artifact_sha256: 'b'.repeat(64) };
  const faults = [
    { ...fresh, reason: 'arbitrary failure' }, { ...fresh, seconds: -1 }, { ...fresh, seconds: false },
    { ...restored, target: 'macos-package' }, { ...restored, mode: 'built' },
    { ...restored, input_sha256: '' }, { ...restored, artifact_id: true }, { ...restored, artifact_sha256: 2 },
    ...[{ attempt: 0 }, { run: 77 }, { source: 'deadbeef' }, { workflow: 'foreign' }]
      .map(change => ({ ...restored, producer: { ...producer, ...change } })),
  ];
  const [a, b, stale, ...results] = check('runtime', { record: fresh }, { record: restored },
    { record: restored, original: fresh }, ...faults.map(record => ({ record })));
  assert.deepEqual([a, b], [fresh, restored]);
  assert.match(stale.rejected, /hash differs/);
  assert.equal(results.length, faults.length);
  results.forEach(result => assert.match(result.rejected ?? '', /runtime|SHA-256|identifier/));
});
