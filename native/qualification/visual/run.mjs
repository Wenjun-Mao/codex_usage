import { Matrix } from './matrix.mjs';

const [, , suite, binary, output, policy] = process.argv;
if (!['breakdown', 'overlay', 'screenshots', 'economics', 'speed', 'hover', 'allowance', 'identity'].includes(suite)) {
  throw new Error('Unknown visual lane');
}
const task = await import('./' + suite + '.mjs');
await task.run(new Matrix(task, binary, output, policy));
