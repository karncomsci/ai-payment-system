use std::process::ExitCode;

use infrastructure::config::Config;

fn main() -> ExitCode {
    match Config::from_env() {
        Ok(_config) => {
            eprintln!("MCP server scaffold: mock configuration validated");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
