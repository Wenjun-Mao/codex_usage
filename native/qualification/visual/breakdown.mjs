import assert from 'node:assert/strict';

export const suite = 'breakdown';
export const expected = 720;
export const assertions = [
  "script-disabled",
  "section-controls-fit",
  "fixed-visible-axes",
  "axis-glyph-containment",
  "dated-mark-inspection",
  "issued-command-links",
  "conditional-account-states",
  "view-controls",
  "time-glyph-collision",
  "time-span-containment",
  "time-alignment",
  "keyboard-disclosure"
];

export const snapshot = () => {
    const sections = [...document.querySelectorAll('.usage-breakdown')];
    if (sections.length !== 1) return {sections: sections.length};
    const e = sections[0], find = s => [...e.querySelectorAll(s)];
    const visible = x => {const r=x.getBoundingClientRect();
        return r.width>0 && r.height>0 && getComputedStyle(x).visibility==='visible';};
    const axes = find('.ub-axis').map(a => {
        const gutter=a.getBoundingClientRect(), right=gutter.right-parseFloat(getComputedStyle(a).paddingRight);
        return {visible:visible(a), font:getComputedStyle(a).fontSize,
            boxes:[...a.children].filter(s=>s.textContent.trim()).map(s=>{
                const range=document.createRange();range.selectNodeContents(s);
                const text=range.getBoundingClientRect(),span=s.getBoundingClientRect();
                return {label:s.textContent,textLeft:text.left,textRight:text.right,spanLeft:span.left,
                    spanRight:span.right,gutterLeft:gutter.left,gutterRight:right};})};});
    const timeAxes=find('.ub-time-axis').map(a=>{
        const rect=a.getBoundingClientRect(),start=+a.dataset.start,end=+a.dataset.end;
        const ticks=[...a.querySelectorAll('.ub-tick')].filter(t=>getComputedStyle(t).display!=='none');
        return {font:getComputedStyle(a).fontSize, rect:rect.toJSON(),
            ticks:ticks.map(t=>{const span=t.querySelector('span'),range=document.createRange();
                range.selectNodeContents(span);return {glyph:range.getBoundingClientRect().toJSON(),
                    span:span.getBoundingClientRect().toJSON(),
                    error:Math.abs(t.getBoundingClientRect().left-rect.left-(+t.dataset.at-start)/
                        Math.max(.000001,end-start)*a.clientWidth)};})};});
    const datedAccount = (text, at) => {
    const line = text.split('\n')[1] ?? '';
    const m = /^(Jan|Feb|Mar|Apr|May|Jun|Jul|Aug|Sep|Oct|Nov|Dec) (\d{1,2}), (\d{4}) at (\d{2}):(\d{2}) \(UTC([+-])(\d{2}):(\d{2})(?::(\d{2}))?\)$/.exec(line);
    if (!m || !Number.isFinite(at)) return false;
    const month = ['Jan','Feb','Mar','Apr','May','Jun','Jul','Aug','Sep','Oct','Nov','Dec'].indexOf(m[1]);
    const [day,year,hour,minute] = m.slice(2,6).map(Number);
    if (hour>23 || minute>59 || +m[7]>23 || +m[8]>59 || +(m[9]??0)>59) return false;
    const clock = Date.UTC(year,month,day,hour,minute), date = new Date(clock);
    if (date.getUTCMonth()!==month || date.getUTCDate()!==day) return false;
    const offset = (+m[7]*3600 + +m[8]*60 + +(m[9]??0)) * (m[6]==='-' ? -1 : 1);
    const captured = (clock-offset*1000)/1000;
    return at>=captured && at<captured+60;
};
    const titles=find('svg rect,svg circle,svg path,svg .ub-tiny-segment').map(m=>({
        text:m.querySelector('title,desc')?.textContent??'',
        account:m.classList.contains('ub-account-point'),at:Number(m.dataset.at)}));
    const links=find('.ub-hover-target[href]').map(a=>({label:a.getAttribute('aria-label')??'',href:a.getAttribute('href')}));
    const text=e.innerText;
    return {sections:sections.length,scripts:document.querySelectorAll('script').length,
        sectionFits:e.scrollWidth<=e.clientWidth+1,axes,timeAxes,
        svg:find('svg').length,windowPickers:find('.ub-window-picker').length,
        rightAxes:find('.ub-right-axis').length,rightText:e.querySelector('.ub-right-axis')?.innerText.trim(),
        rightTicks:find('.ub-right-axis span').map(x=>x.textContent),
        legend:e.querySelector('.ub-meter-legend')?.innerText??'',
        titlesDated:titles.filter(t=>t.account ? datedAccount(t.text,t.at) : t.text.includes('2026-')).length,titleCount:titles.length,
        linksDated:links.filter(a=>a.label.includes('2026-')).length,linkCount:links.length,
        linksIssued:links.every(a=>a.href.startsWith('command:codexUsage.navigateBreakdown?')),
        finiteMissing:text.includes('No finite valid balances among in-domain captures'),
        capturesMissing:text.includes('No in-domain balance captures'),offset:text.includes('Axis offset:'),
        oldContext:text.includes('Full-range daily context'),
        diagnosticSections:find('details > summary').filter(s=>
            ['Scope and continuity evidence','Small segments','Account overlay evidence'].includes(s.textContent)).length,
        controlsFit:find('.ub-controls').every(g=>g.scrollWidth<=g.clientWidth+1)};
};

export function layout(data, scenario, state) {
  assert.equal(data.sections, 1);
  assert.equal(data.scripts, 0);
  assert.ok(data.sectionFits && data.controlsFit);
  for (const axis of data.axes) {
    assert.ok(axis.visible && axis.font === '12px');
    for (const box of axis.boxes) {
      assert.ok(box.textLeft >= Math.max(box.spanLeft, box.gutterLeft) - 1
        && box.textRight <= Math.min(box.spanRight, box.gutterRight) + 1, JSON.stringify(box));
    }
  }
  assert.equal(data.titlesDated, data.titleCount);
  assert.equal(data.linksDated, data.linkCount);
  if (data.svg) assert.ok(data.linkCount && data.linksIssued);
  if (scenario === 'multi-weekly') {
    assert.ok(data.legend.includes('another-limit · weekly · plus'));
    assert.ok(data.legend.includes('codex · weekly · pro'));
  }
  if (['unknown-balances', 'unlimited-balances'].includes(scenario)) {
    assert.equal(data.rightText, 'Unknown');
    assert.ok(data.finiteMissing && !data.capturesMissing);
  }
  if (scenario === 'extreme-balances') {
    assert.ok(data.offset && new Set(data.rightTicks).size === 3);
  }
  if (state.view === 'time') {
    assert.equal(data.timeAxes.length, 1);
    assert.equal(data.svg, 1);
    assert.equal(data.axes.length, state.overlay === 'none' ? 1 : 2);
    assert.equal(data.windowPickers, 1);
  } else {
    assert.equal(data.timeAxes.length, 0);
    assert.equal(data.rightAxes, 0);
  }
  assert.ok(!data.oldContext);
  assert.equal(data.diagnosticSections, 0);
  for (const axis of data.timeAxes) {
    assert.equal(axis.font, '12px');
    for (const field of ['glyph', 'span']) {
      axis.ticks.forEach((tick, i) => {
        const box = tick[field];
        assert.ok(box.left >= axis.rect.left - 1 && box.right <= axis.rect.right + 1
          && (!i || axis.ticks[i - 1][field].right <= box.left + 1), JSON.stringify(axis));
        assert.ok(tick.error < 2);
      });
    }
  }
}

export async function run(audit) {
  const data = audit.render();
  assert.equal(data.performance.warm_history_materializations_fits_reprices, 0);
  await audit.matrix(data.views, async ({ page, id, view }) => {
    layout(await page.evaluate(snapshot), id.scenario, view.state);
    const section = page.locator('.usage-breakdown');
    const summary = section.locator('details > summary').last();
    const details = section.locator('details').last();
    const before = await details.getAttribute('open');
    await summary.focus();
    await summary.press('Enter');
    assert.notEqual(await details.getAttribute('open'), before);
    await summary.press('Enter');
    assert.equal(await details.getAttribute('open'), before);
    await audit.screenshot(section, id);
    return { state: view.state, exact_table_keyboard: true, fixed_axes: true, axis_text_contained: true,
      aligned_collision_free_time_ticks: true };
  });
  audit.finish(data.performance);
}
