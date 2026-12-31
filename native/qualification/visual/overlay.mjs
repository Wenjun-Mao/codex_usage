import assert from 'node:assert/strict';

export const suite = 'overlay';
export const expected = 90;
export const assertions = [
  "script-disabled",
  "fixed-axes",
  "time-alignment",
  "account-axis-key",
  "complete-captured-points",
  "legend-color",
  "real-hover",
  "keyboard-evidence"
];

export async function run(audit) {
  const { views } = audit.render();
  await audit.matrix(views, async ({ page, view, id }) => {
    const chart = page.locator('.usage-breakdown');
    assert(await chart.evaluate(e => e.scrollWidth <= e.clientWidth + 1));
    assert.equal(await chart.locator('.ub-axis').count(), 2);
    assert(await chart.locator('svg').evaluate(e => {
      const bounds = e.parentElement.getBoundingClientRect(), transform = e.getScreenCTM();
      const left = new DOMPoint(0, 0).matrixTransform(transform).x;
      const right = new DOMPoint(720, 0).matrixTransform(transform).x;
      return Math.abs(left - bounds.left) < .1 && Math.abs(right - bounds.right) < .1;
    }));
    const title = chart.locator('.ub-account-title');
    assert.match(await title.getAttribute('title'), /right axis/);
    assert(await chart.locator('.ub-meter-legend').isVisible());
    assert.equal(await chart.locator('.ub-overlay-evidence,.ub-resolution-evidence').count(), 0);
    assert.doesNotMatch(await chart.innerText(), /Dense boundary evidence/);
    const marks = chart.locator('.ub-account-point');
    assert.equal(await marks.count(), view.count);
    assert(await marks.evaluateAll(es => es.every(e =>
      e.tagName === 'circle' && e.getAttribute('aria-label').includes('right axis'))));
    const last = chart.locator('.ub-account-point[data-latest="true"][fill="var(--text)"]').first();
    const tooltip = await last.getAttribute('aria-label');
    assert.equal(tooltip, await last.locator('title').textContent());
    assert.match(tooltip, /Account-wide · right axis$/);
    assert.equal(tooltip.split('\n').length, 4);
    assert.match(tooltip, / at /);
    assert.doesNotMatch(tooltip, /T00:| \| /);
    assert.equal(await last.evaluate(e => getComputedStyle(e).fill),
      await title.evaluate(e => getComputedStyle(e).color));
    await last.hover();
    assert.equal(await last.evaluate(e => getComputedStyle(e).r), '3px');
    await page.mouse.move(0, 0);
    const key = chart.locator('.ub-meter-legend span').first();
    await key.focus();
    assert(await key.evaluate(e => e === document.activeElement && e.matches(':focus-visible')));
    assert.equal(await key.getAttribute('aria-label'), await key.getAttribute('title'));
    await chart.locator('h2').click();
    await audit.screenshot(chart, id);
    return { captured_points: view.count, separate_account_key: true, hover: true, keyboard_account_key: true };
  }, { height: 1000 });
  audit.finish();
}
