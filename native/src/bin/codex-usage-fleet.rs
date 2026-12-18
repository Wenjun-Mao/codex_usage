fn main() -> anyhow::Result<std::process::ExitCode> {
    codex_usage_native::isolated(usage_fleet::run)
}
