//! One invocation per request. This binary is never a VS Code agent.
fn main() -> std::process::ExitCode {
    std::panic::set_hook(Box::new(|_| eprintln!("private worker aborted")));
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        // SAFETY: this is the single-threaded entry point, before creating files.
        unsafe { libc::umask(0o077) };
        if usage_web::run_private().is_ok() {
            return std::process::ExitCode::SUCCESS;
        }
    }
    eprintln!("private worker refused the request");
    std::process::ExitCode::FAILURE
}
