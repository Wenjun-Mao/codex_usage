import assert from 'node:assert/strict';
import { PNG } from 'pngjs';

const vscode = '--vscode-editor-background:#161b22;--vscode-sideBar-background:#202832;' +
  '--vscode-editor-foreground:#f4f7fa;--vscode-descriptionForeground:#b8c0cc;' +
  '--vscode-panel-border:#51606f;--vscode-textLink-foreground:#d28dff;';

export function variants(view) {
  if (view.scenario !== 'meter') return [view];
  const base = { ...view, widths: [360], variant: '-' + view.used, extra: { used: view.used } };
  return [base, { ...base, theme: 'vscode', effectiveTheme: 'auto',
    html: view.html.replace('<body>', '<body class="vscode-dark" style="' + vscode + '">') }];
}

function luminance(channels) {
  return channels.map(n => n/255).map(c => c <= .04045 ? c/12.92 : ((c+.055)/1.055)**2.4)
    .reduce((sum, linear, i) => sum + linear * [.2126,.7152,.0722][i], 0);
}

function contrast(a, b) {
  const x = luminance(a), y = luminance(b);
  return (Math.max(x,y)+.05)/(Math.min(x,y)+.05);
}

export async function meterValue(meter, used) {
  const left = 100-used;
  assert.deepEqual(await meter.evaluate(e => [e.localName,e.getAttribute('role'),e.tabIndex,
    e.min,e.max,e.value,e.getAttribute('aria-valuetext')]),
    ['meter',null,-1,0,100,left,left+'% remaining']);
}

export async function checkMeter(page, used) {
  const meter = page.getByRole('meter', { name: 'codex · 7 days percentage remaining', exact: true });
  assert.equal(await meter.count(), 1);
  await meterValue(meter, used);
  assert.equal(await page.locator('.allowance-bucket-usage').innerText(),
    used + '% used · ' + (100-used) + '% remaining');
  const { accent, track, text, pace, background, appearance } = await meter.evaluate(e => {
    // Resolve computed colors through the engine's sRGB conversion, including color-mix().
    const ctx = document.createElement('canvas').getContext('2d');
    const rgb = color => {
      ctx.clearRect(0,0,1,1);
      ctx.fillStyle = color;
      ctx.fillRect(0,0,1,1);
      return [...ctx.getImageData(0,0,1,1).data].slice(0,3);
    };
    const style = getComputedStyle(e);
    return { accent: rgb(style.color), track: rgb(style.backgroundColor),
      background: rgb(getComputedStyle(document.body).backgroundColor),
      text: rgb(getComputedStyle(document.querySelector('.allowance-bucket-usage')).color),
      pace: rgb(getComputedStyle(document.querySelector('.allowance-pace')).color),
      appearance: style.appearance };
  });
  assert.equal(appearance, 'none');
  assert(contrast(accent, track) >= 3 && contrast(accent, background) >= 3);
  assert(contrast(track, background) < contrast(accent, background));
  assert(contrast(text, background) >= 4.5 && contrast(pace, background) >= 4.5);
  const image = PNG.sync.read(await meter.screenshot());
  const row = Math.floor(image.height/2)*image.width;
  let hits = 0;
  for (let x = 0; x < image.width; ++x) {
    if (accent.every((v,i) => image.data[(row+x)*4+i] === v)) ++hits;
  }
  const fraction = hits/image.width;
  assert(Math.abs(fraction - (100-used)/100) <= .04, JSON.stringify({ fraction, used, accent }));
  return { fraction, accent, track, text, background };
}
