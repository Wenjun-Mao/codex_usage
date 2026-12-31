import assert from 'node:assert/strict';
import { test } from 'node:test';
import { tool } from '../tools.mjs';

const mac = 'darwin-arm64';
const win = 'win32-x64';
const foreign = '6'.repeat(40);
const qualified = { status: 'validated-for-publication', targets: [mac, win], publisher: 'd'.repeat(40) };

function verify(changes) {
  const [hosted, local, ...results] = tool('promotion', {}, { env: { GITHUB_ACTIONS: 'false' } },
    ...changes.map(([change]) => change));
  assert.deepEqual(hosted, qualified);
  assert.deepEqual(local, qualified);
  assert.equal(results.length, changes.length);
  changes.forEach(([change, why], i) => {
    assert.match(results[i].rejected ?? '', why, JSON.stringify([change, results[i]]));
  });
}

test('synthetic promotion rejects missing jobs, foreign proofs, pilot, probes and untrusted checkout', () => {
  verify([
    [{ probe: true }, /Fault-injection/],
    [{ run: { display_title: 'Runtime pilot Codex Usage VSIX ref=main probe=false request=' } }, /pilot/],
    [{ run: { head_repository: { id: 456 } } }, /repository/],
    [{ run: { event: 'push' } }, /qualification event/],
    [{ run: { head_branch: 'other' } }, /qualification event/],
    [{ run: { conclusion: 'cancelled' } }, /not successful/],
    [{ job: 'core', jobData: { conclusion: 'skipped' } }, /required job/],
    [{ marker: 'metadata' }, /unique original-job/],
    [{ artifact: 'payload-core', fields: { expired: true } }, /expired/],
    [{ gate: 'metadata', receipt: { schema: 2 } }, /digest mismatch/],
    [{ env: { GITHUB_ACTIONS: 'false' },
      publisherTree: { 'extensions/vscode/scripts/cliEntrypoints.js': foreign } }, /closure differs/],
  ]);
});

test('synthetic promotion rejects the wrong tag, publisher, ancestry, attempt or changed upload', () => {
  verify([
    [{ publication: { head_sha: foreign } }, /dispatch differs/],
    [{ publication: { event: 'push' } }, /Untrusted promotion/],
    [{ publication: { run_attempt: 2 } }, /dispatch differs/],
    [{ ref: 'refs/heads/main' }, /dispatch differs/],
    [{ responses: { '/git/ref/tags/': { object: { type: 'commit', sha: foreign } } } }, /does not peel/],
    [{ responses: { '/compare/': { merge_base_commit: { sha: foreign }, status: 'diverged' } } }, /not contained/],
    [{ env: { GITHUB_SHA: foreign } }, /publisher dispatch/],
    [{ proof: { status: 'qualified-not-published' } }, /Not publication-authorized/],
    [{ proof: { manifest_sha256: '9'.repeat(64) } }, /identity changed/],
    [{ proof: { timing_disposition: 'unknown' } }, /timing policy/],
    [{ proof: { promotion: { publisher_sha: foreign } } }, /Publisher revision/],
    [{ append: win }, /upload file changed/],
    [{ append: mac }, /upload file changed/],
  ]);
});

test('per-target journal acknowledges anchored history only, and never overwrites a competing intent', () => {
  const a = ['prepare', 'a', mac];
  const b = ['prepare', 'b', win];
  const commit = ['anchor', 'a'];
  const second = ['anchor', 'b'];
  const [clean, competing, replay, forged, unbound] = tool('journal',
    [a, commit, b, second, ['verify', 'a', mac], ['verify', 'b', win]],
    [a, b, commit, second],
    [a, commit, commit],
    [a, ['edit', 'a', { tag: 'changed' }], commit],
    [a, commit, ['verify', 'a', win]],
  );
  assert.deepEqual(clean, [mac, win]);
  for (const row of [competing, replay]) assert.match(row.rejected, /head advanced/);
  for (const row of [forged, unbound]) assert.match(row.rejected, /not anchored/);
});
