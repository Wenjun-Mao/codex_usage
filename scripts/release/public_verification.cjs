/* Observe both official packages without upload credentials or writing upload intents. */
const assert = require('node:assert/strict');
const fs = require('node:fs/promises');
const path = require('node:path');
const { setTimeout: delay } = require('node:timers/promises');
const { targets, digest, targetEntry } = require('./marketplace.cjs');

const iso = time => new Date(time).toISOString();

async function verifyDownloads({ directory, qualified, catalog, fetcher, now = Date.now, wait = delay }) {
  const { version } = qualified.source;
  const start = now();
  const deadline = start + 30 * 60 * 1000;
  let current;
  let catalogRequests = 0;
  while (true) {
    catalogRequests++;
    current = await catalog();
    await fs.writeFile(path.join(directory, 'catalog.json'), JSON.stringify(current, null, 2) + '\n');
    const ready = targets.every(target => current.versions.some(row => row.version === version &&
      row.targetPlatform === target && (row.flags & 1)));
    if (ready) break;
    console.log('Awaiting validated official entries; no re-upload');
    await wait(Math.min(30000, Math.max(0, deadline - now())));
    assert(now() < deadline, 'Marketplace validation still pending; do not re-upload');
  }
  const catalogReadyAt = iso(now());

  // Fetch against one validated catalog snapshot. Do not save either file until both match.
  const settled = await Promise.allSettled(targets.map(async target => {
    const entry = await targetEntry(current, version, target, fetcher);
    assert(entry, 'Missing public ' + target);
    const expected = qualified.manifest.packages[target];
    assert.equal(entry.sha256, expected.sha256, 'Public/qualified mismatch ' + target);
    assert.equal(entry.bytes, expected.bytes, 'Public/qualified size mismatch ' + target);
    const local = await fs.readFile(path.join(directory, 'codex-usage-companion-' + target + '.vsix'));
    assert.equal(entry.sha256, digest(local), 'Local/qualified mismatch ' + target);
    return entry;
  }));
  const failure = settled.find(result => result.status === 'rejected');
  if (failure) throw failure.reason;
  const results = [];
  for (const { value: { contents, ...metadata } } of settled) {
    await fs.writeFile(path.join(directory, 'official-' + metadata.target + '.vsix'), contents);
    results.push({ ...metadata, qualifiedArtifactEqual: true, catalogHashEqual: true });
    console.log(metadata.target + ': public = qualified package = catalog hash');
  }
  const verifiedAt = iso(now());
  const timing = { schema: 1, version, catalogStartedAt: iso(start), catalogReadyAt,
    downloadsCompletedAt: verifiedAt, catalogRequests };
  try {
    await fs.writeFile(path.join(directory, 'verification-timing.json'), JSON.stringify(timing, null, 2) + '\n');
  } catch {
    console.warn('Optional public verification timing unavailable');
  }
  return { verifiedAt, targets: results };
}

module.exports = { verifyDownloads };
