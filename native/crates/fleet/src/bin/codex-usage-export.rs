use std::process::ExitCode;

fn main() -> ExitCode {
    if usage_fleet::managed_export::run().is_ok() {
        ExitCode::SUCCESS
    } else {
        eprintln!("cannot export saved capture");
        ExitCode::FAILURE
    }
}
