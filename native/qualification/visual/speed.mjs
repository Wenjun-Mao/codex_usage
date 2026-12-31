import assert from 'node:assert/strict';
import { checkPoint } from './speed-tip.mjs';

export const suite = 'speed';
export const expected = 162;
export const assertions = [
  "script-disabled",
  "layout-axes-ticks",
  "series-labels",
  "marker-bounds",
  "interval-hover-focus",
  "keyboard-detail-disclosure",
  "range-empty-states"
];

function variants(view) {
  if (view.scenario === 'converging') return [view];
  return [
    { ...view, extra: { embedded: false } },
    { ...view, extra: { embedded: true }, widths: [1440], variant: '-embedded',
      html: view.html.replace('</style>', '.observed-speed { width:320px; max-width:100%; }</style>') },
  ];
}

async function geometry(section, plot) {
  const layout = await section.evaluate(e => {
    const chart = e.querySelector('.speed-chart'), plot = chart.querySelector('.speed-plot');
    const right = e.getBoundingClientRect().right, bounds = plot.getBoundingClientRect();
    const boxes = [...chart.querySelectorAll('.speed-series-label')].map(el => el.getBoundingClientRect())
      .sort((a,b) => a.y-b.y);
    const ticks = [...plot.querySelectorAll('.speed-tick')].filter(e => e.getBoundingClientRect().width);
    const labels = ticks.map(t => t.getBoundingClientRect()).sort((a,b) => a.x-b.x);
    return {
      fit: [chart, plot].every(e => e.scrollWidth <= e.clientWidth + 1),
      series: boxes.every((b,i) => b.x >= 0 && b.right <= right + 1 && (!i || boxes[i-1].bottom <= b.y + 1)),
      count: boxes.length,
      font: ticks.every(t => getComputedStyle(t).fontSize === '12px'),
      axis: labels.every((b,i) => b.x >= bounds.x - 1 && b.right <= bounds.right + 1 &&
        (!i || labels[i-1].right+4 <= b.x)),
      visible_ticks: labels.length,
      markers: [...plot.querySelectorAll('.speed-marker')].every(marker => {
        const r = marker.getBoundingClientRect(), stroke = parseFloat(getComputedStyle(marker).strokeWidth)/2;
        return r.x - stroke >= bounds.x && r.right + stroke <= bounds.right;
      }),
    };
  });
  assert(layout.fit && layout.series && layout.count === 3 && layout.font && layout.visible_ticks &&
    layout.axis && layout.markers, JSON.stringify(layout));
  assert.equal(await plot.locator('svg').evaluate(e => getComputedStyle(e).overflow), 'visible');
  assert(await plot.locator('.speed-interval').evaluateAll(es => es.length > 0 &&
    es.every(e => getComputedStyle(e).visibility === 'hidden')));
  return layout;
}

async function chartLayout(page, section, limit) {
  const chart = section.locator('.speed-chart');
  if (!await chart.count()) {
    assert(await section.locator('.speed-empty').isVisible());
    assert.equal(await section.locator('a[href^="#speed-detail-"]').count(), 0);
    return { empty: true };
  }
  const plot = chart.locator('.speed-plot');
  const layout = await geometry(section, plot);
  assert(await chart.locator('.speed-unit').isVisible());
  assert(await chart.locator('.speed-y-axis').isVisible());
  const points = plot.locator('svg a');
  assert.equal(await plot.locator('.speed-marker').count(), await points.count());
  const interval = point => point.locator('.speed-interval').evaluate(e => getComputedStyle(e).visibility === 'visible');
  for (const point of [points.first(), points.last()]) {
    await point.focus();
    const label = await point.getAttribute('aria-label');
    for (const expected of ['Median speed:', 'Typical range (middle 50%):', 'tokens/s\n', ' responses across ']) {
      assert(label.includes(expected), label);
    }
    assert.doesNotMatch(label, /T00:00:|;/);
    assert(await interval(point));
    assert.equal(await point.evaluate(e => getComputedStyle(e).outlineStyle), 'none');
    await point.press('Enter');
    const detail = section.locator(await point.getAttribute('href'));
    assert.equal(await detail.count(), 1);
    assert(await detail.isVisible(), 'point detail stayed hidden');
  }
  const timing = [];
  for (const point of [points.first(), points.last()]) {
    timing.push(await checkPoint(page, chart.locator('.speed-chart-grid'), point, limit));
  }
  await points.first().locator('.speed-marker').hover();
  assert(await interval(points.first()));
  await section.locator('.speed-unit').hover();
  assert.equal(await section.locator('.speed-overview a').count(), 0);
  const summary = section.locator('details > summary');
  const open = () => section.locator('details').evaluate(e => e.open);
  if (await open()) await summary.press('Enter');
  await summary.focus();
  await summary.press('Enter');
  assert(await open());
  await summary.press('Enter');
  assert(!await open());
  return { empty: false, layout, timing };
}

export async function run(audit) {
  const { views, performance } = audit.render();
  assert.equal(performance.warm_monetary_materializations, 0);
  assert(['strict', 'deferred-known-latency', 'hosted-webkit-observed'].includes(audit.policy));
  await audit.matrix(views.flatMap(variants), async ({ page, id }) => {
    const section = page.locator('.observed-speed');
    await page.mouse.move(0, 0);
    await section.getByRole('heading', { name: 'Observed Output Speed', exact: true }).scrollIntoViewIfNeeded();
    assert.equal(await section.locator('.speed-legend span').count(), 3);
    const box = await section.boundingBox();
    assert(box && box.x >= 0 && box.x + box.width <= id.width + 1);
    if (id.embedded) assert(box.width <= 321);
    const result = await chartLayout(page, section, audit.policy !== 'strict' && id.engine === 'webkit' ? 2000 : 250);
    assert.equal(result.empty, id.scenario === 'empty-week');
    if (result.empty) {
      assert(await section.locator('.speed-overview circle').count() > 0);
      assert.equal(await section.getByRole('link', { name: 'Latest week', exact: true }).count(), 1);
    }
    if (['empty-week','hourly'].includes(id.scenario)) {
      assert.match(await section.locator('.speed-window').innerText(), /7 of 30 days/);
    }
    await audit.screenshot(section, id);
    return result;
  });
  audit.finish(performance);
}
