const assert = require('node:assert/strict');
const { mkdir, mkdtemp, readFile, readdir, rm, writeFile } = require('node:fs/promises');
const { tmpdir } = require('node:os');
const { join } = require('node:path');
const test = require('node:test');
const { digest, targets } = require('../scripts/release/marketplace.cjs');
const { verifyDownloads } = require('../scripts/release/public_verification.cjs');

async function setup(t) {
  const directory = await mkdtemp(join(tmpdir(), 'public-verification-'));
  t.after(() => rm(directory, { recursive: true, force: true }));
  const version = '2.14.0';
  const packages = {};
  const versions = [];
  for (const target of targets) {
    const data = Buffer.from(target);
    await writeFile(join(directory, 'codex-usage-companion-' + target + '.vsix'), data);
    packages[target] = { sha256: digest(data), bytes: data.length };
    versions.push({ version, targetPlatform: target, flags: 1,
      files: [{ assetType: 'Microsoft.VisualStudio.Services.VSIXPackage',
        source: 'https://example.gallerycdn.vsassets.io/' + target }],
      properties: [{ key: 'Microsoft.VisualStudio.Services.VsixSha256', value: digest(data) }] });
  }
  let time = 0;
  const args = { directory, qualified: { source: { version }, manifest: { packages } },
    now: () => time, wait: async ms => { time += ms; },
    catalog: async () => ({ versions }),
    fetcher: async url => ({ ok: true, arrayBuffer: async () => Buffer.from(url.pathname.slice(1)) }) };
  return { args, versions, packages };
}

test('one pending platform delays both reads; both finish before the verification timestamp', async t => {
  const { args, versions } = await setup(t);
  const requested = [], completed = [];
  let queries = 0;
  args.catalog = async () => {
    versions[1].flags = queries++ ? 1 : 0;
    return { versions };
  };
  const fetcher = args.fetcher;
  args.fetcher = async url => {
    assert.equal(queries, 2);
    const name = url.pathname.slice(1);
    requested.push(name);
    if (name === targets[0]) {
      await new Promise(resolve => setImmediate(resolve));
      assert.deepEqual(requested, targets);
      await args.wait(750);
    }
    completed.push(name);
    return fetcher(url);
  };
  const result = await verifyDownloads(args);
  assert.deepEqual(completed, [...targets].reverse());
  assert.deepEqual(result.targets.map(x => x.target), targets);
  assert.equal(result.verifiedAt, new Date(30750).toISOString());
  const timing = JSON.parse(await readFile(join(args.directory, 'verification-timing.json')));
  assert.deepEqual(Object.keys(result).sort(), ['targets', 'verifiedAt']);
  assert.deepEqual(timing, { schema: 1, version: '2.14.0', catalogStartedAt: new Date(0).toISOString(),
    catalogReadyAt: new Date(30000).toISOString(), downloadsCompletedAt: result.verifiedAt, catalogRequests: 2 });
  for (const target of targets) {
    assert.deepEqual(await readFile(join(args.directory, 'official-' + target + '.vsix')), Buffer.from(target));
  }
});

test('an unwritable timing file does not invalidate the verified downloads', async t => {
  const { args } = await setup(t);
  await mkdir(join(args.directory, 'verification-timing.json'));
  const result = await verifyDownloads(args);
  assert.deepEqual(result.targets.map(row => row.target), targets);
  for (const target of targets) {
    assert.deepEqual(await readFile(join(args.directory, 'official-' + target + '.vsix')), Buffer.from(target));
  }
});

test('drains the sibling transfer before returning failure and persists no partial pair', async t => {
  const { args } = await setup(t);
  let drained = false;
  const fetch = args.fetcher;
  args.fetcher = async url => {
    if (url.pathname.endsWith(targets[0])) throw new Error('unavailable');
    await new Promise(resolve => setImmediate(resolve));
    drained = true;
    return fetch(url);
  };
  await assert.rejects(verifyDownloads(args), /unavailable/);
  assert.equal(drained, true);
  assert.deepEqual((await readdir(args.directory)).filter(name => name.startsWith('official-')), []);
});

for (const fault of ['catalog', 'size', 'hash', 'local', 'duplicate', 'pending', 'transport']) {
  test('public verification never records completion after ' + fault + ' failure', async t => {
    const { args, versions, packages } = await setup(t);
    const target = targets[1];
    const expected = packages[target];
    if (fault === 'catalog') versions[1].properties[0].value = 'b'.repeat(64);
    if (fault === 'size') expected.bytes++;
    if (fault === 'hash') expected.sha256 = 'b'.repeat(64);
    if (fault === 'local') await writeFile(join(args.directory, 'codex-usage-companion-' + target + '.vsix'), 'bad');
    if (fault === 'duplicate') versions.push(versions[1]);
    if (fault === 'transport') args.fetcher = async () => { throw new Error('offline'); };
    let downloads = 0;
    if (fault === 'pending') {
      versions[1].flags = 0;
      args.fetcher = async () => { downloads++; };
      const advance = args.wait;
      args.wait = async () => advance(1800000);
    }
    await assert.rejects(verifyDownloads(args), fault === 'pending' ? /pending; do not re-upload/ : undefined);
    assert.equal(downloads, 0);
    assert.deepEqual((await readdir(args.directory)).filter(name =>
      name.startsWith('official-') || name.startsWith('verification')), []);
  });
}
