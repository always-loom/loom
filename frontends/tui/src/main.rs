#[tokio::main]
async fn main() -> std::process::ExitCode {
    if let Some(code) = loom_core::run_sandbox_worker() {
        std::process::exit(code);
    }
    match loom_tui::run().await {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("loom-tui: {error}");
            std::process::ExitCode::FAILURE
        }
    }
}
