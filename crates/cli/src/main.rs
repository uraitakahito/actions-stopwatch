//! actions-stopwatch の CLI（`actions-stopwatch`）。使い方は `actions-stopwatch --help`。
use std::process::ExitCode;

use actions_stopwatch_cli::{Cli, run};
use clap::Parser;
use time::{OffsetDateTime, UtcOffset};

fn main() -> ExitCode {
    // 手元の時差は、糸が 1 本の内（runtime を作る前）に読む（time の local-offset は、糸がいくつもあると読めない）。
    let offset = UtcOffset::current_local_offset().unwrap_or(UtcOffset::UTC);
    let cli = Cli::parse();
    for warning in cli.warnings() {
        eprintln!("actions-stopwatch: {warning}");
    }
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(r) => r,
        Err(e) => {
            eprintln!("actions-stopwatch: runtime を作れない: {e}");
            return ExitCode::FAILURE;
        }
    };
    let outcome = runtime.block_on(run(cli, OffsetDateTime::now_utc(), offset));
    print!("{}", outcome.shown);
    match outcome.error {
        None => ExitCode::SUCCESS,
        Some(e) => {
            eprintln!("actions-stopwatch: {e}");
            ExitCode::FAILURE
        }
    }
}
