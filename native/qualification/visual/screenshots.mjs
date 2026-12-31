import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { PNG } from 'pngjs';
import { documents } from './listing.mjs';
import { checkComparisons } from './comparison.mjs';
import { rejectCorruptions } from './comparison-faults.mjs';
import { trends } from './trends.mjs';

export const suite = 'screenshots';
export const expected = 35;
export const assertions = [
  "synthetic-private-markers",
  "no-script-elements",
  "theme-layout",
  "real-controls-tooltips",
  "capture-validation",
  "metric-rank-and-membership",
  "role-shares-and-painted-widths",
  "visible-focus-order",
  "accounting-reconciliation",
  "comparison-negative-controls",
  "week-month-daily-reconciliation",
  "offline-export-tabs-and-print"
];

const link = (page,name) => page.getByRole('link',{ name,exact:true });
const headings = async (page,...names) => {
  for (const name of names) assert(await page.getByRole('heading',{ name,exact:true }).isVisible(), name);
};

async function tips(targets, width) {
  assert(await targets.count() >= 2, String(targets));
  for (const el of [targets.first(),targets.last()]) {
    await el.scrollIntoViewIfNeeded();
    const tooltip = el.locator('.chart-tooltip');
    for (const action of ['hover','focus']) {
      if (action === 'focus') await el.page().mouse.move(0,0);
      await el[action]();
      await tooltip.waitFor();
      const box = await tooltip.boundingBox();
      assert(box && box.width > 0 && box.x >= -1 && box.x+box.width <= width+1,
        action + ': clipped ' + JSON.stringify(box));
      await el.evaluate(e => e.blur());
    }
  }
}

async function usage(page,width) {
  await headings(page,'Token Usage','Plan Allowance');
  assert(await link(page,'Capture Usage').isVisible());
  assert.equal(await page.locator('a[href="command:codexUsage.refreshDashboard"]').count(),0);
  assert.equal(await link(page,'Open App').count(),0);
  assert(await page.locator('.project-role-group:visible').count() > 0);
  await trends(page);
  const token = page.locator('#compare-scale-tokens');
  const cost = page.locator('#compare-scale-cost');
  await token.press('ArrowRight');
  assert(await cost.isChecked());
  await cost.press('ArrowLeft');
  assert(await token.isChecked());
  const disclosure = page.locator('details.token-accounting').first();
  for (const open of [true,false]) {
    await disclosure.locator('summary').press('Enter');
    assert.equal(await disclosure.evaluate(el => el.open),open);
  }
  const chart = page.locator('.project-breakdown-chart:visible');
  const widths = await chart.locator('.project-role-track:visible')
    .evaluateAll(xs => xs.map(e => e.getBoundingClientRect().width));
  assert(widths.length >= 2 && Math.min(...widths)>0 && Math.max(...widths)-Math.min(...widths)<1);
  assert.deepEqual(await chart.locator('.role-column-heading:visible').evaluateAll(xs => xs.filter(e => {
    const r = document.createRange();
    r.selectNodeContents(e);
    const a = e.getBoundingClientRect(), b = r.getBoundingClientRect();
    return b.left < a.left-1 || b.right > a.right+1;
  }).map(e => e.textContent)),[]);
  await tips(chart.locator('.model-segment:visible'),width);
  await token.press('ArrowRight');
  assert(await cost.isChecked());
}

async function storage(page,width) {
  await headings(page,'Task Storage','Largest Task Trees');
  assert(await page.getByText('Build onboarding flow',{ exact:true }).first().isVisible());
  assert(await link(page,'Analyze').count() > 0);
  assert.equal(await link(page,'Task Transfer').count(),0);
  assert.equal(await link(page,'Reload storage inventory').count(),1);
  const rows = page.locator('.table-scroll tbody tr:visible');
  assert.equal(await rows.count(),5);
  assert.deepEqual((await rows.first().locator('td').allTextContents()).slice(1,6),
    ['Studio Atlas','566.5 MiB','118.3 MiB','448.2 MiB22 descendants','History amplification']);
  const analyze = rows.first().getByRole('link',{name:'Analyze'});
  await analyze.focus();
  assert(await analyze.evaluate(e => e === document.activeElement));
  const box = await page.locator('.table-scroll').boundingBox();
  assert(box.x >= -1 && box.x+box.width <= width+1);
}

function pixels(path,width,height) {
  const image = PNG.sync.read(readFileSync(path));
  assert.equal(image.width,width);
  assert.equal(image.height,height);
  const colors = new Set();
  let min = [255,255,255], max = [0,0,0];
  for (let i=0;i<image.data.length;i+=4*5) {
    colors.add(image.data.readUInt32BE(i) >>> 8);
    for (let c=0;c<3;c++) {
      min[c] = Math.min(min[c],image.data[i+c]);
      max[c] = Math.max(max[c],image.data[i+c]);
    }
  }
  assert(colors.size >= 32 && min.every((v,i) => max[i]>v));
  return { colors: colors.size, height };
}

export async function run(audit) {
  const { views, rankings } = documents(audit.render());
  const backgrounds = new Map();
  const images = [];
  await audit.matrix(views,async ({ page,id }) => {
    const { width,theme,scenario } = id;
    const target = page.locator(scenario === 'speed' ? '.observed-speed' : 'body');
    assert.doesNotMatch(await target.innerText(),/\/Users\/|[A-Z]:\\Users\\|OneDrive-Personal|session\.jsonl/i);
    if (scenario === 'speed') {
      assert(await target.locator('svg a').count() > 0);
      assert.equal(await target.locator('.speed-legend span').count(),3);
      const path = join(audit.output,'extension-speed-'+theme+'-synthetic.png');
      await target.screenshot({ path });
      const dim = PNG.sync.read(readFileSync(path));
      assert(dim.width >= 500 && dim.height >= 120);
      return pixels(path,dim.width,dim.height);
    }
    if (scenario === 'usage') await usage(page,width);
    else await storage(page,width);
    await page.mouse.move(0,0);
    const color = await page.evaluate(() => {
      document.activeElement?.blur();
      window.scrollTo(0,0);
      const inside = selector => {
        const r = document.querySelector(selector).getBoundingClientRect();
        return r.left >= -1 && r.right <= window.innerWidth+1;
      };
      return Math.max(document.documentElement.scrollWidth,document.body.scrollWidth) <= innerWidth+1 &&
        inside('.companion-actions') && inside('.report-header') && getComputedStyle(document.body).backgroundColor;
    });
    assert(color,'webview overflow');
    const key = scenario+width;
    if (theme === 'day') backgrounds.set(key,color);
    else assert.notEqual(backgrounds.get(key),color);
    if (scenario === 'usage' || (theme === 'night' && width === 1440)) {
      const tag = scenario === 'usage' ? 'usage-'+theme+(width === 1440 ? '-wide' : '-narrow') : 'storage';
      const path = join(audit.output,'extension-'+tag+'-synthetic.png');
      await page.screenshot({ path });
      images.push({ path, id:{ engine:'pngjs',scenario:'image-'+scenario,theme,width } });
    }
    return { color };
  }, { engines:['chromium'] });
  for (const { path,id } of images) await audit.check(null,id,() => pixels(path,id.width,900));
  await audit.matrix(rankings,async ({ id,page }) => {
    await checkComparisons(page);
    if (id.engine === 'chromium' && id.width === 760 && id.theme === 'day') {
      return { rejected:await rejectCorruptions(page) };
    }
  });
  const lines = execFileSync(process.execPath,
    [fileURLToPath(new URL('local.mjs',import.meta.url)),audit.binary],
    { encoding:'utf8',timeout:90000 }).trim().split(/\r?\n/);
  for (const width of [390,1440]) {
    await audit.check(null,{ engine:'chromium',scenario:'local-export',theme:'day',width },
      () => assert.equal(lines.shift(),'offline export passed: '+width));
  }
  audit.finish();
}
