#![forbid(unsafe_code)]

use std::process::ExitCode;

#[cfg(unix)]
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    if args.len() == 2 && args[1] == "--inspect-worker" {
        return match pristine::engine::worker_main() {
            Ok(()) => ExitCode::SUCCESS,
            Err(_) => ExitCode::FAILURE,
        };
    }
    let code = pristine::cli::main::run(&args);
    ExitCode::from(code as u8)
}
