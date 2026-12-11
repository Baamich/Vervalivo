//! Установщик Vervalivo для Windows (`setup/main_win.rs`). На Linux и macOS браузер ставится
//! пакетом системы или скриптом (`scripts/linux-install.sh`, `scripts/macos-app.sh`).

#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
#[path = "setup/main_win.rs"]
mod imp;

fn main() {
    #[cfg(windows)]
    imp::main();
    #[cfg(not(windows))]
    {
        eprintln!("vervalivo-setup is for Windows only: see scripts/linux-install.sh and scripts/macos-app.sh");
        std::process::exit(1);
    }
}
