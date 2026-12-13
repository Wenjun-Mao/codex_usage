"""Script-disabled immediate hover/focus and compact time-axis acceptance."""
import argparse
from contextlib import nullcontext
from datetime import datetime, timedelta
import json
from pathlib import Path
from zoneinfo import ZoneInfo

from playwright.sync_api import sync_playwright

from codex_usage.report_usage_breakdown_chart import plot
from preview_breakdown_layouts import document
from verification.visual_cases import identity
from verification.visual_evidence import VisualEvidence
from verification.hover_observation import observe_input, observe_keyboard, prepare_pointer
from verification.hover_measurements import HoverMeasurements, STRICT, disposition, observation_schema, validate_measurements
from release.latency_context import LOCAL, runtime_context, validate_context


def chart(zone_name, *, days=1, metric="cost", dst=False):
    zone = ZoneInfo(zone_name)
    start = datetime(2026, 11, 1, tzinfo=zone) if dst else datetime(2026, 10, 10, tzinfo=zone)
    end = start + timedelta(days=days)
    span = (end.timestamp()-start.timestamp()) / 3
    intervals = [(start.timestamp()+i*span, start.timestamp()+(i+1)*span) for i in range(3)]
    values = [{"gpt-6-astra": 74.19778399999994, "gpt-6.1-sol": 17.814169600000003,
        "gpt-6-luna": .000001} for _ in intervals]
    if metric == "tokens":
        values = [{"gpt-6-astra": 139030000, "gpt-6.1-sol": 278050000,
            "gpt-6-luna": 1} for _ in intervals]
    point = {"timestamp": start.isoformat(), "plan": "pro", "limit_id": "codex",
        "slot": "primary", "duration_minutes": 10080, "used_percent": 10,
        "resets_at": int((start+timedelta(days=7)).timestamp()), "reset_credits": None,
        "provenance": "synthetic", "_boundary": True}
    return plot(values, metric=metric, labels=list(values[0]),
        links=["command:codexUsage.navigateBreakdown?issued=" + str(i) for i in range(3)],
        intervals=intervals, timezone=zone, bucket_labels=[
            datetime.fromtimestamp(a, zone).strftime("%Y-%m-%d %H:%M %z") for a, _ in intervals],
        account_points=[point, {**point, "timestamp": datetime.fromtimestamp(
            start.timestamp()+span/2, zone).isoformat()}], account_overlay="weekly")


def main(diagnostic_document=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, default=Path("output/playwright/breakdown-hover"))
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=True)
    evidence = {"synthetic_only": True, "script_disabled": True, "views": []}
    if diagnostic_document is not None:
        evidence.update(diagnostic_only=True, qualification_eligible=False)
    timing = runtime_context() if diagnostic_document is None else dict(LOCAL)
    origin = {**(timing["origin"] or {}), "job_key": "visual"} if timing["execution"] == "hosted" else None
    policy = validate_context(timing, source=timing["source"], origin=origin)
    with VisualEvidence(args.output, "hover", synthetic_only=diagnostic_document is None) as audit, sync_playwright() as playwright:
        measurements = HoverMeasurements(policy=policy)
        audit.data.update(observation_contract=observation_schema(policy), observations=measurements.rows, timing_context=timing)
        for engine in ("chromium", "webkit", "firefox"):
            limit = 2.0 if policy != STRICT and engine == "webkit" else .25
            browser = getattr(playwright, engine).launch()
            context = browser.new_context(java_script_enabled=False)
            page = context.new_page()
            try:
                for scenario, kwargs in (("single-day", {}), ("multi-day", {"days": 7}),
                    ("dst", {"dst": True}), ("tokens", {"metric": "tokens"})):
                    for theme in ("night", "day"):
                        path = args.output / f"{scenario}-{theme}.html"
                        contents = document(chart("America/Toronto", **kwargs), theme)
                        path.write_text(contents)
                        audit.document(f"{scenario}-{theme}", contents)
                        for width in (1440, 760, 360):
                            with audit.case(page, identity(engine, scenario, theme, width)):
                                page.set_viewport_size({"width": width, "height": 900})
                                page.goto(path.resolve().as_uri())
                                scope = (diagnostic_document(page, identity(engine, scenario, theme, width))
                                    if diagnostic_document is not None else nullcontext())
                                with scope:
                                    assert page.locator("script").count() == 0
                                    assert page.locator("svg rect title").count() == 0
                                    assert page.locator(".ub-time-axis .ub-tick br").count() <= 5
                                    durations = []
                                    targets = page.locator(".ub-hover-target")
                                    for index in range(3):
                                        record = measurements.recorder(identity(engine, scenario, theme, width), index)
                                        page.evaluate("document.activeElement.blur()")
                                        target = targets.nth(index)
                                        hit = target.locator(".ub-hover-hit")
                                        assert hit.get_attribute("title") == ""
                                        tooltip = page.locator(".ub-hover-bucket").nth(index).locator(".ub-hover-tooltip")
                                        handle = tooltip.element_handle()
                                        assert handle is not None
                                        point = prepare_pointer(page, hit, handle)
                                        durations.append(observe_input(page, handle,
                                            lambda: page.mouse.move(point["x"], point["y"]),
                                            visible=True, phase="hover", record=record, limit=limit))
                                        text = tooltip.inner_text()
                                        assert "74.197783" not in text and "e+" not in text
                                        assert "$74.20" in text if scenario != "tokens" else "139.03 M tokens" in text
                                        # Inspect layout after the timed visibility observation.
                                        assert tooltip.evaluate("""e => [...e.querySelectorAll('.ub-hover-row')].every(row => {
                                            const name = row.children[1], value = row.querySelector('strong');
                                            const n = name.getBoundingClientRect(), v = value.getBoundingClientRect();
                                            const tip = e.getBoundingClientRect(), line = parseFloat(getComputedStyle(name).lineHeight);
                                            return n.height <= line + 1 && v.width >= value.scrollWidth - 1 &&
                                                v.bottom <= innerHeight && v.bottom <= tip.bottom + 1;
                                        })"""), (engine, scenario, theme, width, text)
                                        assert target.get_attribute("href").endswith("issued=" + str(index))
                                        assert tooltip.evaluate("e=>{const b=e.getBoundingClientRect(),p=e.closest('.ub-scroll').getBoundingClientRect();return b.left>=p.left-1&&b.right<=p.right+1&&e.scrollWidth<=e.clientWidth+1}"), (engine, scenario, width, text)
                                        observe_input(page, handle, lambda: page.mouse.move(0, 0),
                                            visible=False, phase="hide", record=record, limit=limit)
                                        observe_keyboard(page, handle, targets, index, record=record, limit=limit)
                                        if index < 2:
                                            page.keyboard.press("Tab")
                                            assert targets.nth(index+1).evaluate("e=>e===document.activeElement")
                                    # Account marks keep native hit testing above the usage plot.
                                    for point in page.locator(".ub-account-point").all():
                                        assert point.evaluate("e=>{const r=e.getBoundingClientRect();return document.elementFromPoint(r.x+r.width/2,r.y+r.height/2)===e}")
                                    axis = page.locator(".ub-time-axis")
                                    assert axis.evaluate("e=>[...e.querySelectorAll('.ub-tick>span')].every(t=>t.querySelectorAll('br').length<=1)")
                                    assert page.locator(".ub-time-context").inner_text().count("America/Toronto") == 1
                                    if engine == "chromium" and width in (1440, 360):
                                        page.locator("main").screenshot(path=str(args.output / f"{scenario}-{theme}-{width}.png"))
                                    evidence["views"].append({"engine": engine, "scenario": scenario,
                                        "theme": theme, "width": width, "hover_seconds": durations,
                                        "timing_disposition": disposition(policy, engine),
                                        "tooltip_contained": True,
                                        "account_hit_preserved": True})
            finally:
                context.close()
                browser.close()
        audit.data["observation_summary"] = validate_measurements(audit.data, policy=policy)
    (args.output / "evidence.json").write_text(json.dumps(evidence, indent=2) + "\n")
    print(json.dumps({"views": len(evidence["views"]), "script_disabled": True}))


if __name__ == "__main__":
    main(diagnostic_document=globals().get("diagnostic_document"))
