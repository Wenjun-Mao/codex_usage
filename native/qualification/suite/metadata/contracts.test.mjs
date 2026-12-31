import assert from 'node:assert/strict';
import { test } from 'node:test';
import { parse } from 'yaml';
import { json, read, tool } from '../tools.mjs';

const pkg = json('extensions/vscode/package.json');
const workflow = name => parse(read('.github/workflows/' + name + '.yml'));
const build = workflow('package-vsix');
const publish = workflow('promote-vsix');
const runtime = workflow('qualification-runtime');
const run = job => job.steps.map(step => step.run ?? '').join('\n');
const targets = [
  { target: 'darwin-arm64', os: 'macos-26', script: 'package:vsix:mac' },
  { target: 'win32-x64', os: 'windows-2025', script: 'package:vsix:win' },
];

test('extension, lockfiles, native crates and legacy package carry one version', () => {
  const data = tool('versions');
  const lock = json('extensions/vscode/package-lock.json');
  assert.match(pkg.version, /^\d+\.\d+\.\d+$/);
  assert.equal(data.project.name, 'codex-usage');
  assert.equal(data.project.scripts, undefined);
  assert.equal(pkg.preview, undefined);
  assert.equal(data.packages.includes('pytest'), false);
  assert.equal(data.crates['codex-usage-native'], pkg.version);
  assert.deepEqual(data.tools, [pkg.version]);
  assert.deepEqual(data.legacy, [pkg.version]);
  assert.deepEqual(new Set([data.project.version, data.native, ...Object.values(data.crates),
    lock.version, lock.packages[''].version]), new Set([pkg.version]));
});

test('both changelogs retain every historical release date and exactly one Unreleased', () => {
  const { dates, extension } = json('native/qualification/suite/metadata/releases.json');
  for (const [file, versions] of [['CHANGELOG.md', Object.keys(dates)], ['extensions/vscode/CHANGELOG.md', extension]]) {
    const headings = read(file).split(/\r?\n/).filter(row => row.startsWith('## ') && row !== '## Notes')
      .map(row => row.replace(/( - \d{4}-\d{2}-\d{2}) - .+$/, '$1'));
    assert.equal(versions[0], pkg.version);
    assert.equal(new Set(versions).size, versions.length);
    assert.deepEqual(headings, ['## Unreleased', ...versions.map(v => '## ' + v + ' - ' + dates[v])]);
  }
});

test('manual main-only proof workflow has no publishing credentials or write jobs', () => {
  for (const config of [build, runtime]) {
    assert.deepEqual(Object.keys(config.on), ['workflow_dispatch']);
    assert.equal(config.permissions.contents, 'read');
    assert.doesNotMatch(JSON.stringify(config), /"write"|VSCE_PAT|vsce publish|actions\/cache|actions\/download-artifact/);
  }
  const metadata = run(build.jobs.metadata);
  assert.match(metadata, /test "\$GITHUB_EVENT_NAME" = workflow_dispatch/);
  assert.match(metadata, /test "\$GITHUB_REF" = refs\/heads\/main/);
  assert.match(metadata, /validate-request "\$REQUEST_ID"/);
  assert.match(metadata, /qualify_checks.py metadata --output output\/qualification\/metadata/);
  assert.deepEqual(Object.keys(build.jobs).sort(), ['core', 'hosted', 'metadata', 'native', 'package', 'visual']);
  for (const lane of ['core', 'package', 'visual']) assert.equal(build.jobs[lane].needs, 'metadata');
  assert.deepEqual(build.jobs.hosted.needs, ['metadata', 'core', 'package', 'visual']);
  assert.equal(build.jobs.native.needs, 'hosted');
});

test('pinned qualification runtime is separately produced and the pilot cannot fall through', () => {
  assert.equal(build.on.workflow_dispatch.inputs.runtime_pilot.default, false);
  const core = build.jobs.core;
  const pins = core.steps.map(s => s.env?.CODEX_USAGE_RUNTIME_ARTIFACT_PIN).filter(Boolean);
  assert.equal(pins.length, 1);
  assert.match(pins[0], /vars\[inputs.runtime_pilot && 'QUALIFICATION_RUNTIME_PILOT_LINUX' \|\| 'QUALIFICATION_RUNTIME_LINUX'\]/);
  assert.match(run(core), /uv sync --locked/);
  assert.match(run(core), /qualify_checks.py core --output output\/qualification\/core/);
  assert.doesNotMatch(JSON.stringify(build.jobs.package), /ARTIFACT_PIN|runtime-preparation.json/);
  const source = read('.github/workflows/qualification-runtime.yml');
  assert.match(source, /github.ref == 'refs\/heads\/main'/);
  assert.match(source, /persist-credentials: false/);
  assert.match(source, /qualification_runtime.py produce/);
  assert.match(source, /artifact-digest/);
  assert.doesNotMatch(source, /overwrite:/);
});

test('both targets build the tested native collector and require archive and host verification', () => {
  const job = build.jobs.package;
  assert.deepEqual(job.strategy.matrix.include, targets);
  assert.equal(job.strategy['fail-fast'], false);
  assert.equal(pkg.displayName, 'Codex Usage Companion');
  const commands = new Map(pkg.contributes.commands.map(c => [c.command, c.title]));
  assert.equal(commands.get('codexUsage.captureNow'), 'Codex Usage: Capture Usage');
  assert.equal(commands.get('codexUsage.refreshDashboard'), 'Codex Usage: Reload Current View');
  for (const { target, script } of targets) {
    assert.ok(pkg.scripts[script].endsWith('package-vsix.js ' + target));
    assert.match(pkg.scripts[script], /^npm run build:agent:(mac|win) && /);
  }
  const tasks = run(job);
  assert.match(tasks, /rustup toolchain install[^]*qualify_rust\.py[^]*npm run "\$PACKAGE_SCRIPT"[^]*verify-vsix-archive\.py[^]*accept_disposable_handoff/);
  assert.match(tasks, /codex-usage-companion-\$TARGET\.vsix/);
  const reports = job.steps.filter(step => step.run?.includes('report/audit.mjs --packaged'));
  assert.equal(reports.length, 1);
  assert.equal(reports[0].if, undefined, 'Both platforms must qualify their own collector reports');
  assert.match(tasks, /desktop\/run\.py --hosted/);
  assert.deepEqual(job.steps.filter(s => s.run?.match(/qualify_rust\.py|npm run "\$PACKAGE_SCRIPT"/))
    .map(s => s.env.RUSTUP_TOOLCHAIN), ['1.98.0', '1.98.0']);
  assert.match(run(build.jobs.native), /fetch-native[^]*download_native_host[^]*check_usage_breakdown_webview/);
});

test('the browser matrix exercises all engines before the freeze', () => {
  const job = build.jobs.visual;
  assert.deepEqual(job.strategy.matrix.suite, ['screenshots-allowance', 'speed', 'breakdown', 'overlay', 'hover']);
  assert.equal(job.strategy['fail-fast'], false);
  assert.match(run(job), /install chromium firefox webkit[^]*run_visual_suite\.py/);
  assert.match(run(job), /GITHUB_RUN_ATTEMPT/);
});

test('promotion requires explicit publication, revalidation, history, preflight and separate intents', () => {
  assert.deepEqual(Object.keys(publish.on), ['workflow_dispatch']);
  const inputs = publish.on.workflow_dispatch.inputs;
  assert.ok(inputs.qualification_attempt.required && inputs.qualification_run.required);
  assert.equal(inputs.dry_run.default, true);
  assert.equal(publish.permissions.contents, 'read');
  assert.doesNotMatch(JSON.stringify(publish.jobs.validate), /VSCE_PAT/);
  const job = publish.jobs.publish;
  assert.equal(job.needs, 'validate');
  assert.equal(job.if, 'inputs.dry_run == false');
  assert.equal(job.steps[0].with['persist-credentials'], false);
  assert.match(job.steps[0].with.ref, /needs.validate.outputs.trusted_sha/);
  for (const phase of [publish.jobs.validate, job]) {
    assert.match(run(phase), /validate-publication[^]*--ref "\$GITHUB_REF"[^]*--promotion-run "\$GITHUB_RUN_ID" --promotion-attempt "\$GITHUB_RUN_ATTEMPT"/);
  }
  assert.match(run(job), /validate-publication[^]*publication_intent\.py history[^]*publish_qualified_vsix\.cjs output\/promotion prepare/);
  const writes = job.steps.filter(s => s.env?.VSCE_PAT);
  assert.equal(writes.length, targets.length);
  for (const [i, step] of writes.entries()) {
    const previous = job.steps[job.steps.indexOf(step) - 1];
    assert.equal(previous.uses, './.github/actions/record-publication-intent');
    assert.equal(previous.with.target, targets[i].target);
    assert.equal(previous.if, step.if);
    assert.equal(step.run, 'node scripts/publish_qualified_vsix.cjs output/promotion ' + targets[i].target);
  }
});
