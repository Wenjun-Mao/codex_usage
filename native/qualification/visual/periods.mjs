import assert from 'node:assert/strict';
import { isDeepStrictEqual } from 'node:util';

const panel = page => page.locator('.allowance-history-panel');

export async function open(details) {
  if (!await details.evaluate(e => e.open)) {
    const summary = details.locator(':scope > summary');
    await summary.focus();
    await summary.press('Enter');
  }
  assert(await details.evaluate(e => e.open));
}

async function tableScroll(region, width) {
  assert.equal(await region.getAttribute('tabindex'), '0');
  if (width !== 360) return;
  assert(await region.evaluate(e => e.scrollWidth > e.clientWidth && getComputedStyle(e).overflowX === 'auto'));
  await region.focus();
  assert(await region.evaluate(e => {
    e.scrollLeft = e.scrollWidth;
    return e === document.activeElement && e.scrollLeft > 0;
  }));
}

async function inspectTable(page, count, source, width) {
  const table = page.locator('.allowance-observations');
  assert.equal(await table.count(), 1);
  assert.equal(await table.locator('tbody tr').count(), count);
  assert.equal(await table.getByRole('columnheader', { name: 'Reset credits', exact: true }).count(), 1);
  const head = table.getByRole('columnheader', { name: 'Slot · Source', exact: true });
  assert.match(await head.getAttribute('title'), /collector capture.*concurrent tasks/);
  assert((await table.innerText()).includes(source));
  assert.equal(await table.locator('td[title^="UTC:"]').count(), count);
  if (source === 'Live probe') assert.equal(await table.locator('td[title^="Unix seconds:"]').count(), count);
  assert(await table.locator('th').evaluateAll(es => es.every(e => e.scrollWidth <= e.clientWidth + 1)));
  await tableScroll(page.getByRole('region', { name: 'Quota observations' }), width);
}

async function issuedLink(page, nav, to) {
  assert(nav.actions.some(action => isDeepStrictEqual(action, to)));
  const links = panel(page).locator('a[href^="command:codexUsage.navigateAllowanceHistory?"]');
  const matches = await links.evaluateAll(es => es.map(e =>
    JSON.parse(decodeURIComponent(e.getAttribute('href').split('?')[1]))));
  const i = matches.findIndex(link => isDeepStrictEqual(link, [to]));
  assert(i >= 0, 'unlinked action: ' + JSON.stringify(to.state));
  const link = links.nth(i);
  if (!await link.isVisible()) await open(page.locator('.allowance-uncertain'));
  await link.focus();
  assert(await link.evaluate(e => e === document.activeElement));
}

async function extras(audit, { page, id, label, view }) {
  for (const next of view.variants) {
    await page.goto(audit.themed(label+'-'+next.variant, next.html, id.theme));
    await open(panel(page));
    const table = page.locator('.allowance-reset-periods');
    const rows = table.locator('tbody tr');
    const first = rows.first();
    assert.match(await first.innerText(), /Current/);
    assert.doesNotMatch(await table.innerText(), /Start unknown|End unknown/);
    assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
    if (next.variant === 'reset-economics') {
      assert.equal(await rows.count(), 3);
      assert.match(await first.innerText(), /Next reset/);
      for (const name of ['API-equivalent usage', '100% allowance value (est.)']) {
        assert.equal(await table.getByRole('columnheader', { name, exact: true }).count(), 1);
      }
      for (let i=0; i<3; i++) {
        const cells = await rows.nth(i).locator('td').allTextContents();
        assert.deepEqual(cells.slice(0,3).map(x=>x.replace(/^~/,'')),
          i===2 ? ['$10.00','90%','Not enough data'] : ['$30.00','50%','$53.57']);
      }
      await tableScroll(page.getByRole('region', { name: 'Allowance reset periods' }), id.width);
    } else {
      assert.equal(await rows.count(), 1);
      const meter = { 'official-conflicts': '60%', 'lone-current': '60%', 'uncertain-current': '15%' };
      assert.equal(await first.locator('td').nth(1).textContent(), meter[next.variant]);
      assert.match(await first.innerText(), next.variant === 'lone-current' ? /Nov 01, 02:30/ : /Oct 31, 23:30/);
      if (next.variant === 'official-conflicts') assert.match(await first.innerText(), /Next reset/);
      else assert.doesNotMatch(await first.innerText(), /Next reset/);
    }
    await issuedLink(page, next.nav, next.nav.actions.find(a => a.state.kind === 'periods' && a.state.index === 0));
  }
}

export async function history(audit, ctx) {
  const { page, id, label, view } = ctx;
  await open(panel(page));
  const dense = view.scenario === 'period-history-dense';
  const overview = page.locator('.allowance-reset-row');
  const uncertain = page.locator('.allowance-uncertain');
  if (view.scenario.startsWith('period-history')) {
    assert.equal(await overview.count(), dense ? 12 : 2);
    assert(!await uncertain.evaluate(e => e.open));
    assert.match(await uncertain.innerText(), /Capture diagnostics/);
    assert.equal(await page.locator('.allowance-observations').count(), 0);
    await audit.screenshot(overview.first().locator('xpath=../..'), id);
  }
  let nav = view.nav;
  for (const [index, step] of view.steps.entries()) {
    await issuedLink(page, nav, step.issued);
    nav = step.nav;
    assert.deepEqual(nav.state, step.issued.state);
    await page.goto(audit.themed(label+'-step-'+index, step.html, id.theme));
    await open(panel(page));
    const state = nav.state;
    if (dense) {
      if (state.period_page === 3) assert.equal(await overview.count(), 5);
      if (state.uncertain_page === 3) assert.equal(await uncertain.locator('ol > li').count(), 5);
      if (state.kind === 'periods') await inspectTable(page, 2, 'Live probe', id.width);
      if (state.kind === 'uncertain') await inspectTable(page, 2, 'Task snapshot', id.width);
    } else if (state.kind === 'cross') {
      const fit = page.locator('.allowance-fit');
      assert.equal(await fit.count(), 1);
      await open(fit);
    } else if (view.scenario === 'qualified') {
      await inspectTable(page, 7, 'Live probe', id.width);
    } else {
      const n = state.index === 0 ? 1 : state.capture_page === 1 ? 25 : 100;
      await inspectTable(page, n, 'Live probe', id.width);
      const times = await page.locator('.allowance-observations tbody td:first-child').allTextContents();
      if (state.index === 0) assert.match(times[0], /EST/);
      else if (state.capture_order === 'oldest') {
        assert.equal(times[0], '2026-10-31 23:30:00 EDT');
        assert.deepEqual(times,[...times].sort());
      } else if (!state.capture_page) {
        assert(times[0].includes('EST') && times.at(-1).includes('EDT'));
      }
    }
    assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
  }
  if (view.variants) await extras(audit,ctx);
  return { steps: view.steps.length, variants: view.variants?.length ?? 0 };
}
