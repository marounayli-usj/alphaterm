# alphaterm

A GPU-rendered terminal for Linux (Wayland and X11, made with KDE Plasma in mind), written in Rust on top of `alacritty_terminal`.

- Tabs and split panes in a borderless window. The tab bar doubles as the title bar: drag it to move the window, double-click it to maximize.
- A folder panel on the right that follows the shell's working directory. Click a folder to `cd` into it; click a file to open it with its default app. The button next to the folder name opens the folder in Dolphin (set `file_manager` under `[sidebar]` to use another one).
- A git branch, ahead/behind and change counts in the status bar.
- Command blocks: each command gets a green, red or blue (running) gutter and a separator. Hover over a block to see its duration, copy its output, or collapse it.
- Ctrl+click on URLs and file paths. `path:line:col` opens in VS Code at that line.
- Inline images (kitty graphics protocol and iTerm2 `imgcat`).
- Tokyo Night colors, JetBrainsMono Nerd Font, 92% opacity with KDE blur.

## Install

```sh
./install.sh
```

This builds a release binary to `~/.local/bin/alphaterm` and adds **alphaterm** to the application menu.

### Windows (experimental)

alphaterm builds for Windows and starts PowerShell 7 (`pwsh`), falling back to Windows PowerShell 5.1. Command blocks, folder tracking and silent folder changes come from a PowerShell integration script loaded after your profile. Cross-compile from Linux with `./build-windows.sh` (needs `mingw-w64-gcc` and `rustup target add x86_64-pc-windows-gnu`), then run `install.ps1` from `dist/windows/` on the Windows machine to add it to the Start Menu. Window transparency and blur are not implemented on Windows yet.

## Keys

| Keys | Action |
| --- | --- |
| Ctrl+Shift+T / Ctrl+Shift+Q | New tab / close tab |
| Ctrl+Shift+Right / Left, Alt+1…9 | Next / previous tab, go to tab |
| Ctrl+Shift+. / , | Move tab right / left |
| Ctrl+Shift+Enter | Split the focused pane (picks the longer side) |
| Ctrl+Shift+\\ | Split side by side |
| Ctrl+Shift+] / [ | Next / previous pane |
| Ctrl+Shift+W | Close pane |
| Ctrl+Shift+C / V, Shift+Insert | Copy / paste, paste the primary selection |
| Ctrl+Shift+Z / X, Ctrl+Up / Down | Jump to the previous / next prompt |
| Ctrl+Shift+G | Copy the last command's output |
| Ctrl+Shift+B | Toggle the folder panel |
| Ctrl+Shift+Up / Down / PageUp / PageDown / Home / End, Shift+PageUp / PageDown | Scroll |
| Ctrl+Shift+= / - / Backspace | Font bigger / smaller / reset |
| Ctrl+Shift+F2 / F5 | Edit / reload the config |
| Ctrl+Shift+N | New window |
| Ctrl+Shift+/ | Show all shortcuts (same as the **Shortcuts** button in the status bar) |

Mouse: drag to select (double-click selects a word, triple-click a line). The selection is copied to the primary selection, and middle-click pastes it. Hold Shift to select inside apps that capture the mouse (vim, htop).

Clicking a folder in the panel changes directory without printing a `cd` command: the prompt is redrawn in place with the new folder, and anything you had half-typed is put back. (This needs the bash integration; without it, a visible `cd` is typed instead.) Folders are locked while a program is running in the focused pane.

Drag a text file from the panel onto a terminal to open it in an editor there (nano by default; set `editor` under `[sidebar]`, or `$EDITOR`). If that terminal is busy, the file opens in a new tab. Dragging a folder onto a terminal changes into it.

## Config

`~/.config/alphaterm/config.toml` is optional. `alphaterm --print-config` prints every option with its default. The file reloads automatically when you save it.

## Shell integration

For bash, alphaterm starts the shell with `--rcfile`, pointing at a small script that first sources your `~/.bashrc` and then adds OSC 133 prompt marks and OSC 7 directory reports. Your dotfiles are not modified. To turn it off, set `integration = false` under `[shell]`.

## License

Licensed under either of [Apache License 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT), at your option.
