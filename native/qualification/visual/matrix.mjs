// Browser work is script-disabled and uses only the qualification example's
// synthetic reports. Python independently checks the final identities.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { mkdirSync, readFileSync, renameSync, writeFileSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { pathToFileURL } from 'node:url';
import { createRequire } from 'node:module';
import { chromium, firefox, webkit } from 'playwright-core';

const browsers = { chromium, webkit, firefox };
const version = createRequire(import.meta.url)('playwright-core/package.json').version;
export const widths = [1440, 760, 360];
export const themes = ['day', 'night'];

function keyOf({ engine, scenario, theme, width, ...extras }) {
  const extra = Object.keys(extras).sort().map(name => {
    const v = extras[name];
    return name + '=' + (typeof v === 'boolean' ? (v ? 'True' : 'False') : v);
  });
  return [engine, scenario, theme, width, ...extra].join('/');
}

function save(path, data) {
  writeFileSync(path + '.tmp', JSON.stringify(data) + '\n');
  renameSync(path + '.tmp', path);
}

export class Matrix {
  started = performance.now();
  views = [];
  seen = new Set();

  constructor({ suite, assertions, expected }, binary, output, policy) {
    this.suite = suite;
    this.binary = resolve(binary);
    this.output = resolve(output);
    this.policy = policy;
    this.expected = expected;
    mkdirSync(this.output, { recursive: true });
    this.proof = { schema: suite === 'hover' ? 2 : 1, suite, assertions, status: 'incomplete',
      synthetic_only: true, current: null, completed: [], documents: {},
      environment: { node: process.version, platform: process.platform, playwright: version,
        fixture_sha256: createHash('sha256').update(readFileSync(this.binary)).digest('hex') },
      origin: Object.fromEntries(['GITHUB_REPOSITORY', 'GITHUB_SHA', 'GITHUB_RUN_ID', 'GITHUB_RUN_ATTEMPT',
        'GITHUB_JOB'].map(key => [key, process.env[key] ?? ''])) };
    this.save();
  }

  save() {
    this.proof.wall_seconds = (performance.now() - this.started) / 1000;
    save(join(this.output, 'verification.json'), this.proof);
  }

  render(name = this.suite) {
    const data = execFileSync(this.binary, [name], { encoding: 'utf8', maxBuffer: 160 << 20,
      timeout: 240000, stdio: ['ignore', 'pipe', 'inherit'] });
    return JSON.parse(data);
  }

  finish(performance = {}) {
    assert.equal(this.seen.size, this.expected);
    assert.equal(this.proof.completed.length, this.expected);
    save(join(this.output, 'evidence.json'), { synthetic_only: true, script_disabled: true,
      views: this.views, performance });
    this.proof.status = this.suite === 'hover' ? 'functional-complete' : 'passed';
    this.save();
    console.log(this.suite + ':', this.seen.size, 'views', this.proof.wall_seconds.toFixed(2), 's');
  }

  async check(page, id, fn) {
    const key = keyOf(id);
    assert(!this.seen.has(key), 'duplicate case: ' + key);
    this.seen.add(key);
    this.proof.current = id;
    this.save();
    try {
      assert.notEqual(process.env.CODEX_VISUAL_FAIL_CASE, key, 'Requested synthetic qualification failure');
      const info = await fn();
      this.proof.completed.push(id);
      this.views.push({ ...id, ...info });
      this.proof.current = null;
      this.save();
    } catch (error) {
      this.proof.status = 'failed';
      this.proof.failure = { message: error.message.slice(0, 4000) };
      try {
        if (page) {
          this.proof.failure.dom = await page.evaluate(() => ({
            focus: document.activeElement?.outerHTML?.slice(0, 1000),
            hovered: [...document.querySelectorAll(':hover')].slice(-6).map(e => e.className),
            tooltips: [...document.querySelectorAll('.ub-hover-tooltip')].slice(0, 10).map(e => ({
              rect: e.getBoundingClientRect().toJSON(), visibility: getComputedStyle(e).visibility,
            })),
          }));
          await page.screenshot({ path: join(this.output, 'failure.png'), timeout: 3000 });
        }
      } finally { this.save(); }
      throw new Error(key, { cause: error });
    }
  }

  async engines(run, selected = Object.keys(browsers)) {
    for (const engine of selected) {
      const browser = await browsers[engine].launch();
      try {
        const page = await browser.newPage({ javaScriptEnabled: false,
          serviceWorkers: 'block', offline: engine !== 'webkit', reducedMotion: 'reduce' });
        // WebKit's offline setting also blocks file: navigations.
        await page.route(/^(?!file:)/i, route => route.abort());
        page.setDefaultTimeout(7000);
        await page.setContent('<!doctype html><script>document.documentElement.dataset.ran="1"</script>');
        assert.equal(await page.locator('html').getAttribute('data-ran'), null);
        await run(page, engine);
      } finally { await browser.close(); }
    }
  }

  document(label, html) {
    const digest = createHash('sha256').update(html).digest('hex');
    const file = join(this.output, label + '.html');
    if (Object.hasOwn(this.proof.documents, label)) {
      assert.equal(digest, this.proof.documents[label]);
    } else {
      writeFileSync(file, html);
      this.proof.documents[label] = digest;
    }
    return pathToFileURL(file).href;
  }

  themed(label, raw, theme) {
    const html = raw.replace('data-codex-theme="day"', 'data-codex-theme="' + theme + '"');
    return this.document(label, html);
  }

  async matrix(views, inspect, options = {}) {
    await this.engines(async (page, engine) => {
      for (const view of views) {
        const { scenario } = view;
        for (const theme of (view.theme ? [view.theme] : themes)) {
          const label = scenario + '-' + theme + (view.variant || '');
          const effective = view.effectiveTheme ?? theme;
          const url = this.themed(label, view.html, effective);
          for (const width of (view.widths || widths)) {
            const id = { engine, scenario, theme, width, ...view.extra };
            await this.check(page, id, async () => {
              await page.setViewportSize({ width, height: options.height || 900 });
              await page.goto(url);
              assert.equal(await page.locator('script').count(), 0);
              assert.equal(await page.locator('html').getAttribute('data-codex-theme'), effective);
              return inspect({ page, id, view, label, url });
            });
          }
        }
      }
    }, options.engines);
  }

  async screenshot(locator, id) {
    if (id.engine === 'chromium' && id.width !== 760) {
      await locator.screenshot({ path: join(this.output, keyOf(id).replaceAll('/', '-') + '.png') });
    }
  }
}
