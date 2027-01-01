import assert from 'node:assert/strict';
import test from 'node:test';
import { tool } from '../tools.mjs';

const requests = (kind, ...items) => tool('coordinator', ...items.map(item => ({ kind, ...item })));

test('lost delivery persists before dispatch; restart in a second directory does not redeliver', () => {
  const [result, prior, denied] = requests('publication',
    { steps: [{}, { other: true }, { other: true }, { fields: { dry_run: 'true' } },
      { tamper: true }, { candidate: { sha: 'b'.repeat(40) } }] },
    { steps: [{}], prior: [{ path: '.github/workflows/promote-vsix.yml', display_title: 'x dry-run=false' }] },
    { steps: [{ allow: false }, { name: 'overlap' }] });
  assert.deepEqual(result.calls, [['gh', 'workflow', 'run']]);
  assert.deepEqual(result.retained, [true]);
  assert.match(result.outcomes[0], /Pending.*unknown/);
  assert.match(result.outcomes[1], /^[a-f0-9-]{36}$/);
  assert.equal(result.outcomes[1], result.outcomes[2]);
  for (const [i, pattern] of [/Saved dispatch differs/, /canonical intent/, /candidate.*differs/].entries())
    assert.match(result.outcomes[3 + i], pattern);
  assert.deepEqual(result.phases, ['interrupted-or-failed', 'interrupted-or-failed']);
  assert.deepEqual(prior.calls, []);
  assert.match(prior.outcomes[0], /dispatch already exists/);
  assert.deepEqual(denied.calls, []);
  assert.match(denied.outcomes[0], /explicit prepare/);
  assert.match(denied.outcomes[1], /Timeout/);
});

test('a lost tag reply only permits matching readback, never a second push or force', () => {
  const steps = [{}, { other: true }, { remote: 'a'.repeat(40) }, { remote: 'f'.repeat(40) }];
  const [result] = requests('publication', { steps: steps.map(step => ({ name: 'tag', ...step })) });
  assert.deepEqual(result.calls, [['git', 'tag', 'v2.12.6'], ['git', 'push', 'origin']]);
  assert.deepEqual(result.retained, [true, true]);
  assert.match(result.outcomes[0], /Pending.*reply unknown/);
  assert.match(result.outcomes[1], /Pending.*attempted/);
  assert.equal(result.outcomes[2], 'v2.12.6');
  assert.match(result.outcomes[3], /never move/);
});

test('the run observer accepts only one complete, successful, candidate-bound workflow', () => {
  const operation = { request_id: '11111111-1111-4111-8111-111111111111',
    workflow: '.github/workflows/package-vsix.yml', ref: 'main', fields: {}, created_at: '2026-11-12' };
  const run = { id: 70, repository: { full_name: 'Wenjun-Mao/codex_usage', id: 5 },
    head_repository: { id: 5 }, event: 'workflow_dispatch', path: operation.workflow,
    head_sha: 'a'.repeat(40), head_branch: 'main', run_attempt: 1, status: 'completed', conclusion: 'success',
    display_title: 'Qualify Codex Usage VSIX ref=main probe=false request=' + operation.request_id };
  const frame = (rows, total = rows.length) => ({ operation, reply: { total_count: total, workflow_runs: rows } });
  const faults = [{ head_repository: { id: 6 } }, { head_sha: 'b'.repeat(40) }, { event: 'push' },
    { path: 'foreign' }, { run_attempt: 2 }, { head_branch: 'other' }, { conclusion: 'cancelled' },
    { display_title: 'Runtime pilot' + run.display_title.slice(7) }];
  const [id, ...bad] = requests('observe', frame([run]), ...faults.map(f => frame([{ ...run, ...f }])),
    frame([]), frame([run], 2), frame([run, run]), frame([run, { ...run, id: 71 }]));
  assert.equal(id, run.id);
  assert.equal(bad.length, 12);
  bad.forEach(row => assert.ok(row.rejected));
});

test('official bytes, publisher intents, catalog and manifest must agree for both platforms', () => {
  const [first, second, ...bad] = requests('receipt',
    ...['05', '06'].map(h => ({ verification: { verifiedAt: '2026-11-01T' + h + ':30:00Z' } })),
    { verification: { commit: 'c'.repeat(40) } }, { verification: { promotionAttempt: 2 } },
    { verification: { targets: [] } }, { qualification: { status: 'uploaded-awaiting-public-validation' } },
    { qualification: { manifest_sha256: 'a'.repeat(64) } }, { publisher: { prior_intents: {} } },
    { alter: 'win32-x64' }, { alter: 'darwin-arm64' });
  assert.equal(first[0], '2026-11-01');
  assert.match(first[1], /01:30:00 EDT/);
  assert.match(second[1], /01:30:00 EST/);
  assert.equal(bad.length, 8);
  bad.forEach(row => assert.ok(row.rejected));
});

test('local preflight cannot reuse stale or incomplete evidence and unknown inputs run all suites', () => {
  const docs = { paths: ['docs/release.md'], receipt: {} };
  const [pass, changed, renderer, empty, ...bad] = requests('preflight', docs,
    { paths: ['native/examples/qualification/speed.rs', 'unfamiliar'] },
    { paths: ['native/qualification/visual/economics.mjs'] },
    { paths: ['native/examples/qualification/speed.rs'] },
    { paths: ['.github/workflows/package-vsix.yml'], receipt: {} },
    ...[{ fast_tests: [] }, { status: 'published' }, { identity: {} },
      { evidence: { speed: '.' } }].map(receipt => ({ ...docs, receipt })));
  assert.equal(pass.status, 'local-preflight-only');
  assert.deepEqual(pass.identity.suites, []);
  assert.deepEqual(pass.fast_tests.map(row => row[1]), ['scripts/qualify_checks.py', 'scripts/qualify_checks.py', 'test']);
  const rust = pass.fast_tests[2];
  const targets = rust.filter((_, i) => rust[i - 1] === '--test');
  for (const name of ['differential', 'released_inputs', 'monetary', 'comparison_ranking', 'reconcile',
    'clock', 'overview', 'allowance_replacement_wording', 'allowance_replacement_saturation',
    'presentation', 'returned', 'history', 'archive', 'image_items', 'media_replacement_projection']) {
    assert.ok(targets.includes(name), 'missing local preflight: ' + name);
  }
  const withoutReconciliation = structuredClone(pass.fast_tests);
  withoutReconciliation[2].splice(rust.indexOf('reconcile') - 1, 2);
  const [incomplete] = requests('preflight', { ...docs, receipt: { fast_tests: withoutReconciliation } });
  assert.ok(incomplete.rejected);
  assert.deepEqual(changed.identity.suites, ['screenshots-allowance', 'speed', 'breakdown', 'overlay', 'hover']);
  assert.deepEqual(renderer.identity.suites, ['screenshots-allowance']);
  assert.deepEqual(empty.identity.suites, ['screenshots-allowance', 'speed']);
  bad.forEach(row => assert.ok(row.rejected));
});
