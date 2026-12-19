import { allowanceStyles } from "./reportAllowanceStyles";
import { chartStyles } from "./reportChartStyles";
import { sectionStyles } from "./reportSectionStyles";

export function companionStyle(): string {
  return `<style>
  .report-shell {
    --cu-link:#056c9e; --cu-root:#168276; --cu-amber:#885600;
    --cu-scale:25px;
    padding:0 26px 36px; font-size:13px;
  }
  html[data-codex-theme="night"] .report-shell,
  html[data-codex-theme="auto"] body.vscode-dark .report-shell {
    --cu-link:#8bcaff; --cu-root:#71c9b8; --cu-amber:#e7bd71;
  }
  @media (prefers-color-scheme:dark) {
    html[data-codex-theme="auto"] .report-shell { --cu-link:#8bcaff; --cu-root:#71c9b8; --cu-amber:#e7bd71 }
  }
  body.vscode-high-contrast .report-shell {
    --cu-link:var(--accent); --cu-root:var(--text); --cu-amber:var(--text);
  }
  .cu-sr { position:absolute; width:1px; height:1px; overflow:hidden; clip-path:inset(50%); white-space:nowrap }
  .cu-icon { flex-shrink:0 }
  .report-shell :is(button,a,summary):focus-visible { outline:2px solid var(--cu-link); outline-offset:2px }
  .companion-actions, .companion-actions :is(a,span), .report-header, .report-header a,
  .cu-status, .cu-freshness, .cu-cost, .cu-heading, .cu-note-head {
    display:flex; align-items:center; min-width:0; gap:7px; text-decoration:none;
  }
  .companion-actions, .report-header { font-size:13px; line-height:1.4 }
  .companion-actions {
    position:sticky; z-index:15; top:0; gap:30px; min-height:58px; background:var(--bg);
    border-bottom:1px solid var(--border);
  }
  .cu-name { font-size:16px; font-weight:650; white-space:nowrap }
  .cu-name svg { width:21px; height:21px; stroke-width:3; color:var(--cu-root) }
  .companion-actions .view-switch { align-self:stretch; gap:22px }
  .view-switch a { height:100%; color:var(--muted); font-weight:550; border-block:2px solid transparent }
  .view-switch a[aria-current] { color:var(--text); border-bottom-color:var(--cu-root) }
  .view-switch a:hover { color:var(--text) }
  .cu-global { margin-left:auto }
  .cu-global .primary {
    min-height:34px; padding:0 12px; border-radius:6px; background:var(--cu-link); color:var(--bg);
    font-weight:650; white-space:nowrap;
  }
  .cu-global .primary:hover { background:color-mix(in srgb,var(--cu-link) 82%,var(--text)) }
  .report-header { margin:17px 0 22px; gap:8px; flex-wrap:wrap }
  .report-header h1 { font-size:18px; margin:0 }
  .cu-select {
    max-width:100%; padding:6px 10px; border:1px solid var(--border); border-radius:6px;
    background:var(--surface); color:var(--muted); font-weight:550; overflow-wrap:anywhere;
  }
  .cu-select svg:last-child { width:13px; height:13px }
  .cu-select:hover { border-color:var(--muted); color:var(--text) }
  .cu-status { margin-left:auto; flex-wrap:wrap; gap:6px 18px; font-size:12px; color:var(--muted) }
  .cu-freshness { font-variant-numeric:tabular-nums; overflow-wrap:anywhere }
  .cu-retained { overflow-wrap:anywhere }
  .cu-freshness i { width:7px; height:7px; background:var(--cu-root); border-radius:50% }
  .report-shell :is(.cu-info,.cu-tool) {
    display:inline-flex; align-items:center; justify-content:center; gap:6px;
    cursor:pointer; border:0; color:var(--muted); background:none; font:inherit; padding:0; border-radius:5px;
  }
  .report-shell .cu-tool { width:34px; height:34px; flex-shrink:0 }
  .cu-info { width:22px; height:22px }
  .cu-info svg { width:14px; height:14px }
  .report-shell :is(.cu-info,.cu-tool):hover { background:var(--surface-soft); color:var(--text) }
  .cu-note {
    margin:auto; max-width:min(445px,calc(100% - 32px)); max-height:85vh; padding:16px 20px 21px;
    border:1px solid var(--border); border-radius:8px; background:var(--surface); color:var(--text);
    box-shadow:0 12px 48px #0003; text-align:left; white-space:normal; overflow-wrap:anywhere;
    font:normal 13px/1.55 system-ui,-apple-system,"Segoe UI",sans-serif; text-transform:none;
  }
  .cu-note::backdrop { background:#0004 }
  .cu-note-head { justify-content:space-between; font-size:15px; font-weight:650; margin-bottom:10px }
  .cu-note-head .cu-tool { margin-right:-6px }
  .cu-heading { position:relative; width:fit-content; max-width:100%; z-index:1; gap:5px; margin-bottom:10px }
  .cu-heading h2 { margin:0 }
  .cu-cost { gap:3px; position:relative }
  .cu-cost .cu-info { margin-block:-4px }
  .report-shell .report-view-usage { padding-top:0 }
  .report-shell :is(.kpis,.metric-strip) {
    display:grid; grid-template-columns:minmax(0,1.19fr) minmax(0,1.04fr) minmax(0,1.16fr) minmax(0,1.02fr) minmax(0,1.17fr);
    gap:16px; border:0; margin:0 0 22px;
  }
  .report-shell .kpi, .report-shell .metric-strip div {
    display:block; grid-column:auto; padding:0; min-width:0; border:0;
  }
  .report-shell .kpi-label, .metric-strip div span {
    color:var(--muted); font-size:13px; font-weight:550; text-transform:none;
  }
  .report-shell .kpi-value, .metric-strip div strong {
    display:block; font-size:var(--cu-scale); font-weight:680; font-variant-numeric:tabular-nums; margin:4px 0;
  }
  .kpi-detail { font-size:11.5px; line-height:1.4; overflow-wrap:anywhere }
  ${sectionStyles}
  ${chartStyles}
  ${allowanceStyles}
  .report-shell .notice { padding:8px 11px; font-size:13px; border-left-width:3px }
  .cu-warnings {
    border-top:1px solid var(--border); margin-top:28px; padding-top:18px;
    color:var(--muted); font-size:13px; line-height:1.55; overflow-wrap:anywhere;
  }
  .cu-warnings h2 { display:flex; align-items:center; gap:7px; font-size:15px; color:var(--text) }
  .cu-warnings h2 svg { color:var(--cu-amber) }
  .cu-warnings ul { margin:0; padding:0; list-style:none }
  .cu-warnings li { margin-top:8px }
  .cu-warnings a { color:var(--cu-link) }
  .cu-warnings strong { color:var(--text); font-weight:550 }
  .notice.error { border-color:var(--danger); background:var(--warn-bg,var(--danger-soft)) }
  .notice a { color:var(--cu-link) }
  .report-shell a[aria-disabled="true"] { text-decoration:none; cursor:default; color:var(--muted) }
  @media(max-width:1000px) {
    .report-shell { --cu-scale:21px }
    .report-shell .kpi-label, .report-shell .metric-strip span { font-size:12px }
    .report-shell :is(.kpis,.metric-strip) { gap:16px 10px }
  }
  @media(min-width:751px) and (max-width:1000px) {
    .report-shell .kpis {
      grid-template-columns: minmax(0,1.22fr) minmax(149px,1.14fr) 1fr 1fr 1.08fr;
    }
  }
  @media(max-width:840px) {
    .report-shell { padding-inline:16px; --cu-scale:19px }
    .companion-actions { gap:20px }
    .companion-actions .view-switch { gap:16px }
  }
  @media(max-width:750px) {
    .report-shell :is(.kpis,.metric-strip) { grid-template-columns:repeat(3,minmax(0,1fr)) }
  }
  @media(max-width:660px) {
    .companion-actions { flex-wrap:wrap; gap:4px 10px; padding-top:8px }
    .companion-actions .view-switch { order:1; width:100%; height:36px; gap:22px }
    .report-header { margin:12px 0 16px }
    .cu-status { gap:2px 12px }
    .report-shell :is(.kpis,.metric-strip) { grid-template-columns:repeat(2,minmax(0,1fr)) }
    .report-shell .kpi:last-child, .report-shell .metric-strip div:last-child { grid-column:1/-1 }
  }
  @media(max-width:530px) {
    .cu-status:has(.cu-retained) { width:100%; justify-content:space-between }
    .cu-status .cu-freshness:only-child { margin-block:3px }
    .report-shell { --cu-scale:19px; padding-inline:12px }
    .cu-global .primary { padding-inline:9px; font-size:12px }
    .cu-name { font-size:15px }
    .cu-select { padding-inline:8px; gap:5px }
    .kpi-detail { font-size:11px }
  }
  @media(max-width:380px) {
    .report-shell { --cu-scale:17px }
    .cu-name svg, .cu-global .primary svg { display:none }
    .companion-actions, .companion-actions .cu-global { gap:4px }
  }
  @media(max-width:350px) {
    .report-shell :is(.kpis,.metric-strip) { grid-template-columns:1fr }
  }
  @media(max-height:450px), (max-width:310px) {
    .companion-actions { position:relative }
  }
  @media(forced-colors:active) {
    .cu-global .primary { border:1px solid ButtonText }
    .view-switch a[aria-current] { border-bottom-color:Highlight }
  }
  </style>`;
}
