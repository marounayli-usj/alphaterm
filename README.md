<div align="center">

<img src="assets/alphaterm.svg" width="112" alt="alphaterm logo">

# alphaterm

A minimal GPU-rendered terminal for Linux, written in Rust.

[![CI](https://github.com/marounayli-usj/alphaterm/actions/workflows/ci.yml/badge.svg)](https://github.com/marounayli-usj/alphaterm/actions/workflows/ci.yml)
[![Latest release](https://img.shields.io/github/v/release/marounayli-usj/alphaterm)](https://github.com/marounayli-usj/alphaterm/releases/latest)
[![License: MIT or Apache 2.0](https://img.shields.io/badge/license-MIT%20or%20Apache%202.0-blue)](#license)

[Install](#install) · [Keys](#keys) · [Config](#config) · [Profiles](#profiles) · [Development](#development)

<br>

<img src="assets/screenshot.png" width="860" alt="alphaterm with two panes, command blocks and the folder panel">

</div>

<br>

alphaterm is one borderless window with tabs, splits and a thin status bar. It runs on Wayland and X11, is built on top of `alacritty_terminal`, and works without a config file. Windows support is experimental, and macOS is not supported.

It is developed with [Claude Code](https://claude.com/claude-code), and Claude is credited as a co-author on the commits.

## Features

- Tabs and split panes in a borderless window. The tab bar doubles as the title bar: drag it to move the window, double-click it to maximize.
- Command blocks. Each command gets a green, red or blue (running) gutter and a separator. Hover over a block to see its duration, copy its output, or collapse it.
- A folder panel on the right that follows the shell's working directory. Click a folder to `cd` into it, or a file to open it with its default app. The button next to the folder name opens the folder in your file manager (set `file_manager` under `[sidebar]` to pick one).
- The git branch, ahead/behind and change counts in the status bar.
- Ctrl+click on URLs and file paths. `path:line:col` opens in VS Code at that line.
- Inline images (kitty graphics protocol and iTerm2 `imgcat`).
- Tokyo Night colors, JetBrainsMono Nerd Font, and 92% opacity with background blur on KDE Plasma.
- Icons with any font. If the font you pick is not a Nerd Font, alphaterm draws icons from a built-in copy of Symbols Nerd Font, both in its own interface and in program output.

## Install

```sh
./install.sh
```

This builds a release binary to `~/.local/bin/alphaterm` and adds **alphaterm** to the application menu.

<details>
<summary><b>Windows (experimental)</b></summary>

<br>

Download `alphaterm-<version>-setup.exe` from the [latest release](https://github.com/marounayli-usj/alphaterm/releases/latest) and run it. It installs for your user only (no administrator prompt) and adds alphaterm to the Start Menu and to Settings > Apps for uninstalling. The installer is not code-signed yet, so SmartScreen may warn on first run: click **More info**, then **Run anyway**.

On Windows, alphaterm starts PowerShell 7 (`pwsh`), falling back to Windows PowerShell 5.1. Command blocks, folder tracking and silent folder changes come from a PowerShell integration script loaded after your profile. alphaterm runs the script's text directly, so it works with the default execution policy and you do not need to allow scripts. If JetBrainsMono Nerd Font is not installed, alphaterm uses Cascadia Mono or Consolas. Window opacity needs DirectX 12, which alphaterm uses by default on Windows; with `gpu_backend` set to `vulkan` or `gl` the window is opaque. Blur is not implemented on Windows yet.

To build it yourself, cross-compile from Linux with `./build-windows.sh` (needs `mingw-w64-gcc` and `rustup target add x86_64-pc-windows-gnu`). This puts `alphaterm.exe` and `install.ps1` in `dist/windows/`, plus the setup wizard if NSIS is installed (`sudo apt install nsis`).

</details>

## Keys

Press <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>/</kbd> (or the **Shortcuts** button in the status bar) to see every shortcut inside the app.

### Tabs and windows

| Keys | Action |
| --- | --- |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>T</kbd> / <kbd>Q</kbd> | New tab / close tab |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>Right</kbd> / <kbd>Left</kbd> | Next / previous tab |
| <kbd>Alt</kbd>+<kbd>1</kbd>…<kbd>9</kbd> | Go to tab |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>.</kbd> / <kbd>,</kbd> | Move tab right / left |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>1</kbd>…<kbd>9</kbd> | New tab with a profile (1 is Default, then the profiles in file order) |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>N</kbd> | New window |

### Panes

| Keys | Action |
| --- | --- |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>Enter</kbd> | Split the focused pane (picks the longer side) |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>\\</kbd> | Split side by side |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>]</kbd> / <kbd>[</kbd> | Next / previous pane |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>W</kbd> | Close pane |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>B</kbd> | Toggle the folder panel |

### Text and scrolling

| Keys | Action |
| --- | --- |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>C</kbd> / <kbd>V</kbd> | Copy / paste |
| <kbd>Shift</kbd>+<kbd>Insert</kbd> | Paste the primary selection |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>Z</kbd> / <kbd>X</kbd>, <kbd>Ctrl</kbd>+<kbd>Up</kbd> / <kbd>Down</kbd> | Jump to the previous / next prompt |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>G</kbd> | Copy the last command's output |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>Up</kbd> / <kbd>Down</kbd> / <kbd>PageUp</kbd> / <kbd>PageDown</kbd> / <kbd>Home</kbd> / <kbd>End</kbd> | Scroll |
| <kbd>Shift</kbd>+<kbd>PageUp</kbd> / <kbd>PageDown</kbd> | Scroll |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>=</kbd> / <kbd>-</kbd> / <kbd>Backspace</kbd> | Font bigger / smaller / reset |

### Config and profiles

| Keys | Action |
| --- | --- |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>F2</kbd> / <kbd>F5</kbd> | Edit / reload the config |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>P</kbd> | Next profile |

### Mouse

Drag to select (double-click selects a word, triple-click a line). The selection is copied to the primary selection, and middle-click pastes it. Hold Shift to select inside apps that capture the mouse (vim, htop).

<details>
<summary><b>Folder panel and drag and drop</b></summary>

<br>

Clicking a folder in the panel changes directory without printing a `cd` command: the prompt is redrawn in place with the new folder, and anything you had half-typed is put back. (This needs the bash integration; without it, a visible `cd` is typed instead.) Folders are locked while a program is running in the focused pane.

Drag a text file from the panel onto a terminal to open it in an editor there (nano by default; set `editor` under `[sidebar]`, or `$EDITOR`). If that terminal is busy, the file opens in a new tab. Dragging a folder onto a terminal changes into it.

</details>

## Config

`~/.config/alphaterm/config.toml` is optional. `alphaterm --print-config` prints every option with its default, and [`config.example.toml`](config.example.toml) shows a commented copy. The file reloads automatically when you save it.

## Profiles

A profile is a named set of settings layered over the rest of the config: a theme and font for presenting, a different shell for work, the folder panel hidden for focus. Define them under `[profiles.<name>]`. A profile can set any option, plus `theme` for one of the built-in themes:

```toml
profile = "Work"            # the profile new windows start with

[profiles.Work]
theme = "Gruvbox"
font = { size = 13.0 }
shell = { program = "/bin/zsh" }

[profiles.Present]
theme = "GitHub Light"
font.size = 18.0
window = { opacity = 1.0, blur = false }
sidebar.visible = false
```

`alphaterm --profile NAME` starts a window with a profile without changing the default, and `alphaterm --list-profiles` lists them. Colors, fonts, the cursor and the folder panel switch right away. The shell and scrollback apply to panes opened afterwards.

<details>
<summary><b>Managing profiles from the appearance panel</b></summary>

<br>

You don't need to edit the file to manage profiles. The appearance panel (the gear in the tab bar, or click the profile name in the status bar) does it all:

- Click a profile to switch to it, or press Ctrl+Shift+P to cycle through them.
- **+ New** saves the current look as a new profile.
- **Name** renames the active profile (Enter or click away to save, Escape to cancel), and **Delete** removes it after a second click.
- **Shell** sets the program new tabs start (leave it empty for the default), and **Folders** shows or hides the folder panel.

While a profile is active, everything changed in the panel is saved into its section and the base settings are left alone. With **Default** selected, the panel edits the base settings.

</details>

<details>
<summary><b>Tabs with their own profile</b></summary>

<br>

The arrow next to the + button lists Default and every profile. Picking one (or pressing Ctrl+Shift+1 … 9) opens a new tab with that profile, while the rest of the window keeps its own. Such a tab has the profile's colors, font, cursor and shell, and its title starts with the profile's name. Splitting it keeps the profile. A shell setting that isn't a file is run as a command line, so `program = "ssh my-box"` gives a profile that opens straight into a server. Edits to a profile show up in the tabs opened with it, and if the profile is deleted those tabs go back to following the window.

</details>

## Shell integration

For bash, alphaterm starts the shell with `--rcfile`, pointing at a small script that first sources your `~/.bashrc` and then adds OSC 133 prompt marks and OSC 7 directory reports. Your dotfiles are not modified. To turn it off, set `integration = false` under `[shell]`.

## Development

```sh
cargo run                 # debug build (dependencies are optimized, so it stays fast)
cargo test
cargo fmt                 # CI checks formatting (settings in rustfmt.toml)
cargo clippy --all-targets -- -D warnings
```

Builds with the `test-harness` feature can be driven by environment variables, which is handy for checking a change without touching the keyboard. For example, this types a command, waits, and saves a screenshot of the window:

```sh
ALPHATERM_TEST_INPUT='ls --color\r' ALPHATERM_SCREENSHOT=/tmp/shot.png \
  cargo run --features test-harness
```

See `src/app/test_harness.rs` for the scripted steps (splits, tabs, clicks, typing). Normal builds ignore these variables. Read [CONTRIBUTING.md](CONTRIBUTING.md) before opening a pull request.

<details>
<summary><b>Publishing a release</b></summary>

<br>

Pushing a version tag publishes a release: GitHub Actions runs the tests, builds the Windows setup wizard and attaches it to a new GitHub Release. Set `version` in `Cargo.toml`, commit, then push a matching tag (`git tag v0.2.0 && git push origin v0.2.0`). The release fails if the tag and `Cargo.toml` disagree.

</details>

## License

Licensed under either of [Apache License 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT), at your option.

The binary includes Symbols Nerd Font (`assets/fonts/`), distributed by the Nerd Fonts project under the [MIT license](assets/fonts/SymbolsNerdFont-LICENSE). The icon sets inside it keep their own licenses, listed in the Nerd Fonts [license audit](https://github.com/ryanoasis/nerd-fonts/blob/master/license-audit.md).
