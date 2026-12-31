import assert from 'node:assert/strict';

// Fictional comparison ledger. Of the 1,215,000 tokens, subagents used
// 50,000 reads ($0.01) plus 10,000 output ($0.40). No chart or report is
// used as the expected result for another one.
export async function overview(page, cost) {
  const first = await page.locator('.kpis .kpi').evaluateAll(nodes => nodes.map(node => {
    const {x,y} = node.getBoundingClientRect();
    return {label:node.querySelector('.kpi-label').textContent,x,y};
  }).sort((a,b)=>a.y-b.y || a.x-b.x)[0]);
  assert.equal(first.label, cost ? 'API-Equivalent Cost':'Total Tokens');
  const fill = page.locator('.daily-bar-fill:visible');
  assert.equal(await fill.count(),1);
  const [height,sub] = await fill.evaluate(el =>
    [el,el.querySelector('i')].map(node => node.getBoundingClientRect().height));
  assert(height>40 && Math.abs(sub - height*(cost ? .41/1.1205 : 60/1215))<.1,
    'incorrect subagent stack: '+[sub,height]);
  const peak=await page.locator('.daily-bar-chart:visible .chart-max-label').innerText();
  assert(peak.includes(cost ? '$1.12' : '1,215,000 tokens'),peak);
  const key = page.locator('.project-breakdown-row:visible .overview-share:visible').first();
  assert.equal(await key.innerText(),cost ? '39.3%':'8.2%');
  const mix = page.locator('.model-mix-row:visible .overview-share:visible').first();
  assert.equal(await mix.innerText(),cost ? '39.3%':'53.5%');
  const overall = page.locator('.composition-section > .composition');
  const parts = ['$0.0421','$0.2410','$0.0000','$0.8374'];
  assert.deepEqual(await overall.locator('.part-values strong').allInnerTexts(),parts);
  const sizes=await overall.locator('.part-track i').evaluateAll(xs=>xs.map(x=>[
    x.getBoundingClientRect().width,x.parentElement.getBoundingClientRect().width]));
  assert.equal(sizes.length,4);
  for(const [i,[width,track]] of sizes.entries()) {
    assert(track>0 && Math.abs(width - track*Number(parts[i].slice(1))/1.1205)<.1);
  }
  assert.deepEqual(await overall.locator('.read-discount strong').allInnerTexts(),['$2.7690','$3.8895']);
  assert.match(await overall.locator('.read-discount').innerText(),/71\.2% reduction/);
  for (const [i,name,amount,discount] of [[0,'Library01','$0.0600','$0.5400'],[1,'gpt-6-sol','$0.1300','$1.1700']]) {
    const list=page.locator('.composition-list').nth(i);
    assert.equal(await list.locator('details').count(),i===0 ? 13:8);
    const row=list.locator('details').filter({has:page.getByText(name,{exact:true})});
    assert.equal((await row.locator('summary').textContent()).trim(),name+' · '+amount);
    assert.equal(await row.locator('.read-discount strong').first().textContent(),discount);
  }
}
