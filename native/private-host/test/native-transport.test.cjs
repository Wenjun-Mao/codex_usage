'use strict';

const assert = require('node:assert/strict');
const fs = require('node:fs/promises');
const path = require('node:path');
const test = require('node:test');
const { host, scratch, unix } = require('./host-fixture.cjs');
const { exportCommand } = require('../native-transport.cjs');

const first = '0123456789abcdef'.repeat(4);
const second = 'ba'.repeat(32);
const peers = ['amber', 'blue-2'];
const ssh = { amber: 'amber.example.invalid', 'blue-2': 'blue.example.invalid' };
const pins = {
  amber: { alias: ssh.amber, platform: 'linux', sha256: first },
  'blue-2': { alias: ssh['blue-2'], platform: 'windows', sha256: second },
};

for (const platform of ['windows', 'linux']) {
  test(platform + ' only interpolates an exact lowercase SHA-256 string', () => {
    for (const invalid of [
      undefined, null, 1, [first], { toString: () => first }, '', first.slice(1), first + '0',
      first.toUpperCase(), first + '\n', first + '\r\n', first + '\0', 'g' + first.slice(1),
      first.slice(0, 60) + "'; #", first.slice(0, 60) + '$(:)',
    ]) {
      assert.throws(() => exportCommand(platform, invalid), /Invalid private export/);
    }
  });
}

test('Linux checks ownership, links and hash before executing the same descriptor', () => {
  const command = exportCommand('linux', first);
  assert.ok(command.startsWith("/bin/sh -c 'set -eu\nexport PATH=/usr/bin:/bin\n"));
  assert.ok(command.includes('dir="$base/export-' + first + '"'));
  assert.ok(command.includes('exe="$dir/codex-usage-export"'));
  assert.ok(command.includes('test ! -L "$p" && test "$(stat -c %u:%a "$p")" = "$uid:700"'));
  assert.ok(command.includes('test "$(realpath -e "$exe")" = "$exe"'));
  assert.ok(command.endsWith([
    'test -f "$exe"',
    'exec 3<"$exe"',
    'test "$(stat -Lc %u:%a:%h /proc/self/fd/3)" = "$uid:700:1"',
    'test "$(sha256sum </proc/self/fd/3 | cut -d " " -f1)" = "' + first + '"',
    'ulimit -c 0',
    "exec /proc/self/fd/3 export --saved --gzip'",
  ].join('\n')));
  assert.equal(command.replaceAll(first, second), exportCommand('linux', second));
});

function powershell(sha) {
  const command = exportCommand('windows', sha);
  assert.ok(command.length < 7900);
  const prefix = 'powershell.exe -NoLogo -NoProfile -NonInteractive -EncodedCommand ';
  assert.ok(command.startsWith(prefix));
  const payload = command.slice(prefix.length);
  const bytes = Buffer.from(payload, 'base64');
  assert.equal(bytes.toString('base64'), payload);
  return bytes.toString('utf16le');
}

test('Windows checks ACLs and hash, holds the read lock and streams binary stdout', () => {
  const script = powershell(first);
  assert.equal(script.replaceAll(first, second), powershell(second));
  let offset = 0;
  for (const part of [
    "$ErrorActionPreference='Stop'",
    "$dir=Join-Path $base 'export-" + first + "'",
    "$exe=Join-Path $dir 'codex-usage-export.exe'",
    'foreach ($p in $base,$dir,$exe)', '::ReparsePoint', 'Get-Acl -LiteralPath $p',
    '$a.GetOwner(', '$a.GetAccessRules(', '$r.IdentityReference.Value -notin $allowed',
    "$f=[IO.File]::Open($exe,'Open','Read','Read')",
    '[Security.Cryptography.SHA256]::Create().ComputeHash($f)',
    "if ($hash -ne '" + first + "') {exit 73}",
    '$s.UseShellExecute=$false', '$s.FileName=$exe', "$s.Arguments='export --saved --gzip'",
    '$s.RedirectStandardOutput=$true', '$proc.Start()',
    '$proc.StandardOutput.BaseStream.CopyTo([Console]::OpenStandardOutput())',
    '$proc.WaitForExit()', 'exit $proc.ExitCode', 'finally { $f.Dispose() }',
  ]) {
    const index = script.indexOf(part, offset);
    assert.ok(index >= offset, 'missing or out of order: ' + part);
    offset = index + part.length;
  }
});

test('platform selection is closed', () => {
  for (const other of ['Linux', 'win32', 'darwin', 'linux\n', ['linux'], null]) {
    assert.throws(() => exportCommand(other, first), /Unsupported export target/);
  }
});

async function setup(t, respond) {
  const root = await scratch(t);
  const marker = path.join(root, 'transport.json');
  await fs.writeFile(marker, JSON.stringify(pins), { mode: 0o600 });
  const { transport, calls } = host(t, 'native-transport', respond);
  // Supply synthetic ambient values only, without changing the OS environment.
  const previous = process.env;
  process.env = {
    HOME: root, SSH_AUTH_SOCK: path.join(root, 'mock.sock'),
    SSH_ASKPASS: 'must-not-inherit', PATH: 'must-not-inherit', NODE_OPTIONS: 'must-not-inherit',
  };
  t.after(() => { process.env = previous; });
  return { root, marker, transport, calls };
}

test('each pinned peer uses the fixed noninteractive SSH argv, env and bounds', unix, async t => {
  const bytes = Buffer.from([0x1f, 0x8b, 0, 0xff, 0x80, 0x0a]);
  const { root, calls, transport } = await setup(t, () => ({ stdout: bytes }));
  const sources = { ssh: { ...ssh } };
  const reader = await transport(root, sources, peers);
  sources.ssh.amber = 'changed.example.invalid';
  assert.throws(() => reader.read('../amber'));
  assert.throws(() => reader.read('toString'));
  assert.equal(calls.length, 0);
  for (const peer of peers) {
    assert.deepEqual(await reader.read(peer), bytes);
    const { file, args, options, body } = calls.at(-1);
    const { alias, platform, sha256 } = pins[peer];
    assert.equal(file, '/usr/bin/ssh');
    assert.deepEqual(args, [
      '-T', '-a', '-x', '-oBatchMode=yes', '-oStrictHostKeyChecking=yes',
      '-oUpdateHostKeys=no', '-oClearAllForwardings=yes', '-oControlMaster=no',
      '-oControlPath=none', '-oPermitLocalCommand=no', '-oConnectTimeout=8',
      '-oConnectionAttempts=1', '-oNumberOfPasswordPrompts=0',
      '-oServerAliveInterval=5', '-oServerAliveCountMax=2', alias, exportCommand(platform, sha256),
    ]);
    assert.deepEqual(options, {
      cwd: root, timeout: 90000, killSignal: 'SIGKILL', maxBuffer: 48 * 1024 * 1024,
      encoding: 'buffer',
      env: { HOME: root, PATH: '/usr/bin:/bin', SSH_ASKPASS_REQUIRE: 'never',
        SSH_AUTH_SOCK: path.join(root, 'mock.sock') },
    });
    assert.equal(body, undefined);
  }
  reader.stop();
  assert.deepEqual(calls.map(call => call.kills), [[], []]);
});

test('missing, extra, mismatched, unsafe or unpinned targets never launch', unix, async t => {
  const { root, marker, transport, calls } = await setup(t);
  for (const sources of [
    {}, { ssh, fixture: root }, { ssh: { amber: ssh.amber } }, { ssh: { ...ssh, red: 'red' } },
    { ssh: { ...ssh, amber: 'wrong.example.invalid' } },
  ]) await assert.rejects(transport(root, sources, peers));

  for (const bad of [
    { amber: pins.amber }, { ...pins, extra: pins.amber },
    { ...pins, amber: { ...pins.amber, platform: 'other' } },
    { ...pins, amber: { ...pins.amber, sha256: first + '\n' } },
  ]) {
    await fs.writeFile(marker, JSON.stringify(bad));
    await assert.rejects(transport(root, { ssh }, peers));
  }
  for (const alias of [
    ssh['blue-2'], '-oProxyCommand=x', 'a\n', 'a@host', 'a b', 'a;:', 'a'.repeat(129), ['a'],
  ]) {
    await fs.writeFile(marker, JSON.stringify({ ...pins, amber: { ...pins.amber, alias } }));
    await assert.rejects(transport(root, { ssh: { ...ssh, amber: alias } }, peers));
  }
  const json = JSON.stringify(pins);
  await fs.writeFile(marker, json.padEnd(4097));
  await assert.rejects(transport(root, { ssh }, peers));
  await fs.writeFile(marker, json);
  await fs.chmod(marker, 0o644);
  await assert.rejects(transport(root, { ssh }, peers));
  assert.equal(calls.length, 0);
});

test('SSH errors are redacted; stop kills only outstanding reads and blocks new ones', unix, async t => {
  let fail = true;
  const { root, transport, calls } = await setup(t, () => fail
    ? { error: { code: 255, message: 'synthetic detail' }, stdout: Buffer.from('partial') } : null);
  const reader = await transport(root, { ssh }, peers);
  await assert.rejects(reader.read('amber'), { processCode: 255, message: 'Export failed' });
  fail = false;
  const pending = peers.map(peer => assert.rejects(reader.read(peer),
    { processCode: 'SIGKILL', message: 'Export failed' }));
  calls.at(-1).stdin.emit('error', new Error('simulated broken pipe'));
  reader.stop();
  await Promise.all(pending);
  reader.stop();
  assert.deepEqual(calls.map(call => call.kills), [[], ['SIGKILL'], ['SIGKILL']]);
  assert.throws(() => reader.read('amber'));
  assert.equal(calls.length, 3);
});
