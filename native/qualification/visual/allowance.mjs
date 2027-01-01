import assert from 'node:assert/strict';
import { variants, checkMeter, meterValue } from './meter.mjs';
import { history, open } from './periods.mjs';

export const suite = 'allowance';
export const expected = 252;
export const assertions = [
  "script-disabled",
  "content-states",
  "layout",
  "keyboard-details",
  "native-meter-semantics",
  "theme-contrast",
  "painted-meter-pixels",
  "period-history-local-dst",
  "uncertain-capture-provenance",
  "cross-boundary-fit-details",
  "bounded-capture-tables",
  "period-keyboard-disclosures",
  "period-theme-layout",
  "period-current-anchor",
  "official-display-continuity",
  "all-history-issued-navigation"
];

async function creditBalance(section, scenario) {
  const credit = section.locator('.allowance-credit-balance');
  if (['credits-missing','unavailable'].includes(scenario)) {
    assert.equal(await credit.count(), 0);
    return;
  }
  assert(await credit.isVisible());
  assert(await credit.getAttribute('title'));
  const stale = ['credits-stale','stale'].includes(scenario);
  assert.equal(await credit.innerText(), scenario === 'credits-unlimited' ? 'Unlimited credits' :
    '40,630.74 credits' + (stale ? ' · last known' : ''));
}

async function bucket(section, scenario) {
  const n = scenario === 'unavailable' ? 0 : scenario === 'multi-bucket' ? 2 : 1;
  const meters = section.getByRole('meter');
  assert.equal(await meters.count(), n);
  const paces = section.locator('.allowance-pace');
  assert.equal(await paces.count(), 3*n);
  const readings = section.locator('.allowance-observation');
  assert.equal(await readings.count(), n);
  if (!n) {
    assert.match(await section.innerText(), /No current quota reading is available/);
    return;
  }
  const role = scenario === 'partial' ? 'Partially refreshed reading' : scenario === 'stale' ?
    'Last known reading' : 'Current reading';
  for (let i=0;i<n;i++) {
    const used = i === 1 ? 64 : scenario === 'previous-window' ? 5 : 20;
    const meter = meters.nth(i);
    await meterValue(meter, used);
    assert.equal(await meter.getAttribute('aria-label'), i ? 'review · 5 hours percentage remaining' :
      'codex · 7 days percentage remaining');
    assert.equal(await section.locator('.allowance-bucket-usage').nth(i).innerText(),
      used+'% used · '+(100-used)+'% remaining');
    assert.equal(await meter.getAttribute('aria-describedby'), await readings.nth(i).getAttribute('id'));
    assert((await readings.nth(i).innerText()).startsWith(role));
  }
  assert(await paces.evaluateAll(es => es.every(e => e.scrollWidth <= e.clientWidth+1)));
  assert.match(await section.locator('.allowance-bucket-reset').first().innerText(), /EDT \(UTC−04:00\)/);
  if (scenario === 'stale') assert.match(await paces.first().innerText(), /Forecast awaiting fresh capture/);
  if (scenario === 'qualified') {
    assert.match(await paces.first().innerText(), /Recent · 1h \(estimated\): Estimated to run out/);
    const time = paces.first().locator('time');
    assert(await time.getAttribute('datetime'));
    assert.match(await time.getAttribute('title'), /UTC-04:00/);
    assert.match(await paces.nth(1).innerText(), /21% would remain at reset/);
    assert.match(await paces.nth(2).innerText(), /Cycle average · 1d 8h \(estimated\): About 25% would remain at reset/);
  }
}

async function disclosures(page, section, scenario) {
  const panel = section.locator('.allowance-history-panel');
  const summary = panel.locator(':scope > summary');
  await summary.focus();
  // The history summary can be the first focusable element in Firefox.
  await page.keyboard.press('Tab');
  assert(await summary.evaluate(e => document.activeElement !== e));
  await page.keyboard.press('Shift+Tab');
  assert(await summary.evaluate(e => {
    const css=getComputedStyle(e);
    return document.activeElement === e && e.matches(':focus-visible') &&
      css.outlineStyle === 'solid' && css.outlineWidth === '2px';
  }), 'keyboard history focus');
  await open(panel);
  const credit = section.locator('.allowance-credit-observations');
  if (['credits-missing','unavailable'].includes(scenario)) {
    assert.equal(await credit.count(), 0);
  } else {
    const toggle = panel.locator('summary').filter({hasText: 'Credit balance captures'});
    assert(await toggle.isVisible() && !await credit.isVisible());
    await toggle.press('Enter');
    assert(await credit.isVisible());
    if (scenario === 'qualified') {
      assert.equal(await credit.locator('tbody tr').count(), 2);
      assert.match(await credit.innerText(), /Decrease: 125.25/);
    }
  }
  assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
  return panel.evaluate(e => getComputedStyle(e).color);
}

async function summary(page, scenario) {
  const section = page.locator('.plan-allowance');
  assert(await section.getByRole('heading', {name:'Plan Allowance',exact:true}).isVisible());
  await creditBalance(section,scenario);
  const cost = section.locator('.allowance-economic');
  assert.equal(await cost.count(), 1);
  const missing = ['insufficient','multi-bucket'].includes(scenario);
  const prior = scenario === 'previous-window';
  assert.equal(await cost.locator('h3').innerText(), prior ? 'Previous window' :
    missing ? 'Latest window' : 'Current · provisional');
  assert.equal(await cost.locator('.allowance-value').innerText(),
    prior ? '$1,260.00' : missing ? 'Insufficient data' : '$1,000.00');
  if (prior) {
    // Sep 30 00:00–20:00 UTC spans Sep 29 20:00 to Sep 30 16:00 in Toronto.
    assert.match(await cost.innerText(), /Observed 2026-09-29–2026-09-30/);
    assert.doesNotMatch(await cost.innerText(), /2026-10-02/);
  } else if (scenario === 'insufficient') {
    assert.match(await cost.innerText(), /Observed 2026-10-02(?!–)/);
  } else if (scenario === 'qualified') {
    assert.match(await cost.innerText(), /Observed 2026-09-30–2026-10-02/);
  }
  assert(await section.locator('.allowance-heading,.allowance-bucket-summary').evaluateAll(es =>
    es.every(e => {
      const rects = [...e.children].map(c => c.getBoundingClientRect());
      return e.scrollWidth <= e.clientWidth + 1 && rects.every((a,i) => rects.slice(i+1).every(b =>
        a.right <= b.left+1 || b.right <= a.left+1 || a.bottom <= b.top+1 || b.bottom <= a.top+1));
    })), 'overlap');
  await bucket(section,scenario);
  return disclosures(page,section,scenario);
}

export async function run(audit) {
  const colors = new Map();
  await audit.matrix(audit.render().views.flatMap(variants), async ctx => {
    const { id, page } = ctx;
    if (id.scenario === 'meter') return checkMeter(page,id.used);
    if (id.scenario.startsWith('period-history')) return history(audit,ctx);
    const color = await summary(page,id.scenario);
    const key = [id.scenario,id.width,id.engine].join('/');
    if (id.theme === 'day') colors.set(key,color);
    else assert.notEqual(colors.get(key),color);
    if (id.scenario === 'qualified') return history(audit,ctx);
    return { color };
  });
  audit.finish();
}
