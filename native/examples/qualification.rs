//! Synthetic inputs only. This is a development example, never a packaged command.
#[allow(dead_code)]
#[path = "../crates/dashboard/tests/allowance_replacement_fixture.rs"]
mod account;
#[path = "qualification/allowance.rs"]
mod allowance;
#[path = "qualification/breakdown.rs"]
mod breakdown;
#[allow(dead_code)]
#[path = "../crates/cli/tests/common/mod.rs"]
mod cli;
#[path = "qualification/corpus.rs"]
mod corpus;
#[path = "qualification/economics.rs"]
mod economics;
#[path = "qualification/hover.rs"]
mod hover;
#[path = "qualification/identity.rs"]
mod identity;
#[allow(dead_code)]
#[path = "../crates/dashboard/tests/chart_replacement_ledger.rs"]
mod ledger;
#[path = "qualification/overlay.rs"]
mod overlay;
#[path = "qualification/periods.rs"]
mod periods;
#[path = "qualification/screenshots.rs"]
mod screenshots;
#[path = "qualification/speed.rs"]
mod speed;

fn local_report() -> String {
    let f = cli::Fixture::new();
    cli::moved(&f);
    f.seed("second-root-123456", "/repo/second", 150, true);
    let path = f.dir.path().join("usage.html");
    f.ok(&[
        "report",
        "--range",
        "all",
        "--output",
        path.to_str().unwrap(),
    ]);
    std::fs::read_to_string(path).unwrap()
}

fn main() -> anyhow::Result<()> {
    match std::env::args().nth(1).as_deref() {
        Some("local") => print!("{}", local_report()),
        Some("breakdown") => println!("{}", breakdown::cases()?),
        Some("overlay") => println!("{}", overlay::cases()?),
        Some("hover") => println!("{}", hover::cases()?),
        Some("economics") => println!("{}", economics::cases()?),
        Some("speed") => println!("{}", speed::cases()?),
        Some("allowance") => println!("{}", allowance::cases()?),
        Some("screenshots") => println!("{}", screenshots::cases()?),
        Some("verify-corpus") => corpus::verify(std::env::args().nth(2).unwrap().parse()?)?,
        Some(mode @ ("legacy" | "desktop" | "timing")) => {
            corpus::seed(mode, std::env::args().nth(2))?
        }
        Some("identity") => println!("{}", identity::cases()?),
        _ => panic!("unknown synthetic fixture"),
    }
    Ok(())
}
