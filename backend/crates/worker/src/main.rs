use std::{env, error::Error, fs, thread};

use infrastructure::config::Config;

fn main() -> Result<(), Box<dyn Error>> {
    Config::from_env()?;
    if env::args().nth(1).as_deref() == Some("--check-config") {
        return Ok(());
    }

    if let Some(path) = env::var_os("WORKER_READY_FILE") {
        fs::write(path, b"ready\n")?;
    }

    loop {
        thread::park();
    }
}
