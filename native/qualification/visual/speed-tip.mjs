import assert from 'node:assert/strict';

function state(tip) {
  return tip.evaluate(e => {
    const style = getComputedStyle(e), rect = e.getBoundingClientRect();
    return {
      visible: style.visibility === 'visible' && style.opacity === '1' && rect.width > 0 && rect.height > 0,
      hidden: style.visibility === 'hidden' && style.opacity === '0',
    };
  });
}

async function observe(tip, action, show, limit) {
  assert((await state(tip))[show ? 'hidden' : 'visible'], 'tooltip baseline mismatch');
  const start = performance.now();
  await action();
  const matched = await state(tip);
  const ms = performance.now() - start;
  assert(ms < limit, 'tooltip time: ' + ms + 'ms');
  assert(matched[show ? 'visible' : 'hidden'], JSON.stringify(matched));
  return ms / 1000;
}

async function center(point) {
  const box = await point.locator('.speed-marker').boundingBox();
  return { x: box.x + box.width/2, y: box.y + box.height/2 };
}

export async function checkPoint(page, scope, point, limit) {
  const key = await point.getAttribute('data-speed-tip');
  const locate = name => scope.locator('.speed-tooltip[data-speed-tip-for="' + name + '"]');
  const tip = await locate(key).elementHandle();
  try {
    assert.equal(await point.locator('title').count(), 0);
    const away = () => page.mouse.move(0, 0);
    const next = () => page.keyboard.press('Tab');
    await away();
    await page.evaluate(() => document.activeElement.blur());
    // Focus navigation to the detail table may have left nearby marks offscreen.
    await scope.evaluate(e => e.scrollIntoView({ block: 'center' }));
    const p = await center(point);
    assert(await point.evaluate((e,p) => e.contains(document.elementFromPoint(p.x, p.y)), p));
    const times = { hover: await observe(tip, () => page.mouse.move(p.x, p.y), true, limit) };
    assert.equal(await tip.innerText(), await point.getAttribute('aria-label'));
    assert(await tip.evaluate(e => {
      const b=e.getBoundingClientRect(), p=e.closest('.speed-hover-scope').getBoundingClientRect();
      return b.left>=p.left-1 && b.right<=p.right+1 && e.scrollWidth<=e.clientWidth+1;
    }), 'tooltip overflow');
    times.hide = await observe(tip, away, false, limit);
    await point.focus();
    await page.keyboard.press('Shift+Tab');
    times.keyboard = await observe(tip, next, true, limit);
    assert(await point.evaluate(e => e === document.activeElement && e.matches(':focus-visible')));
    const other = scope.locator('.speed-point:not([data-speed-tip="' + key + '"])').first();
    if (await other.count()) {
      await scope.evaluate(e => e.scrollIntoView({ block: 'center' }));
      const b = await center(other);
      assert(await other.evaluate((e,p) => e.contains(document.elementFromPoint(p.x, p.y)), b),
        'competing hover point is not reachable: ' + JSON.stringify(b));
      times.hover_over_focus = await observe(tip, () => page.mouse.move(b.x, b.y), false, limit);
      assert((await state(locate(await other.getAttribute('data-speed-tip')))).visible,
        'hovered point did not take priority over focus');
      times.restore_focus = await observe(tip, away, true, limit);
    }
    await next();
    assert((await state(tip)).hidden, 'tooltip stayed visible after leaving the point');
    return times;
  } finally { await tip.dispose(); }
}
