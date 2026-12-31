import assert from 'node:assert/strict';
import { setTimeout as delay } from 'node:timers/promises';

export const suite = 'hover';
export const expected = 72;
export const assertions = [
  "script-disabled",
  "compact-time-labels",
  "empty-native-title",
  "readable-values",
  "issued-links",
  "tooltip-containment",
  "hover-hide-250ms-or-bound-deferral",
  "keyboard-focus-250ms-or-bound-deferral",
  "tab-order",
  "account-hit-test"
];

const hidden = { visible: false, hidden: true, active: false, focusVisible: false, hover: false };
const shown = { ...hidden, visible: true, hidden: false };
const expectedState = {
  hover: { ...shown, hover: true },
  hide: hidden,
  keyboard: { ...shown, active: true, focusVisible: true },
};

function tooltipState(handle) {
  return handle.evaluate(tip => {
    const target = tip.previousElementSibling;
    const style = getComputedStyle(tip);
    const rect = tip.getBoundingClientRect();
    return {
      visible: style.visibility === 'visible' && style.opacity === '1' && rect.width > 0 && rect.height > 0,
      hidden: style.visibility === 'hidden' && style.opacity === '0',
      active: target === document.activeElement,
      focusVisible: target.matches(':focus-visible'), hover: target.matches(':hover'),
    };
  });
}

async function prepare(page, hit, tip) {
  assert.equal(await hit.getAttribute('title'), '');
  await hit.hover({ position: { x: 2, y: 2 }, trial: true, timeout: 1000 });
  // Trial hover can itself prime the tooltip.
  await page.mouse.move(0, 0);
  await page.evaluate(() => document.activeElement.blur());
  assert.deepEqual(await tooltipState(tip), hidden);
  const box = await hit.boundingBox();
  assert(box && box.width > 2 && box.height > 2);
  const point = { x: box.x + 2, y: box.y + 2 };
  assert(await hit.evaluate((e,p) => e.contains(document.elementFromPoint(p.x, p.y)), point));
  return point;
}

async function measure(record, handle, phase, input, previous) {
  const limit = record.disposition === 'passed' ? 250 : 2000;
  const baseline = previous ?? await tooltipState(handle);
  assert.deepEqual(baseline, phase === 'hide' ? expectedState.hover : hidden);
  const start = performance.now();
  await input();
  for (;;) {
    assert(performance.now() - start < limit, phase + ' input timeout');
    const matched = await tooltipState(handle);
    const ms = performance.now() - start;
    assert(ms < limit, phase + ' observation timeout: ' + JSON.stringify(matched));
    if (Object.entries(expectedState[phase]).every(([k,v]) => matched[k] === v)) {
      const row = { ...record, phase, seconds: ms / 1000, baseline, matched };
      return row;
    }
    await delay(10);
  }
}

async function checkTip(tip, scenario) {
  const text = await tip.innerText();
  assert.doesNotMatch(text, /74\.197783|e\+/);
  assert(text.includes(scenario === 'tokens' ? '139.03 M tokens' : '$74.20'), text);
  assert(await tip.evaluate(e => {
    const b = e.getBoundingClientRect(), p = e.closest('.ub-scroll').getBoundingClientRect();
    return b.left >= p.left - 1 && b.right <= p.right + 1 && e.scrollWidth <= e.clientWidth + 1 &&
      [...e.querySelectorAll('.ub-hover-row')].every(row => {
        const name = row.children[1], value = row.querySelector('strong');
        const n = name.getBoundingClientRect(), v = value.getBoundingClientRect();
        return n.height <= parseFloat(getComputedStyle(name).lineHeight) + 1 &&
          v.width >= value.scrollWidth - 1 && v.bottom <= innerHeight && v.bottom <= b.bottom + 1;
      });
  }), text);
}

export async function run(audit) {
  assert(['strict', 'deferred-known-latency', 'hosted-webkit-observed'].includes(audit.policy));
  const rows = audit.proof.observations = [];
  audit.proof.observation_contract = audit.policy === 'hosted-webkit-observed' ? 3 : 2;
  await audit.matrix(audit.render().views, async ({ page, view, id }) => {
    const disposition = id.engine === 'webkit' && audit.policy !== 'strict' ? audit.policy : 'passed';
    assert.equal(await page.locator('.usage-breakdown svg rect title').count(), 0);
    assert(await page.locator('.ub-time-axis .ub-tick br').count() <= 5);
    const chart = page.locator('.usage-breakdown');
    await chart.evaluate(e => e.scrollIntoView({ block: 'center' }));
    const targets = chart.locator('.ub-hover-target');
    assert.equal(await targets.count(), view.details.length);
    const links = await targets.evaluateAll(es => es.map(e => e.getAttribute('href')));
    for (const [i, href] of links.entries()) {
      assert.match(href, /^command:codexUsage\.navigateBreakdown\?/);
      const action = view.actions.find(a => a.state.detail === view.details[i]);
      assert(action);
      assert.deepEqual(JSON.parse(decodeURIComponent(href.split('?')[1])), [action]);
    }
    if (id.scenario === 'dst') {
      const times = await chart.locator('.ub-hover-time').allTextContents();
      assert.match(times[1], /01:00:00 -0400/);
      assert.match(times[2], /01:00:00 -0500/);
    }
    const durations = [];
    const n = view.details.length;
    for (const [target, index] of [0, Math.floor(n / 2), n - 1].entries()) {
      const record = { case: id, target, disposition };
      await page.evaluate(() => document.activeElement.blur());
      const hit = targets.nth(index).locator('.ub-hover-hit');
      const tip = await chart.locator('.ub-hover-bucket').nth(index).locator('.ub-hover-tooltip').elementHandle();
      assert(tip);
      const p = await prepare(page, hit, tip);
      const hover = await measure(record, tip, 'hover', () => page.mouse.move(p.x, p.y));
      rows.push(hover);
      durations.push(hover.seconds);
      await checkTip(tip, id.scenario);
      rows.push(await measure(record, tip, 'hide', () => page.mouse.move(0, 0), hover.matched));
      const origin = index === 0 ? chart.locator('.ub-meter-legend span[tabindex="0"]') : targets.nth(index-1);
      await origin.focus();
      assert(await origin.evaluate(e => e === document.activeElement));
      rows.push(await measure(record, tip, 'keyboard', () => page.keyboard.press('Tab')));
      if (index + 1 < n) {
        await page.keyboard.press('Tab');
        assert(await targets.nth(index+1).evaluate(e => e === document.activeElement));
      }
      await tip.dispose();
    }
    const points = chart.locator('.ub-account-point');
    assert.equal(await points.count(), 2);
    assert(await points.evaluateAll(es => es.every(e => {
      const r = e.getBoundingClientRect();
      return document.elementFromPoint(r.x + r.width/2, r.y + r.height/2) === e;
    })));
    assert(await chart.locator('.ub-time-axis').evaluate(e =>
      [...e.querySelectorAll('.ub-tick>span')].every(t => t.querySelectorAll('br').length <= 1)));
    assert.equal((await chart.locator('.ub-time-context').innerText()).split('America/Toronto').length, 2);
    await audit.screenshot(chart, id);
    return { hover_seconds: durations, timing_disposition: disposition,
      tooltip_contained: true, account_hit_preserved: true };
  });
  assert.equal(rows.length, 648);
  audit.finish();
}
