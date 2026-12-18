use std::process::ExitCode;
fn main() -> anyhow::Result<ExitCode> {
    let rc = usage_agent::run(
        codex_usage_native::Collector::default(),
        std::env::args_os().collect(),
    )?;
    Ok(ExitCode::from(u8::try_from(rc)?))
}
