#![forbid(unsafe_code)]

use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    let code = pristine::cli::main::run(&args);
    ExitCode::from(code as u8)
}
