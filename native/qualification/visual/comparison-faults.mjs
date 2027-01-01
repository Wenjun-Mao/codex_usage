import assert from 'node:assert/strict';
import { checkComparisons } from './comparison.mjs';

function corrupt(name) {
  const cost = document.querySelector('[data-comparison-metric=cost]');
  const tokens = document.querySelector('[data-comparison-metric=tokens]');
  const leader = cost.querySelector('.project-breakdown-row');
  const split = cost.querySelector('[data-project-key=Library01]');
  const mix = document.querySelector('.model-mix-chart');
  const rows = document.querySelector('[data-report-section=project-details] tbody').rows;
  switch (name) {
    case 'hidden partial total': return document.querySelector('.capture-coverage').remove();
    case 'unmarked project': return leader.querySelector('.project-pending').remove();
    case 'misplaced warning': return split.querySelector('[role=rowheader]').append(leader.querySelector('.project-pending'));
    case 'wrong cache discount': return document.querySelector('.read-discount strong').textContent='$0.0100';
    case 'wrong output cost': return document.querySelector('.part-values div:last-child strong').textContent='$0.0000';
    case 'fabricated role split': return document.querySelector('.daily-bar-fill i').style.height='50%';
    case 'token-selected cost chart':
      return cost.replaceChildren(...Array.from(tokens.children, c => c.cloneNode(true)));
    case 'leader omitted': return leader.remove();
    case 'wrong order': return leader.parentElement.append(leader);
    case 'skipped keyboard target': return leader.querySelector('.model-segment').tabIndex = -1;
    case 'stale root bar': return split.querySelector('.project-role-fill').style.width = '50%';
    case 'stale share': return split.querySelector('.project-role-cost-share').textContent = '50.0%';
    case 'wrong grouped amount':
      return mix.querySelector('.model-mix-row:last-child .model-mix-fill')
        .setAttribute('aria-label', 'Other, 100,000 tokens, $0.4400');
    case 'wrong total': return rows[0].cells[8].textContent = '$0.0700';
    case 'swapped dollars': {
      const a = rows[0].cells[8], b = rows[1].cells[8];
      [a.textContent,b.textContent] = [b.textContent,a.textContent];
      return;
    }
    case 'wrong model width': return mix.querySelector('.model-mix-fill').style.width = '33%';
    case 'wrong segment width': return leader.querySelector('.model-segment').style.width = '40%';
    case 'wrong model price': return document.querySelector('tr.model-summary-row').cells[2].textContent = '$0.1234';
    case 'wrong role price': return leader.querySelector('.project-role-metric-cost').textContent = '$5.00';
    case 'matching incorrect labels':
      cost.querySelector('.model-legend-item:nth-child(3)').lastChild.textContent = 'missing';
      mix.querySelector('.model-mix-row:nth-child(3) .breakdown-bar-label').textContent = 'missing';
      return;
    default: throw Error('unknown failure');
  }
}

// Setup failures and arbitrary Playwright errors must never count as detected faults.
export async function rejectCorruptions(page) {
  const mutations = ['token-selected cost chart','leader omitted','wrong order','skipped keyboard target',
    'stale root bar','stale share','wrong grouped amount','wrong total','swapped dollars','wrong model width',
    'wrong segment width','wrong model price','wrong role price','matching incorrect labels',
    'wrong cache discount','wrong output cost','fabricated role split',
    'hidden partial total','unmarked project','misplaced warning'];
  for (const name of mutations) {
    await page.reload();
    await page.evaluate(corrupt, name);
    await assert.rejects(checkComparisons(page), { code: 'ERR_ASSERTION' }, name);
  }
  await page.reload();
  await page.locator('.comparison-scale-options').evaluate(e => e.style.pointerEvents = 'none');
  page.setDefaultTimeout(1000);
  try {
    await assert.rejects(checkComparisons(page), e => e.name === 'TimeoutError' &&
      e.message.includes('click') && e.message.includes('compare-scale-tokens'));
  } finally { page.setDefaultTimeout(7000); }
  await page.reload();
  await checkComparisons(page);
  return [...mutations,'blocked pointer input'];
}
