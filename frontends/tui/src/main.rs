#[tokio::main]
async fn main() -> std::process::ExitCode {
    if let Some(code) = nonius_core::run_sandbox_worker() {
        std::process::exit(code);
    }
    match nonius_tui::run().await {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("nonius-tui: {error}");
            std::process::ExitCode::FAILURE
        }
    }
}
