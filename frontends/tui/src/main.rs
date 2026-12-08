#[tokio::main]
async fn main() -> std::process::ExitCode {
    match loom_tui::run().await {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("loom-tui: {error}");
            std::process::ExitCode::FAILURE
        }
    }
}
