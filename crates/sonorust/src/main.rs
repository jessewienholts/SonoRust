//! SonoRust: een Sonos-controller die volledig met toetsenbord en schermlezer te bedienen is.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod files;
mod lang;
mod live;
mod now;
mod own;
mod protect;
mod services;
mod speakers;
mod window;

fn main() {
    let started = wxdragon::main(|_| window::Window::open());
    if started.is_err() {
        std::process::exit(1);
    }
}
