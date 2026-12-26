#![forbid(unsafe_code)]

fn main() {
    agendar_materialize::allow_downloads();
    std::process::exit(run());
}

#[cfg(windows)]
fn run() -> i32 {
    const STACK_BYTES: usize = 8 * 1024 * 1024;
    std::thread::Builder::new()
        .stack_size(STACK_BYTES)
        .spawn(agendar_cli::run)
        .expect("start the command thread")
        .join()
        .unwrap_or(101)
}

#[cfg(not(windows))]
fn run() -> i32 {
    agendar_cli::run()
}
