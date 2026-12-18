//! Offline smoke test for a local file. Requires the project .venv and an
//! explicit PLAYWRIGHT_BROWSERS_PATH pointing to preinstalled Chromium.
//! cargo test -p usage-cli --test commands export_ui -- --ignored
use super::*;
use std::{path::Path, process::Command};

#[test]
#[ignore = "macOS offline browser with explicit Playwright browser installation"]
fn local_tabs() {
    let f = Fixture::new();
    let root = f.home.parent().unwrap();
    moved(&f);
    f.seed("second-root-123456", "/repo/second", 150, true);
    let path = root.join("usage.html");
    f.ok(&[
        "report",
        "--range",
        "all",
        "--output",
        path.to_str().unwrap(),
    ]);
    let repo = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(3)
        .unwrap();
    let install =
        std::env::var_os("PLAYWRIGHT_BROWSERS_PATH").expect("explicit browser installation");
    let policy = format!(
        "(version 1)(allow default)(deny network*)(deny file-write*)(allow file-write* (subpath {}) (literal \"/dev/null\"))",
        json!(root)
    );
    let result=Command::new("/usr/bin/sandbox-exec")
        .env_clear().current_dir(root).env("HOME",root).env("TMPDIR",root)
        .env("PLAYWRIGHT_BROWSERS_PATH",install)
        .arg("-p").arg(policy).arg(repo.join(".venv/bin/python"))
        .args(["-I","-B","-c",r#"
from pathlib import Path
from playwright.sync_api import sync_playwright

with sync_playwright() as pw:
    browser = pw.chromium.launch(args=['--disable-background-networking','--disable-sync',
        '--no-first-run','--no-proxy-server','--disable-extensions','--use-mock-keychain'])
    try:
        for width in (390, 1440):
            page = browser.new_page(viewport={'width':width,'height':900}, offline=True, java_script_enabled=False)
            page.set_default_timeout(3000)
            page.goto(Path('usage.html').resolve().as_uri())
            def check_width(tab):
                width_px=page.evaluate("document.documentElement.scrollWidth")
                if width_px>width:
                    details=page.evaluate("""Array.from(document.querySelectorAll('main *'))
                        .filter(e=>e.scrollWidth>e.clientWidth && e.clientWidth>0 &&
                            getComputedStyle(e).overflowX==='visible')
                        .slice(0,8).map(e=>[e.className, e.clientWidth, e.scrollWidth])""")
                    raise AssertionError((tab, width, width_px, details))
            usage = page.locator('#report-usage')
            storage = page.locator('#report-task-storage')
            assert usage.is_visible() and not storage.is_visible()
            assert usage.get_by_text('Project Transitions', exact=True).is_visible()
            page.locator('[data-report-view-link=task-storage]').click()
            storage.wait_for(state='visible')
            assert not usage.is_visible()
            assert storage.locator('tr[data-storage-tree-id]').count() == 2
            assert storage.get_by_text('Archived', exact=True).is_visible()
            assert storage.locator('.storage-bar-row').count() == 2
            check_width('storage')
            page.locator('[data-report-view-link=usage]').click()
            usage.wait_for(state='visible')
            assert not storage.is_visible()
            check_width('usage')
            page.emulate_media(media='print')
            assert storage.is_visible() and usage.is_visible()
            page.close()
    finally:
        browser.close()
"#]).output().unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
}
