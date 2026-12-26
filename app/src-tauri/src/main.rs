#![forbid(unsafe_code)]
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    agendar_materialize::allow_downloads();
    agendar_app::run();
}
