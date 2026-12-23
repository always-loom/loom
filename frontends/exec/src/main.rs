//! Run a single prompt from the command line.
use clap::Parser;
use nonius_exec::ExecArgs;
use std::process::ExitCode;

#[derive(Parser)]
#[command(version, about = "Run a single Nonius turn")]
struct Cli {
    #[command(flatten)]
    args: ExecArgs,
}

#[tokio::main]
async fn main() -> ExitCode {
    if let Some(code) = nonius_core::run_sandbox_worker() {
        std::process::exit(code);
    }
    match Cli::parse().args.execute().await {
        Ok(code) => code,
        Err(error) => {
            eprintln!("nonius-exec: {error}");
            ExitCode::FAILURE
        }
    }
}
