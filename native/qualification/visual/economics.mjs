import assert from 'node:assert/strict';

export const suite = 'economics';
export const expected = 18;
export const assertions = [
  "script-disabled",
  "per-model-metrics",
  "bounded-display-precision",
  "coverage-priceability-details",
  "real-keyboard-disclosures",
  "table-local-scroll",
  "sticky-model-identity",
  "no-page-overflow",
  "theme-layout"
];

async function reveal(details) {
  const summary = details.locator(':scope > summary');
  await summary.focus();
  await summary.press('Enter');
  assert(await details.evaluate(e => e.open));
}

async function compare(table) {
  assert.deepEqual(await table.locator('thead th').allTextContents(), [
    'Model', 'Cost / resp.', 'Cost / turn', 'Responses / turn', 'Tokens / turn', 'Measured turns',
  ]);
  for (const [n, unit] of ['response', 'turn'].entries()) {
    assert.equal(await table.locator('thead th').nth(n+1).getAttribute('aria-label'),
      'Average API-equivalent cost per ' + unit);
  }
  const models = await table.locator('tbody tr').evaluateAll(rows => rows.map(row =>
    [...row.cells].map(cell => cell.innerText.trim().split(/\s*Small sample/)[0].trim())));
  assert.deepEqual(models, [
    ['gpt-6.1-sol', '$0.0024', '$0.0048', '2.0', '2.4K', '1'],
    ['gpt-6-astra', '$0.0261', '$0.0261', '1.0', '2.61K', '3'],
    ['gpt-6-sol', 'Unavailable', 'Unavailable', 'Unavailable', 'Unavailable', '0'],
    ['gpt-6-luna', '$0.0000123', '$0.0000123', '1.0', '123', '1'],
    ['gpt-5.6-sol', '$0.2426', '$0.2426', '1.0', '60.64K', '1'],
    ['gpt-5.6-luna', '$0.0000124', '$0.0000124', '1.0', '62', '1'],
    ['unknown-model-no-price', 'Unavailable', 'Unavailable', '1.0', '80', '1'],
    ['unknown-model-no-turn', 'Unavailable', 'Unavailable', 'Unavailable', 'Unavailable', '0'],
  ]);
  const prices = table.locator('tbody tr').first().locator('td span');
  assert.equal(await prices.nth(0).getAttribute('title'), '2 of 2 responses priceable');
  assert.equal(await prices.nth(1).getAttribute('title'), '1 of 1 turns priceable');
}

async function scroll(page, id) {
  const wrap = page.locator('.project-economics-table-wrap').first();
  assert(await wrap.evaluate(e => { e.scrollLeft = 100; return e.scrollLeft > 0; }));
  const header = wrap.locator('tbody th[scope=row]').first();
  assert.equal(await header.innerText(), 'gpt-6.1-sol');
  assert.equal(await header.evaluate(e => getComputedStyle(e).position), 'sticky');
  const sticky = await header.boundingBox(), area = await wrap.boundingBox();
  assert(Math.abs(sticky.x - area.x) <= 1);
  if (id.width === 360) {
    await wrap.evaluate(e => { e.scrollLeft = 110; });
    const amount = await wrap.locator('tbody tr:first-child td:nth-child(2) span').boundingBox();
    assert(amount.x >= sticky.x + sticky.width - 1 && amount.x + amount.width <= area.x + area.width + 1);
  }
  await wrap.evaluate(e => { e.scrollLeft = 0; });
}

export async function run(audit) {
  await audit.matrix(audit.render().views, async ({ page, id }) => {
    const section = page.locator('section[data-report-section="project-economics"]');
    assert(await section.locator('h2#project-economics-heading').isVisible());
    assert.match(await section.locator('.project-economics-heading p').innerText(),
      /Response cost averages use fully priced responses; turn cost averages use fully priced turns/);
    const list = section.locator('.project-economics-list');
    if (await list.count()) await reveal(list);
    const project = section.locator('.project-economics-project');
    await reveal(project);
    await compare(project.locator('.project-economics-models'));
    const detail = project.locator('.project-economics-secondary');
    await reveal(detail);
    const text = await detail.innerText();
    for (const value of ['Total tokens', 'Token share', 'Cost share', 'Average cost / turn', 'Response coverage',
      'Token coverage', 'Priceability', 'Exact: $0.0000123', '0 / 1 responses', 'missing turn IDs']) {
      assert(text.includes(value), value);
    }
    const layout = await page.evaluate(() => ({
      pageFits: document.documentElement.scrollWidth <= document.documentElement.clientWidth + 1,
      tables: [...document.querySelectorAll('.project-economics-table-wrap')].map(e => e.scrollWidth > e.clientWidth+1),
      cellsFit: [...document.querySelectorAll('.project-economics-table-wrap :is(th,td)')]
        .every(e => e.scrollWidth <= e.clientWidth+1),
      column: document.querySelector('.project-economics-models th').getBoundingClientRect().width,
      contrast: getComputedStyle(document.body).color !== getComputedStyle(document.body).backgroundColor,
    }));
    assert(layout.pageFits && layout.cellsFit && layout.column >= 180 && layout.contrast, JSON.stringify(layout));
    assert.equal(layout.tables.length, 2);
    if (id.width <= 760) {
      assert(layout.tables.some(Boolean));
      if (id.width === 360) assert(layout.tables.every(Boolean));
      await scroll(page, id);
    }
    await audit.screenshot(section, id);
    return { layout, keyboard_disclosures: true, sticky_model_identity_verified: id.width <= 760 };
  });
  audit.finish();
}
