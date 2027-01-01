import { overview } from './overview.mjs';
import assert from 'node:assert/strict';
import { comparison } from '../report/seed.mjs';

const expected = comparison.expected;
const number = n => n.toLocaleString('en-US');
const all = (el, selector) => el.locator(selector).allInnerTexts();

async function models(page, unit, legend) {
  assert.deepEqual(legend, expected.model_mix[unit]);
  const mix = page.locator('.model-mix-chart:visible');
  assert.equal(await mix.count(), 1);
  assert.deepEqual(await all(mix, '.breakdown-bar-label'), legend);
  const bars = await mix.locator('.model-mix-fill').evaluateAll(xs => xs.map(x =>
    [x.getAttribute('aria-label'), x.getBoundingClientRect().width, x.parentElement.getBoundingClientRect().width]));
  assert.equal(bars.length, legend.length);
  const cost = unit === 'cost';
  for (const [i, [tip, width, track]] of bars.entries()) {
    const label = legend[i];
    const model = label === 'Other' ? (cost ? 'gpt-6-luna' : 'gpt-6.3-astra') : label;
    const [count, usd] = expected.model_totals[model];
    assert(tip.startsWith(label + ', ' + number(count) + ' tokens, $' + usd + ','), tip);
    const fraction = cost ? Number(usd)/.44 : count/650000;
    assert(width > 0 && Math.abs(width - fraction*track) < .1, JSON.stringify({ label, width, track }));
  }
}

async function metric(page, unit) {
  const cost = unit === 'cost';
  await overview(page,cost);
  assert(await page.locator('#compare-scale-' + unit).isChecked());
  const chart = page.locator('.project-breakdown-chart:visible');
  assert.equal(await chart.count(), 1);
  const labels = chart.locator('[role="rowheader"]:visible');
  const names=await labels.allInnerTexts();
  assert.deepEqual(names.map(name=>name.replace(/\s+History pending$/,'')),expected[unit].slice(0,12));
  const marked=await labels.evaluateAll(rows=>rows.flatMap(label=>{
    const tag=label.querySelector('.project-pending');
    if(!tag || !tag.getClientRects().length) return [];
    const a=tag.getBoundingClientRect(),b=label.getBoundingClientRect();
    return [[label.firstChild.textContent, tag.innerText,
      a.top>=b.top-1 && a.bottom<=b.bottom+1 && tag.clientWidth+1>=tag.scrollWidth]];
  }));
  assert.deepEqual(marked,cost?[['Render','History pending',true]]:[]);
  const warning=page.locator('.capture-coverage:visible');
  assert.deepEqual(await warning.allInnerTexts(),['Partial history. 1 file pending. Totals include verified usage only.']);
  const prior=await warning.boundingBox();
  assert(prior.y+prior.height <= (await page.locator('.kpis').boundingBox()).y+1);
  const top = await labels.evaluateAll(xs => xs.map(e => e.getBoundingClientRect().top));
  assert(top.every((y,i) => !i || top[i-1] < y), 'visual order');
  const row = chart.locator('[data-project-key="Library01"]');
  assert.deepEqual(await all(row, '.project-role-share:visible'), cost ? ['83.3%', '16.7%'] : ['50.0%', '50.0%']);
  const widths = await row.locator('.project-role-fill').evaluateAll(xs => xs.map(x =>
    x.getBoundingClientRect().width/x.parentElement.getBoundingClientRect().width));
  // The cost maxima are Library04 for roots, Render for subagents.
  const ratios = cost ? [.05/.4395,.025] : [.5,1];
  assert.equal(widths.length,2);
  assert(widths.every((w,i) => Math.abs(w-ratios[i]) < .005), JSON.stringify(widths));
  const leader = chart.locator('.project-breakdown-row').first();
  assert.deepEqual(await all(leader,'.project-role-metric-cost:visible'),
    cost ? ['$0.04','$0.40'] : ['$0.05','$0.01']);
  const segments = await chart.locator('.model-segment').evaluateAll(xs => xs.map(x =>
    [x.getBoundingClientRect().width, x.parentElement.getBoundingClientRect().width]));
  assert.equal(segments.length, cost ? 14 : 13);
  assert(segments.every(([w,total]) => w>0 && Math.abs(w-total) < .1));
  await models(page, unit, await chart.locator('.model-legend-item').allTextContents());
}

async function tab(page, project) {
  // Navigate from the disclosure directly before Project Breakdown. The
  // overview selector now precedes several other keyboard-usable charts.
  await page.locator('[data-report-section="daily-cost"] details.token-accounting > summary').focus();
  await page.keyboard.press('Tab');
  if (await page.locator('button[aria-label="Project Breakdown"]:focus').count()) await page.keyboard.press('Tab');
  const focused = page.locator('.model-segment:focus');
  assert.equal(await focused.count(), 1);
  assert((await focused.getAttribute('aria-label')).startsWith(project+', Root tasks, '));
  assert(await page.locator('.project-breakdown-chart:visible .model-segment').first()
    .evaluate(el => el === document.activeElement));
  assert(await focused.locator('.chart-tooltip').isVisible());
}

function amounts(rows, index) {
  let tokens=0, usd=0;
  for (const row of rows) {
    const [count,price] = index === 8 ? [row[0] === 'Render' ? 15000 : 100000,expected.project_usd[row[0]]] :
      expected.model_totals[row[0]];
    assert.equal(row[1],number(count));
    assert.equal(row[index], '$' + (index === 8 ? price : Number(price).toFixed(6)));
    tokens += Number(row[1].replaceAll(',',''));
    usd += Math.round(Number(row[index].slice(1))*10000);
  }
  assert.equal(tokens,expected.total_tokens);
  assert.equal(usd,Math.round(Number(expected.total_usd)*10000));
}

async function accounting(page, section, selector) {
  const details = page.locator('[data-report-section="'+section+'"] details.token-accounting');
  assert.equal(await details.count(), 1);
  const summary = details.locator(':scope > summary');
  await summary.click();
  const rows = await details.locator(selector).evaluateAll(es => es.map(r =>
    Array.from(r.cells, c => c.textContent)));
  assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth+1));
  await summary.press('Enter');
  assert(!await details.evaluate(el => el.open));
  return rows;
}

export async function checkComparisons(page) {
  assert.equal(await page.locator('script').count(), 0);
  await metric(page,'cost');
  await page.locator('label[for="compare-scale-tokens"]').click();
  await metric(page,'tokens');
  await page.locator('#compare-scale-tokens').press('ArrowRight');
  await metric(page,'cost');
  await tab(page,'Render');
  await page.locator('#compare-scale-cost').press('ArrowLeft');
  await metric(page,'tokens');
  await tab(page,'Library01');
  await page.locator('label[for="compare-scale-cost"]').click();
  await metric(page,'cost');

  const projects = await accounting(page,'project-breakdown','tbody tr:visible');
  assert.deepEqual(projects.map(r=>r[0]),expected.tokens);
  amounts(projects,8);
  const rows = await accounting(page,'model-mix','tr.model-summary-row:visible');
  assert.deepEqual(rows.map(r=>r[0]).sort(),Object.keys(expected.model_totals).sort());
  amounts(rows,2);
}
