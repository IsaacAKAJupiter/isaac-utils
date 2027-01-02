# Isaac Utils

A collection of utilities made by and for Isaac (and maybe others).

## Current Utilities

- Unix/Epoch time conversions. Unix -><- Human readable.
- Copy current unix time in seconds and milliseconds.
- Highlight unix timestamp and use shortcut to popup small window with human readable version.
- Generate UUIDs versions 1, 3, 4, 5, 6, 7. With the ability to store a common namespace for 3/5.
- Send text, files and folders to other computers and Android phones that run the app, and back, encrypted. They find each other on the local network, and pair once with a PIN. For phones, get the [companion app](companion/README.md), which can also take a picture and put it on the computer's clipboard.
- Cast a Windows or Linux PC's screen or sound to an Android phone or TV, using the [companion app](companion/README.md). On Linux, this [may need more packages](docs/casting-on-linux.md).
- Look up what's on the screen with Google Lens, such as an actor in a film. It takes a picture of the screen, lets you crop it, copies it and opens Google Lens, where you paste it yourself. The app never sends the picture, and Google gets it once you paste it. On Linux, the desktop first saves the picture as a file, which the app deletes right away.

## Actions

Some tools have actions, which are in the tray menu. They can also be run from the command line:

```sh
isaac-utils --action unix-popup
```

| Action | What it does |
|---|---|
| `unix-popup` | Shows the highlighted unix timestamp as a date. |
| `cast-pause` | Pauses or resumes casting. |
| `cast-stop` | Stops casting. |
| `lens-search` | Takes a picture of the screen to search with Google Lens. |

This starts the app if it isn't running yet. On Wayland the shortcuts set in the app don't work, so add a shortcut with this command in your desktop's keyboard settings instead. For the AppImage, use its full path in place of `isaac-utils`.

## Updating packages

Only use releases that are at least 7 days old. pnpm enforces this (`minimumReleaseAge` in `pnpm-workspace.yaml`), but Cargo and Gradle do not, so check the dates of what they use.

## Testing

Run `cargo test --workspace` in `src-tauri`. On Windows, this also casts the PC's screen and sound to a stand-in for a phone, so it needs a monitor, a graphics card and a network. On Linux it does too, and the desktop has to share its screen without asking, so leave it out with `--exclude cast` on a normal one.

To only test exchanging things with other devices, which is quick and works anywhere, run `cargo test -p link`. To do that without the app, run `cargo run -p link --example console -- <settings file> <folder for received files>`, and type commands such as `{"do":"look","on":true}`. `Command` in `src-tauri/link/src/link.rs` has them all.

To cast without opening the app, run `cargo run -p cast --example console -- <settings file> <file with the paired devices>`, and type commands such as `{"do":"state"}`. `Command` in `src-tauri/cast/src/caster.rs` has them all.

## Building

This is a rough draft for local building requirements. Also does not include the certificate that `pnpm build` is looking for.

### Windows

- Install rust, node, pnpm, and CMake.
- Install the Visual Studio Build Tools with "Desktop development with C++".
- Run `pnpm i`.
- Run `pnpm build`.

### Linux

- Note, you may need to use `pnpm build:nostrip` instead of `pnpm build` for linux due to the AppImage error which is due to [this issue](https://github.com/linuxdeploy/linuxdeploy/issues/272).

#### Fedora

- Install rust, node, and pnpm.
- Run `pnpm i`.
- Install dependencies.
  - `sudo dnf check-update`
  - `sudo dnf install webkit2gtk4.0-devel openssl-devel curl wget file libappindicator-gtk3-devel librsvg2-devel cmake gstreamer1-devel gstreamer1-plugins-base-devel javascriptcoregtk4.1-devel libsoup3-devel webkit2gtk4.1-devel`
  - `sudo dnf group install "C Development Tools and Libraries"`
- Run `pnpm build`.

#### Debian

- Install rust, node, and pnpm.
- Run `pnpm i`.
- Install dependencies.
  - `sudo apt update`
  - `sudo apt install libwebkit2gtk-4.0-dev build-essential curl wget file libssl-dev libgtk-3-dev libayatana-appindicator3-dev librsvg2-dev cmake libgstreamer1.0-dev libgstreamer-plugins-base1.0-dev`
- Run `pnpm build`.
