# SonoRust

An accessible Sonos controller for Windows 11, written in Rust. Everything works from the keyboard and with NVDA.
The app is in Dutch or English, depending on your Windows display language.

[Download the latest version](https://github.com/jessewienholts/SonoRust/releases/latest), start `SonoRust.exe` and
press F1 for the keyboard shortcuts.

## Features

- Choose and group speakers, with volume per speaker or for the whole group.
- See what is playing, with title, artist, station and bitrate.
- See the battery level of a portable speaker, and whether it's charging.
- Play Sonos favorites, playlists, your music library, radio stations and music services such as TuneIn and Spotify.
- Add and remove Sonos favorites, pin music services, and save your own radio streams (PLS, M3U or a web address).
- View and change the queue, shuffle, and change speaker settings such as bass and treble.
- Send the sound of one app or the whole PC to your speakers. Your screen reader stays on the PC.

## Good to know

- Add a music service in the Sonos app first. Some services also need you to sign in once through your browser.
- Settings are stored in `.sonorust` in your user folder. Sign-ins are encrypted for your Windows account, and SonoRust
  never sees your password.
- Set the environment variable `SONORUST_LANG` to `nl` or `en` to choose the language yourself.

## Building

You need Rust, Visual Studio 2022 Build Tools (C++), LLVM, CMake and Ninja. Run `cargo build --release` in a Developer
PowerShell. If the linker can't open its output, set `CARGO_TARGET_DIR` to a folder with a short path.

## Credits

`crates/airtandem-audio` and `crates/airtandem-upnp` come from
[AirTandem](https://github.com/kieranlittle667/airtandem) (MIT, see `licenses/AirTandem-MIT.txt`), with changes for
SonoRust. The music service support follows [SoCo](https://github.com/SoCo/SoCo),
[noson](https://github.com/janbar/noson) and [node-sonos-ts](https://github.com/svrooij/node-sonos-ts).
