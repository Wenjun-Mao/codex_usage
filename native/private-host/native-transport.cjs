'use strict';

const path = require('node:path');
const { execFile } = require('node:child_process');
const { directory, readPrivate } = require('./native-worker.cjs');
const limit = 48 * 1024 * 1024;
const sshOptions = ['-T', '-a', '-x', '-oBatchMode=yes', '-oStrictHostKeyChecking=yes',
  '-oUpdateHostKeys=no', '-oClearAllForwardings=yes', '-oControlMaster=no',
  '-oControlPath=none', '-oPermitLocalCommand=no', '-oConnectTimeout=8',
  '-oConnectionAttempts=1', '-oNumberOfPasswordPrompts=0',
  '-oServerAliveInterval=5', '-oServerAliveCountMax=2'];

function required(ok) {
  if (!ok) throw new Error('Invalid private export configuration');
}

// Only a verified hex string reaches either fixed command. Keep the checked
// file open through execution, and do not let a shell transcode gzip bytes.
function linux(sha) {
  return `/bin/sh -c 'set -eu
export PATH=/usr/bin:/bin
base="$HOME/.local/share/codex-usage-collector"
dir="$base/export-${sha}"
exe="$dir/codex-usage-export"
uid=$(id -u)
for p in "$base" "$dir"; do
  test -d "$p" && test ! -L "$p" && test "$(stat -c %u:%a "$p")" = "$uid:700" || exit 70
done
test "$(realpath -e "$exe")" = "$exe"
test -f "$exe"
exec 3<"$exe"
test "$(stat -Lc %u:%a:%h /proc/self/fd/3)" = "$uid:700:1"
test "$(sha256sum </proc/self/fd/3 | cut -d " " -f1)" = "${sha}"
ulimit -c 0
exec /proc/self/fd/3 export --saved --gzip'`;
}

function windows(sha) {
  const script = String.raw`$ErrorActionPreference='Stop'
$ProgressPreference='SilentlyContinue'
$me=[Security.Principal.WindowsIdentity]::GetCurrent().User.Value
$allowed=@($me,'S-1-5-18','S-1-5-32-544','S-1-3-0','S-1-3-4')
$base=Join-Path $env:LOCALAPPDATA 'CodexUsageCollector'
$dir=Join-Path $base 'export-${sha}'
$exe=Join-Path $dir 'codex-usage-export.exe'
foreach ($p in $base,$dir,$exe) {
  $it=Get-Item -Force -LiteralPath $p
  if (($it.Attributes -band [IO.FileAttributes]::ReparsePoint) -or ($it.PSIsContainer -ne ($p -ne $exe))) {exit 70}
  $a=Get-Acl -LiteralPath $p
  if($a.GetOwner([Security.Principal.SecurityIdentifier]).Value -notin @($me,'S-1-5-32-544')) {exit 71}
  $rules=$a.GetAccessRules($true,$true,[Security.Principal.SecurityIdentifier])
  if($rules.Count -lt 1){exit 72}
  foreach ($r in $rules) {
    if($r.AccessControlType -ne 'Allow' -or $r.IdentityReference.Value -notin $allowed){exit 72}
  }
}
$f=[IO.File]::Open($exe,'Open','Read','Read')
try {
  $hash=[BitConverter]::ToString([Security.Cryptography.SHA256]::Create().ComputeHash($f)).Replace('-','')
  if ($hash -ne '${sha}') {exit 73}
  $proc=[Diagnostics.Process]::new()
  $s=$proc.StartInfo
  $s.UseShellExecute=$false
  $s.WorkingDirectory=$dir
  $s.FileName=$exe
  $s.Arguments='export --saved --gzip'
  $s.RedirectStandardOutput=$true
  if (!$proc.Start()) {exit 74}
  $proc.StandardOutput.BaseStream.CopyTo([Console]::OpenStandardOutput())
  $proc.WaitForExit()
  exit $proc.ExitCode
} finally { $f.Dispose() }`;
  const command = 'powershell.exe -NoLogo -NoProfile -NonInteractive -EncodedCommand '
    + Buffer.from(script, 'utf16le').toString('base64');
  required(command.length < 7900);
  return command;
}

function exportCommand(platform, sha256) {
  required(typeof sha256 === 'string' && /^[0-9a-f]{64}$/.test(sha256) && sha256.length === 64);
  if (platform === 'linux') return linux(sha256);
  if (platform === 'windows') return windows(sha256);
  throw new Error('Unsupported export target');
}

async function transport(root, sources, names) {
  let stopped = false;
  const children = new Set();
  required(sources && Object.keys(sources).length === 1 && Array.isArray(names) && names.length === 2);
  const peers = [...names];
  required(new Set(peers).size === 2 && peers.every(peer =>
    typeof peer === 'string' && /^[a-z][a-z0-9-]{0,31}$/.test(peer)));
  if (sources.fixture) {
    const dir = sources.fixture;
    await directory(dir);
    return {
      async read(peer) {
        required(!stopped && peers.includes(peer));
        await directory(dir);
        const result = await readPrivate(path.join(dir, peer + '.json.gz'), 0o600, limit);
        await directory(dir);
        required(!stopped);
        return result;
      },
      stop() { stopped = true; },
    };
  }

  await directory(root);
  const pins = JSON.parse(await readPrivate(path.join(root, 'transport.json'), 0o600, 4096));
  required(Object.keys(sources.ssh).length === peers.length && Object.keys(pins).length === peers.length);
  const calls = new Map(peers.map(peer => {
    const { alias, platform, sha256 } = pins[peer];
    required(alias === sources.ssh[peer] && typeof alias === 'string' && /^[a-z0-9][a-z0-9.-]{0,127}$/i.test(alias));
    return [peer, [...sshOptions, alias, exportCommand(platform, sha256)]];
  }));
  required(new Set(Object.values(sources.ssh)).size === peers.length);
  const env = { HOME: process.env.HOME, PATH: '/usr/bin:/bin', SSH_ASKPASS_REQUIRE: 'never',
    SSH_AUTH_SOCK: process.env.SSH_AUTH_SOCK };
  return {
    read(peer) {
      required(!stopped && calls.has(peer));
      return new Promise((resolve, reject) => {
        const child = execFile('/usr/bin/ssh', calls.get(peer), {
          cwd: root, env, timeout: 90000, killSignal: 'SIGKILL', maxBuffer: limit, encoding: 'buffer',
        }, (err, stdout) => {
          children.delete(child);
          if (err) return reject(Object.assign(new Error('Export failed'), { processCode: err.signal || err.code }));
          resolve(stdout);
        });
        children.add(child);
        child.stdin.on('error', () => {});
        child.stdin.end();
      });
    },
    stop() {
      stopped = true;
      for (const child of children) child.kill('SIGKILL');
    },
  };
}

module.exports = { transport, exportCommand, sshOptions, limit };
