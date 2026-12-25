<h1 align="center">
  <img src="assets/logo.svg" alt="launchctl-tui" width="600">
</h1>

<div align="center">

[![Nix: flake](https://img.shields.io/badge/Nix-flake-5277C3?logo=nixos&logoColor=white)](#with-nix)
[![Homebrew version](https://img.shields.io/badge/dynamic/regex?url=https%3A%2F%2Fraw.githubusercontent.com%2FKristijanZic%2Fhomebrew-tap%2Fmaster%2FFormula%2Flaunchctl-tui.rb&search=download%2Fv(%5B0-9.%5D%2B)&replace=v%241&label=homebrew&logo=homebrew&logoColor=white&color=FBB040)](#with-homebrew)
[![crates.io version](https://img.shields.io/crates/v/launchctl-tui)](https://crates.io/crates/launchctl-tui)
![Platform: macOS](https://img.shields.io/badge/platform-macOS-lightgrey)
[![License: MIT](https://img.shields.io/crates/l/launchctl-tui)](https://github.com/KristijanZic/launchctl-tui/blob/master/LICENSE)

</div>

A fast and simple TUI for macOS launchd services: see what is running,
read plists and logs, start, stop, load or edit services without
remembering `launchctl` syntax. Inspired by
[systemctl-tui](https://github.com/rgwood/systemctl-tui).

![The actions for a service, with an explanation of the highlighted one](assets/screenshots/actions.png)

<pre><img src="assets/screenshots/overview.png" alt="The services, with the details and logs of the selected one" width="360"> <img src="assets/screenshots/logs.png" alt="The logs pane, made larger by dragging its border" width="360"> <img src="assets/screenshots/plist.png" alt="The plist of a service, with its keys in color" width="360"> <img src="assets/screenshots/keybinds.png" alt="The list of keys, grouped by purpose" width="360"> <img src="assets/screenshots/keybinds-filter.png" alt="The list of keys, filtered by what is typed" width="360"></pre>

## Install

You need a Mac.

### With Homebrew

```sh
brew install KristijanZic/tap/launchctl-tui
```

Later, to upgrade or remove it:

```sh
brew upgrade launchctl-tui
brew uninstall launchctl-tui
```

### With Nix

The Nix package is for Apple silicon. If you don't have Nix, install
[Determinate Nix](https://docs.determinate.systems/getting-started/individuals/)
first: download and open its
[macOS package](https://install.determinate.systems/determinate-pkg/stable/Universal),
then open a new terminal.

Install launchctl-tui:

```sh
nix profile add 'https://github.com/KristijanZic/launchctl-tui/archive/master.tar.gz#launchctl-tui'
```

Later, to upgrade or remove it:

```sh
nix profile upgrade --refresh launchctl-tui
nix profile remove launchctl-tui
```

Or try it without installing it:

```sh
nix run https://github.com/KristijanZic/launchctl-tui/archive/master.tar.gz
```

### With home-manager or nix-darwin

Add it to the inputs of your flake:

```nix
inputs.launchctl-tui.url = "https://github.com/KristijanZic/launchctl-tui/archive/master.tar.gz";
```

Use the full address of the archive, as above. This repository uses SHA-256 Git
hashes, which Nix can't read yet, so `github:KristijanZic/launchctl-tui` fails
with "wrong length for hash algorithm 'sha1'".

Then add the overlay and the package to your configuration, where `inputs` has
to be passed to your modules with `extraSpecialArgs` or `specialArgs`:

```nix
{ inputs, pkgs, ... }:
{
  nixpkgs.overlays = [ inputs.launchctl-tui.overlays.default ];

  home.packages = [ pkgs.launchctl-tui ]; # home-manager
  # environment.systemPackages = [ pkgs.launchctl-tui ]; # nix-darwin
}
```

If home-manager uses `useGlobalPkgs`, set the overlay in your nix-darwin
configuration instead.

### With Cargo

To build it yourself, with Rust 1.89 or newer:

```sh
cargo install launchctl-tui --locked
```

Or, with [cargo-binstall](https://github.com/cargo-bins/cargo-binstall), to
download the released program instead:

```sh
cargo binstall launchctl-tui
```

From a copy of the source:

```sh
cargo install --path .
```

To look around without touching launchd, `cargo run --example demo` runs the
same interface on made-up services.

## Use

```sh
launchctl-tui                          # your agents and third-party daemons
launchctl-tui --all                    # Apple's services as well
launchctl-tui --user                   # only your own domains
launchctl-tui --system                 # only the system domain
launchctl-tui --filter failed,disabled # only services in these states
```

Run it as yourself, not with `sudo`: root can't see your own agents.

`?` lists every key: move with `j`/`k` to read what it does, and press `Enter`
to run it. `/` filters the list by description, or by key if you start with `@`.
The ones to know:

| Key | |
|---|---|
| `1` `2` `3` | go to the services, details or logs pane |
| `[` `]` | previous, next tab of the current pane |
| `Enter` | choose an action for the selected service |
| `/` | search the services or, from their pane, the logs |
| `f`, `a` | filter the services, show Apple's |
| `s` `x` `r` | start, stop, restart |
| `b` `B` | load, unload |
| `E` `D` | enable, disable |
| `e` | edit the plist in `$VISUAL` or `$EDITOR` |
| `p`, `t`, `o` | show the plist, switch logs, open the log in `$PAGER` |
| `y`, `Y` | copy the path of the plist, of the log |

The mouse works too: click to select, click a value in the details to copy it,
and drag over the log to copy text. The wheel scrolls without changing the
selected service. Drag the borders between panes to resize them;
their sizes are kept for the next time.

To use your terminal's own selection, hold the key it uses to bypass mouse
reporting (Option in iTerm2, Fn in Terminal, Shift in most others).

## What it does to your system

- Anything that interrupts a service or changes the system domain asks first,
  and shows the exact command.
- Changes to the system domain go through `sudo`, which asks for your password
  itself. launchctl-tui never sees it.
- Apple's services, which System Integrity Protection guards, can be viewed
  but not changed.
- You edit a copy of a plist. It replaces the original only once `plutil`
  accepts it and you confirm.
- The sizes of the panes are kept in
  `~/.local/state/launchctl-tui/layout.json`, or under `$XDG_STATE_HOME`.
  Delete that file to go back to the usual sizes.

## Develop

`nix develop path:.` provides the toolchain.

```sh
cargo test
cargo test -- --ignored   # compare with the real launchd, read-only
nix flake check path:.
```

Tests use captured `launchctl` output and never change a real service.
