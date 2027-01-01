import { reportStamp } from "./reportCalendar";
import { escapeHtml } from "./reportChrome";
import type { ControlState } from "./reportHtml";
import { icon } from "./reportIcons";

// The collector also uses "notice" for empty selections. Leave those, the
// actual KPI coverage figures and unfamiliar markup next to the data.
const ledger = /<div class="notice warning" role="status">(<strong>Incomplete ledger coverage\.<\/strong> [^<]+)<\/div>/;
const pricing = /<p class="notice(?: warn)?">((?:API USD excludes|No price data is available for) [^<]+)<\/p>/g;
const projects = /<p class="notice warning">([^<]+)<\/p>/g;
const quota = /<p class="muted allowance-warning">([^<]*(?:<a (?:href="command:codexUsage.captureNow"|aria-disabled="true")>Capture usage<\/a>[^<]*)?)<\/p>/g;
const images = /(<p class="muted">No recorded image-generation activity was found for this selection\.) (Historical image coverage is incomplete, [^<]+)<\/p>/;

export function warningsFooter(state: ControlState, notes: string[]): string {
  if (state.lastCaptureFailed) {
    const date = new Date(state.lastCaptureAt);
    const time = Number.isFinite(date.getTime()) ? " · " + escapeHtml(reportStamp(date, state.reportScope?.timezone)) : "";
    notes = [`<strong>Capture failed</strong>${time}`, ...notes];
  }
  if (!notes.length) return "";
  const rows = [...new Set(notes)].map(note => `<li>${note}</li>`).join("");
  return `<footer class="cu-warnings" aria-labelledby="cu-warnings-title"><h2 id="cu-warnings-title">${icon("triangle-alert")}Warnings</h2><ul>${rows}</ul></footer>`;
}

const chartIssue = /<p class="ub-note">((?:(?:Weekly|Balance) overlay unavailable:|Conflicting account readings )[^<]+)<\/p>/g;

export function collectUsageWarnings(html: string, state: ControlState, refreshError?: string, charts = "") {
  const notes: string[] = [];
  if (refreshError) {
    notes.push(`<strong>Refresh failed.</strong> ${escapeHtml(refreshError)} <a href="command:codexUsage.refreshDashboard">Retry loading view</a>`);
  }
  function take(_match: string, note: string): string {
    notes.push(note);
    return "";
  }
  const collect = (part: string) => part.replace(ledger, take)
    .replace(pricing, take)
    .replace(quota, (_match, note) => take(_match, `<strong>Plan Allowance.</strong> ${note}`))
    .replace(images, (_match, empty, note) => {
      notes.push(note);
      return empty + "</p>";
    })
    .replace(projects, take);
  const content = collect(html);
  // Only run the general pass on chart data when a collector placed a notice there.
  const tail = charts.replace(chartIssue, (match, note) =>
    take(match, `<strong>Usage &amp; Allowance Breakdown.</strong> ${note}`));
  const issued = tail.includes('class="notice') || tail.includes("allowance-warning") ? collect(tail) : tail;
  return { content, issued, footer: warningsFooter(state, notes) };
}
