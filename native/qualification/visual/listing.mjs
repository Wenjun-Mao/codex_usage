import { execFileSync } from 'node:child_process';
import { createRequire } from 'node:module';
import { fileURLToPath } from 'node:url';
import { themes } from './matrix.mjs';

export function documents(data) {
  const extension = fileURLToPath(new URL('../../../extensions/vscode/', import.meta.url));
  execFileSync(process.execPath, ['node_modules/typescript/bin/tsc','-p','.'],
    { cwd: extension, stdio: 'inherit', timeout: 90000 });
  const { render } = createRequire(import.meta.url)('../../../scripts/render_extension_marketplace.js');
  const views = [], rankings = [];
  for (const theme of themes) {
    const { usage, storage } = render(data.usage,theme);
    const widths = [1440,760];
    views.push({ scenario:'usage',html:usage,theme,widths },
      { scenario:'storage',html:storage,theme,widths },
      { scenario:'speed',html:data.speed,theme,widths:[1440] });
    rankings.push({ scenario:'ranking',theme,html:render(data.ranking,theme).usage });
  }
  return { views, rankings };
}
