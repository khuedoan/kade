# Kade

**[Features](#features) • [Get Started](#get-started) • [Documentation](#documentation)**

Kade is an open-source terminal multiplexer and application platform.
You can run scripts, launch jobs and control terminals on your own machines.
You can start a build on your workstation, close your laptop and check the result from another computer.

> **What is a terminal multiplexer?**
>
> It lets you use several terminals in one window.
> With Kade, the shells keep running on their host when you close the window.

## Overview

You can use Kade on a single computer.
You can also open terminals on another Linux or macOS computer alongside your local ones.

![Kade on Linux with the workspace guide open in two terminal panes](assets/panes.png)

You can [search the output and preview a file](how-to/output.md) without leaving the terminal.

### Features

- [x] [Sessions, tabs and split panes](concepts/workspaces.md)
- [x] [Floating terminals](how-to/panes.md)
- [x] [Remote access from multiple computers](how-to/connect.md)
- [x] [Session recovery after a host restart](concepts/recovery.md)
- [x] [File previews and transfers](how-to/output.md)
- [x] [Custom shortcuts](how-to/configure.md) and [color schemes](reference/themes.md)
- [x] [Program activity and notifications](reference/activity.md)

## Get Started

- [Install Kade](getting-started/installation.md)
- [Configure your first terminal](getting-started/configuration.md)
- [Check platform support](reference/installation.md)
- [Create your first workspace](getting-started/first-workspace.md)
- [Run your first job on a host](getting-started/hosted-job.md)

## Documentation

- [Keyboard shortcuts](reference/default-keymaps.md)
- [Configuration](reference/configuration.md)
- [Command-line interface](reference/cli.md)
- [Lua functions](reference/lua.md) and [workspace events](reference/events.md)
- [Device access](reference/device-access.md) and [privacy](reference/privacy.md)
- [Architecture](reference/architecture.md)
- [Build the documentation](reference/development/build.md#documentation)

## Acknowledgements

- A majority of Kade's architecture, features, and UI are inspired by [Rex](https://www.superlogical.com/rex).
  It's the reason I built Kade in the first place.
  I love using Rex, but it's not open source,
  and my terminal is such a core part of my work that I don't wanna use proprietary software
  (besides I wanna customize the internals).
- Some layout algorithms are inspired by [Kitty](https://sw.kovidgoyal.net/kitty/layouts/),
  [bspwm](https://github.com/baskerville/bspwm), [dwm](https://dwm.suckless.org/), and [Zellij](https://zellij.dev/).

## License

Kade is licensed under the [GNU AGPL v3](https://github.com/khuedoan/kade/blob/master/LICENSE.md). It includes this third-party work.

- [GPUI](https://github.com/zed-industries/gpui) ([Apache-2.0](https://github.com/khuedoan/kade/blob/master/nix/gpui/LICENSE-APACHE))
- [libghostty](https://github.com/ghostty-org/ghostty) (MIT)
- [Lucide](https://lucide.dev) icons ([ISC and MIT](https://github.com/khuedoan/kade/blob/master/crates/desktop/assets/Lucide-LICENSE))
- [Fira Mono](https://github.com/mozilla/Fira) ([OFL-1.1](https://github.com/khuedoan/kade/blob/master/crates/desktop/assets/FiraMono-LICENSE))
- [Fira Code](https://github.com/tonsky/FiraCode) with [Nerd Fonts](https://www.nerdfonts.com) icons ([OFL-1.1](https://github.com/khuedoan/kade/blob/master/crates/desktop/assets/FiraCodeNerdFont-LICENSE))
