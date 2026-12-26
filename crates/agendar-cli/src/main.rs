#![forbid(unsafe_code)]

fn main() {
    agendar_materialize::allow_downloads();
    std::process::exit(agendar_cli::run());
}
