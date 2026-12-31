import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { snapshot,layout } from './breakdown.mjs';

export const suite = 'identity';
export const expected = 122;
export const assertions = ['script-disabled','cross-chart-model-color','model-marker-shape',
  'small-sample-outline','forced-colors','issued-filter-and-navigation'];

const named = new Map([
  ['gpt-6-astra',0],['gpt-5.6-sol',1],['gpt-5.6-terra',2],['gpt-5.6-luna',3],
  ['gpt-6-sol',4],['gpt-6-luna',5],['gpt-6.1-sol',6],['gpt-6.1-terra',8],
  ['gpt-6.2-astra',9],['gpt-6.2-sol',10],['gpt-6.3-astra',11],
]);
const slot = name => named.get(name) ?? [0,1,2,3,4,5,6,8][createHash('sha256').update(name).digest()[7]%8];

const identity = () => {
    const all = s => [...document.querySelectorAll(s)];
    const shape = e => {const c = e.querySelector('rect,circle,path');
        return [c.tagName,...[...c.attributes].map(a=>[a.name,a.value]).sort()];};
    return {
      legends:all('.speed-legend>span').map(e=>({model:e.textContent,
        color:getComputedStyle(e.querySelector('svg')).color,shape:shape(e),
        key:e.querySelector('svg').style.color})),
      marks:all('.speed-marker').map(e=>({slot:+e.dataset.modelSlot,
        color:getComputedStyle(e).color, shape:shape(e)})),
      bars:all('.ub-scroll svg rect').filter(e=>e.querySelector('desc')).map(e=>({
        model:e.querySelector('desc').textContent.split(' | ')[1].split(': ')[0],
        color:getComputedStyle(e).fill})),
      swatches:all('.ub-usage-heading .ub-legend>span,.usage-breakdown>.ub-legend>span')
        .map(e=>({model:e.textContent,color:getComputedStyle(e.querySelector('i')).backgroundColor})),
      tips:all('.ub-hover-row').map(e=>({model:e.children[1].textContent,
        color:getComputedStyle(e.querySelector('i')).backgroundColor})),
      stacks:all('.ub-stack>span').map(e=>({model:e.title.split(' | ')[1].split(': ')[0],
        color:getComputedStyle(e).backgroundColor})),
      comparison:all('.model-segment,.model-mix-fill').map(e=>({
        slot:+[...e.classList].find(c=>c.startsWith('model-color-slot-')).split('-').pop(),
        color:getComputedStyle(e).backgroundColor, label:e.getAttribute('aria-label')})),
      comparisonLegend:all('.model-legend-item').map(e=>({model:e.textContent.trim(),
        color:getComputedStyle(e.querySelector('.model-swatch>span')).backgroundColor})),
      small:all('.speed-point-small .speed-marker').map(e=>({
        fill:getComputedStyle(e).fill,stroke:getComputedStyle(e).stroke,color:getComputedStyle(e).color})),
      unknown:all('.ub-scroll svg path').filter(e=>e.querySelector('desc')?.textContent.includes('Unknown'))
        .map(e=>({fill:getComputedStyle(e).fill,stroke:getComputedStyle(e).stroke})),
      overflow:document.documentElement.scrollWidth>innerWidth+1,
      scripts:document.querySelectorAll('script').length,
    };
};

async function verify({page,id,view}) {
  const forced = id.scenario === 'forced-colors';
  if (forced) await page.emulateMedia({forcedColors:'active'});
  const data = await page.evaluate(identity);
  if (forced) await page.emulateMedia({forcedColors:'none'});
  assert.equal(data.scripts,0);
  assert.equal(data.overflow,false);
  if (!forced) layout(await page.evaluate(snapshot),id.scenario,view.state);
  const palette = new Map();
  const models = new Set([...named.keys(),'custom-one','custom-two','custom-three']);
  assert.deepEqual(new Set(data.legends.map(r=>r.model)),models);
  for (const row of data.legends) {
    const k = slot(row.model);
    assert.equal(row.key.replaceAll(' ',''),'var(--model-'+k+')');
    const mark = {color:row.color,shape:row.shape};
    if (palette.has(k)) assert.deepEqual(palette.get(k),mark);
    palette.set(k,mark);
  }
  if (!forced) assert.equal(new Set(data.legends.map(r=>r.color)).size,named.size);
  assert(data.marks.length>models.size);
  for (const {slot:k,...mark} of data.marks) assert.deepEqual(mark,palette.get(k));
  const counts = {};
  for (const category of ['bars','swatches','tips','stacks','comparisonLegend']) {
    const known = data[category].filter(r=>models.has(r.model));
    counts[category] = known.length;
    for (const row of known) assert.equal(row.color,palette.get(slot(row.model)).color,category+': '+row.model);
  }
  assert(counts.comparisonLegend>0 && data.comparison.length>0);
  if (view.state.view==='project') assert(counts.stacks>0,JSON.stringify(counts));
  else assert(counts.bars>0 && counts.swatches>0 && counts.tips>0,JSON.stringify(counts));
  for (const row of data.comparison) {
    if (row.slot!==7) assert.equal(row.color,palette.get(row.slot).color);
  }
  if (!forced && id.scenario==='all-hourly') assert(data.small.length>0);
  for (const row of data.small) {
    assert.notEqual(row.fill,row.color);
    assert.equal(row.stroke,row.color);
  }
  for (const row of data.unknown) {
    assert.equal(row.fill,'none');
    assert.notEqual(row.stroke,'none');
  }
  const external = (await page.locator('.model-summary-row > th').allTextContents()).includes('external-only');
  assert.equal(external,forced || id.scenario.startsWith('all-'));
  return { counts,marks:data.marks.length,small:data.small.length,unknown:data.unknown.length };
}

export async function run(audit) {
  const {views} = audit.render();
  await audit.matrix(views,verify);
  const tokens = views.find(view=>view.scenario==='all-tokens');
  await audit.matrix([{...tokens,scenario:'forced-colors',widths:[360]}],verify,{engines:['chromium']});
  audit.finish();
}
