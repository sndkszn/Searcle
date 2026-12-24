#![windows_subsystem = "windows"]
mod logic;
#[cfg(windows)]
mod net;
#[cfg(windows)]
mod win;
#[cfg(windows)]
mod app;

#[cfg(windows)]
fn main() {
    app::run();
}

#[cfg(not(windows))]
fn main() {
    eprintln!("Windows only");
}
