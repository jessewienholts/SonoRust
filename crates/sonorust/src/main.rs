//! SonoRust: een Sonos-controller die volledig met toetsenbord en schermlezer te bedienen is.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod instance;
mod lang;
mod live;
mod now;
mod own;
mod protect;
mod rank;
mod services;
mod speakers;
mod update;
mod window;

fn main() {
    if !instance::claim() {
        return;
    }
    update::clean();
    let started = wxdragon::main(|_| window::Window::open());
    if started.is_err() {
        std::process::exit(1);
    }
    update::restart();
}
