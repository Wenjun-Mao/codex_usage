import assert from 'node:assert/strict';

function dailyExample(day) {
  // Integer nano-USD, Aug 22 is the rate boundary for Sol.
  const rates = [day < 5 ? [5000,500,6250,30000] : [4000,400,5000,20000],
    [2000,200,2500,12000],[200,20,250,1200],[5000,500,5000,30000]];
  let tokens = 0, nanos = 0;
  for (let j=0; j<3; ++j) {
    for (let k=0; k<2; ++k) {
      const n = (8000+(day*1211+j*3547+k*1793)%14000)*(k ? 1 : 2);
      const write = Math.floor(n/10), read = Math.floor(n/5), output = read;
      const [a,b,c,d] = rates[(day+j+k)%4];
      tokens += n;
      nanos += (n-output-read-write)*a + read*b + write*c + output*d;
    }
  }
  return {tokens,nanos};
}

export async function trends(page) {
  const expected = Array.from({ length: 16 }, (_,day) => dailyExample(day));
  const rows = page.locator('[data-report-section="daily-details"] tbody tr');
  const daily = await rows.evaluateAll(xs => xs.map(r => Array.from(r.cells,c => c.textContent)));
  assert.equal(daily.length,16);
  const money = nanos => '$'+(nanos/1e9).toFixed(4);
  const format = tokens => tokens.toLocaleString('en-US');
  for (const [day,row] of daily.entries()) {
    assert.equal(row[0],new Date(Date.UTC(2026,7,17+day)).toISOString().slice(0,10));
    assert.equal(row[1],format(expected[day].tokens));
    assert.equal(row[6],money(expected[day].nanos));
  }
  assert.equal(expected.reduce((sum,d) => sum+d.tokens,0),2132712);
  const bucket = (label,start,end) => {
    const span = expected.slice(start,end);
    const sum = field => span.reduce((n,d) => n+d[field],0);
    return label+': '+money(sum('nanos'))+', '+format(sum('tokens'))+' tokens';
  };
  const weekly = [bucket('Aug 17–23, 2026',0,7),bucket('Aug 24–30, 2026',7,14),bucket('Aug 31–Sep 6, 2026',14,16)];
  const monthly = [bucket('Aug 1–31, 2026',0,15),bucket('Sep 1–30, 2026',15,16)];
  const verify = async unit => {
    assert(await page.locator('#cost-trend-'+unit).isChecked());
    assert.equal(await page.locator('.cost-trend-panel:visible').count(),1);
    const bars = page.locator('.cost-trend-'+unit+'-panel .daily-bar-hit:visible');
    assert.deepEqual(await bars.evaluateAll(xs => xs.map(e => e.getAttribute('aria-label'))),
      unit === 'week' ? weekly : monthly);
    assert.deepEqual(await rows.evaluateAll(xs => xs.map(r => Array.from(r.cells,c => c.textContent))),daily);
  };
  await verify('week');
  await page.locator('label[for="cost-trend-month"]').click();
  await verify('month');
  await page.locator('#cost-trend-month').press('ArrowLeft');
  await verify('week');
  await page.locator('#cost-trend-week').press('ArrowRight');
  await verify('month');
  await page.locator('label[for="cost-trend-week"]').click();
  await verify('week');
}
