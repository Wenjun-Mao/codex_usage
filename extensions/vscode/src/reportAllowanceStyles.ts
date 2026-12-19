// The collector emits the disclosure only for a single fresh weekly limit.
// Keep the original heading, meter and history styles as a complete fallback.
export const allowanceStyles = `
  .report-shell .plan-allowance {
    margin:0 0 24px; padding:16px 20px; border:0; border-radius:7px;
    background:var(--surface); font-size:13px; font-variant-numeric:tabular-nums;
  }
  .allowance-heading h2 { font-size:16px; font-weight:650 }
  .plan-allowance .cu-scope { color:var(--muted); font-size:12px }
  .allowance-heading { justify-content:flex-start; margin-bottom:12px }
  .allowance-credit-balance { margin-left:auto }
  .plan-allowance :is(.allowance-credit-balance,.allowance-pace,.allowance-bucket-summary) { font-size:13px }
  .plan-allowance .allowance-bucket-reset { margin-left:auto; font-size:12px }
  .plan-allowance .allowance-observation { margin:6px 0 12px; font-size:12px }
  .plan-allowance .allowance-pace strong { display:inline-block; min-width:214px; font-weight:550 }
  .cu-estimate { color:var(--muted); font-size:12px; font-weight:400 }
  .allowance-buckets:has(.allowance-bucket + .allowance-bucket) .allowance-pace strong {
    display:block; min-width:0;
  }
  .allowance-history-panel[open]:has(> .allowance-history-load) > summary { display:none }
  .allowance-history-panel > .allowance-history-load { display:inline-block; margin:0 20px 0 0 }
  .allowance-history-panel:has(> .allowance-history-load) > details:not([open]) { display:inline-block }
  .allowance-history-load a { font-weight:550; text-decoration:none }
  .allowance-history-load a:hover { text-decoration:underline }
  .plan-allowance .allowance-bucket meter {
    --accent:var(--cu-root); height:7px; border:0; margin-top:8px; border-radius:3px;
    background:var(--surface-muted);
  }
  .plan-allowance .allowance-bucket meter::-webkit-meter-bar {
    background:var(--surface-muted); transform:scaleY(2);
  }
  .plan-allowance > h3 { font-size:13px; font-weight:600; margin:15px 0 6px }
  .plan-allowance .allowance-economics { padding:9px 0; margin:0 0 12px }
  .allowance-economic { display:flex; align-items:baseline; gap:4px 16px; flex-wrap:wrap }
  .allowance-economic :is(h3,p) { font-size:12px; color:var(--muted); margin:0 }
  .allowance-economic .allowance-value { font-size:22px; font-weight:650; color:var(--text); order:-1 }
  .allowance-economic .allowance-value + p { margin-left:auto }
  .plan-allowance a { color:var(--cu-link) }
  .allowance-history-panel > details > summary { font-size:13px; color:var(--cu-link); font-weight:550 }
  .allowance-history-panel > details > summary::marker { color:var(--muted); font-size:11px }
  .allowance-history-panel > details > summary:hover { text-decoration:underline }

  .report-shell .plan-allowance:has(.cu-week) {
    display:grid; grid-template-columns:minmax(0,1fr) fit-content(40%);
    padding:0; background:none; column-gap:16px;
  }
  .plan-allowance:has(.cu-week) > * { grid-column:1/-1; min-width:0 }
  .plan-allowance:has(.cu-week) > .allowance-buckets { grid-row:1; margin-bottom:16px }
  .plan-allowance:has(.cu-week) > .allowance-heading {
    grid-area:2 / 2; align-self:baseline; margin:0; justify-content:flex-end;
  }
  .plan-allowance:has(.cu-week) .allowance-heading :is(h2,.cu-scope) {
    position:absolute; width:1px; height:1px; overflow:hidden; clip-path:inset(50%);
  }
  .plan-allowance:has(.cu-week) > h3 {
    grid-area:2 / 1; align-self:baseline; margin:0; color:var(--muted); font-size:13px; font-weight:500;
  }
  .plan-allowance:has(.cu-week) .allowance-economics { border-top:0; padding:4px 0 12px }
  .cu-week { border-radius:7px; background:var(--surface); margin:0; padding:0 }
  .cu-allowance {
    display:grid; grid-template-columns:fit-content(180px) minmax(0,1fr) minmax(246px,max-content) 12px;
    align-items:center; gap:24px; padding:16px 19px; color:var(--muted); font-size:12px;
    line-height:1.4; list-style:none; border-radius:7px; font-weight:400;
  }
  .cu-allowance::-webkit-details-marker { display:none }
  .cu-allowance-value, .cu-allowance-track, .cu-allowance-detail { display:grid; gap:3px; min-width:0 }
  .cu-allowance-value { font-size:13px; font-weight:500 }
  .cu-allowance-value strong { color:var(--text); font-size:18px; font-weight:600 }
  .cu-allowance-track { gap:7px }
  .plan-allowance .cu-allowance-track meter { margin:5px 0 0 }
  .cu-allowance-detail strong { font-size:14px; color:var(--text); font-weight:500 }
  .cu-allowance-detail { max-width:300px }
  .cu-allowance-alert { color:color-mix(in srgb,var(--highlight) 75%,var(--text)) }
  .cu-allowance-chevron {
    width:7px; height:7px; transform:rotate(45deg); border-top:1.5px solid; border-right:1.5px solid;
    color:var(--cu-link);
  }
  .cu-allowance:hover { outline:1px solid var(--border) }
  .cu-week[open] .cu-allowance-chevron { transform:rotate(135deg) }
  .cu-week[open] { padding-bottom:14px }
  .plan-allowance .cu-week > :not(summary) { margin-inline:19px }
  .cu-week .allowance-bucket-summary { padding-top:14px; border-top:1px solid var(--border) }
  @media(max-width:720px) {
    .cu-allowance {
      grid-template-columns:minmax(0,1.1fr) minmax(0,1fr) 9px;
      padding:12px 14px; gap:7px 12px;
    }
    .cu-allowance-value { gap:0 }
    .cu-allowance-value strong { font-size:16px }
    .cu-allowance-value, .cu-allowance-detail strong { font-size:12px }
    .cu-allowance-detail { grid-column:1/-1; grid-row:2; gap:2px }
    .cu-allowance-chevron { grid-column:3; grid-row:1 }
    .plan-allowance .cu-week > :not(summary) { margin-inline:14px }
    .plan-allowance .allowance-pace strong { display:block; min-width:0 }
    .plan-allowance .allowance-pace { margin-top:8px }
  }
  @media(max-width:660px) {
    .report-shell .plan-allowance { padding:14px }
    .plan-allowance .allowance-bucket-reset, .allowance-economic .allowance-value + p { margin-left:0 }
    .allowance-history-panel > .allowance-history-load { display:block; margin-bottom:8px }
    .allowance-credit-balance { margin-left:0 }
  }
  @media(max-width:530px) {
    .plan-allowance:has(.cu-week) > .allowance-heading { grid-area:auto / 1 / auto / -1; justify-content:flex-start; margin-bottom:12px }
    .plan-allowance:has(.cu-week) > h3 { grid-area:2 / 1 / 3 / -1 }
    .plan-allowance:has(.cu-week) > .allowance-economics { grid-row:3; margin:0; border:0; padding-bottom:8px }
  }
  @media(forced-colors:active) {
    .cu-week { outline:1px solid ButtonText }
    .plan-allowance .allowance-bucket meter { appearance:auto }
  }
`;
