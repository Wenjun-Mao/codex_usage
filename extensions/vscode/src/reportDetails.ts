import { icon } from "./reportIcons";

// A native disclosure keeps the help keyboard- and touch-accessible without
// enabling scripts, importing a UI framework, or issuing collector commands.
function disclosure(key: string, title: string, content: string) {
  const id = `cu-${key}`;
  return {
    button: `<button type="button" class="cu-info" popovertarget="${id}" title="${title}" aria-label="${title}">${icon("info")}</button>`,
    panel: `<span class="cu-note" id="${id}" popover="auto" role="dialog" aria-label="${title}">` +
      `<span class="cu-note-head">${title}<button type="button" class="cu-tool" popovertarget="${id}" popovertargetaction="hide" aria-label="Close">${icon("x")}</button></span>` +
      `<span class="cu-note-body">${content}</span></span>`,
  };
}

// Only fold the known plain-text help. Unknown formats stay readable.
const pricingPattern = /<div class="usage-view-context"><div class="muted summary-line">(Usage range: [^<]* \| Pricing table as of [^<]+)<\/div><div class="muted summary-line">(Pricing uses rates effective at each usage event\.[^<]+)<\/div><\/div>(?=<section class="kpis")/;
const helpPattern = /(<h2(?: id="[^"]+")?>)([^<]+)<\/h2><p class="muted(?: section-help)?">([^<]+)<\/p>/g;
const help = new Map([
  ["Project Economics", ["economics", "Turn measures use selected responses"]],
  ["Image Generation", ["images", "Ledger-only image operations."]],
  ["Agent Activity", ["activity", "Responses count positive cumulative-usage deltas"]],
  ["Project Breakdown", ["breakdown", "Root task token usage includes side chats"]],
]);

export function reportDetails(html: string): string {
  // A zero/no-observation cell is not the first measured cost bucket.
  if (html.includes('<div class="heatmap-grid"')) {
    const steps = [1, 2, 3, 4, 5].map(i => `<i class="heat-${i}" aria-hidden="true"></i>`).join("");
    html = html.replace("<h2>Hourly Heatmap</h2>", heading =>
      `<div class="cu-heat-heading">${heading}<span class="cu-heat-key">Lower <span class="for-cost">cost</span><span class="for-tokens">tokens</span> ${steps} Higher <span class="for-cost">cost</span><span class="for-tokens">tokens</span></span></div>`);
  }
  const cost = '<div class="kpi-label">API-Equivalent Cost</div>';
  const note = html.match(pricingPattern);
  if (note && html.includes(cost)) {
    const info = disclosure("pricing", "Pricing and credit estimates", note[1] + "<br><br>" + note[2]);
    html = html.replace(pricingPattern, () => info.panel)
      .replace(cost, () => '<div class="cu-cost">' + cost + info.button + '</div>');
  }
  html = html.replace(helpPattern, (match, heading, text, note) => {
    const rule = help.get(text);
    if (!rule || !note.startsWith(rule[1])) return match;
    const info = disclosure(rule[0], text, note);
    return `<div class="cu-heading">${heading}${text}</h2>${info.button}${info.panel}</div>`;
  });
  const scope = '<p class="muted">Account-wide · unaffected by project and date filters.</p>';
  const heading = '<h2 id="plan-allowance-title">Plan Allowance</h2>';
  if (html.includes(scope) && html.includes(heading)) {
    html = html.replace(scope, "").replace(heading, heading +
      '<span class="cu-scope" title="Unaffected by project and date filters">Account-wide</span>');
  }
  html = html.replace(/(<p class="allowance-pace"><strong title="[^"]+ observed">[^<]+) \(estimated\):<\/strong> (Estimated to run out )?/g,
    (_match, label, runout) => label + ' <span class="cu-estimate">est.</span></strong> ' + (runout ? "Runs out " : ""));
  // Timestamp belongs with the balance observations. Never fold an unavailable or stale status.
  html = html.replace(/(<p>Credits · Current balance · <time [^>]+>[^<]+<\/time><\/p>)(<details><summary>Credit balance captures<\/summary>)/,
    (_match, time, captures) => captures + time);
  return html;
}
