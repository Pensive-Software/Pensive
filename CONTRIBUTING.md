# Contributing to Pensive

## Setting up your machine

You need four things: Rust, a few system libraries, Git 2.36 or newer, and the source code. After the first build, `cargo run` is all you need.

On Debian or Ubuntu, `script/bootstrap` does steps 1 and 2 for you.

### 1. Install Rust

Follow the instructions at [rustup.rs](https://rustup.rs). This installs `rustup`, which manages Rust versions for you. You don't need to pick a version: the first time you build Pensive, rustup reads `rust-toolchain.toml` and downloads the exact version this project uses.

### 2. Install system libraries

Pensive draws its interface with [GPUI](https://www.gpui.rs), which talks to your operating system's windowing, font and graphics libraries. Rust can't download those, so your package manager installs them.

**Debian / Ubuntu**

```sh
sudo apt install build-essential libfontconfig-dev libxkbcommon-x11-dev mesa-vulkan-drivers
```

| Package | Why |
|---|---|
| `build-essential` | C compiler and linker. Rust doesn't include one on Linux. It uses the system's to link the final program, and a few dependencies compile small C pieces |
| `libfontconfig-dev` | Finds the fonts installed on your system, linked into Pensive at build time |
| `libxkbcommon-x11-dev` | Keyboard layout handling, linked into Pensive at build time. It also installs `libxcb1-dev`, the X11 connection library GPUI links against |
| `mesa-vulkan-drivers` | Vulkan drivers, including a software one, so mocks render on machines without a GPU, such as CI |

Pensive also loads the Wayland or X11 and Vulkan libraries when it starts. Any desktop Linux install already has them.

**macOS**

Run `xcode-select --install` for Apple's Command Line Tools. Full Xcode is only needed to build a release, which compiles the Metal shaders ahead of time.

### 3. Build and run

```sh
git clone https://github.com/inglettronald/Pensive
cd Pensive
cargo run
```

The first build takes a few minutes while it downloads and compiles dependencies. Later builds only recompile what changed.

`cargo run` opens the worktree you last had open. `cargo run <path>...` opens the repositories at those paths and shows the first. Pensive keeps the list of projects opened in `recent.toml` in its state folder, `~/.local/state/pensive` on Linux and macOS.

| Command | What it does |
|---|---|
| `cargo run <path>...` | The app, on real repositories |
| `cargo demo` | The app on the sample projects, so you can click around without real repositories. Settings stay in memory, so it never reads or changes your config folder. `cargo demo -- --mock project/unsaved --size 1280x800` starts on that mock with the window at that size. Ctrl Shift M opens the mock browser, which lists every mock with its thumbnail and opens any of them in the window. |
| `cargo mocks [filter]` | Renders mocks to PNGs in `target/mocks`, without opening a window |
| `cargo mocks --save-baseline` | Renders mocks and keeps a copy, so later runs list the mocks that changed |
| `cargo mocks --matrix <filter>...` | Renders the matching window mocks across window sizes, zooms and densities |

`cargo demo` and `cargo mocks` are aliases in `.cargo/config.toml`. `cargo demo` is `cargo run -p pensive --features demo`: it builds the `pensive` crate with its `demo` feature, which compiles in the sample projects and the mock browser.

### Running in a browser

Pensive also runs in a browser tab, on the sample projects. Install [Trunk](https://trunkrs.dev) once with `cargo install trunk --locked`, then run `trunk serve --config crates/pensive/Trunk.toml` and open http://127.0.0.1:8765. It's a demo build, so Ctrl Shift M opens the mock browser, and http://127.0.0.1:8765/?mock=project/unsaved starts on that mock. Trunk rebuilds and reloads the page when you save. The browser needs WebGPU or WebGL 2.

### The window icon on Linux

On Wayland, a window gets its icon from the desktop entry named after its app id, so a plain `cargo run` shows a generic icon. Run `script/install-desktop-entry` once to install `pensive.desktop` and the icon into `~/.local/share`.

The entry also adds Pensive to your app launcher. The launcher runs `pensive` from your `PATH`, so it only works after `cargo install --path crates/pensive`.

## Where everything comes from

| Piece | What it is | Installed by |
|---|---|---|
| rustup | Installs and switches Rust versions | You, once (step 1) |
| Rust toolchain: `rustc`, `cargo`, `rustfmt`, `clippy` | Compiler, build tool, formatter, linter | rustup, automatically, at the version in `rust-toolchain.toml` |
| Rust libraries such as `gpui` | Code Pensive depends on | cargo, automatically, from [crates.io](https://crates.io) or the Zed Git repo at the versions in `Cargo.lock` |
| System libraries | Your OS's desktop and graphics stack | Your package manager (step 2) |
| Git, 2.36 or newer | Runs every Git command Pensive makes, so it must be on your `PATH` | You, or your package manager. macOS includes it with the Command Line Tools |
| Trunk | Builds Pensive for the browser and serves it | You, with `cargo install trunk --locked` |
| rust-analyzer and tsgo | Language servers for Rust and for JavaScript and TypeScript, which report problems, types and docs in the files you review | Nothing to install: Pensive downloads the release it pins, checks its checksum and keeps it in your user cache folder, under `Pensive/language-servers`. It never runs a server from a project or your `PATH`, since a repository under review could plant one. To keep them somewhere else, pick a Cache folder in Settings, under Storage, and they go in its `language-servers` folder |

## Inspecting dependencies in a debugger

Debug builds keep only line tables for dependencies such as gpui. Backtraces show the file and line of every frame, and a debugger can still break on a line in gpui and step through it. What it can't show is gpui's local variables and types. Once tests are built, this saves about 3 GB in `target/`.

To inspect gpui's variables in a debugger, build with full debug info for every dependency:

```sh
cargo build --profile debug-deps
```

Then point your debugger at `target/debug-deps/pensive` (`pensive.exe` on Windows). The profile builds into its own directory, so switching back to a plain `cargo build` doesn't rebuild anything.

## Running several agents at once

A new Git worktree builds Pensive from scratch: several minutes at full CPU, and about 12 GB in its `target/` folder. When each agent gets a fresh worktree, those builds pile up. `script/worktree` keeps a small pool of worktrees and hands them out again, so a new task starts with a warm build and only recompiles what its branch changed.

```sh
script/worktree claim fix/scroll-jank          # puts a free slot on a new branch from origin/master and prints its path
script/worktree claim fix/scroll-jank my-base  # the same, from another base
script/worktree release <path>                 # frees the slot. The branch and its commits stay
script/worktree list
```

In T3 Code, agents start their threads in slots with the `pooled-thread` skill. It records each slot's thread with `script/worktree own`, so when the pool is full, it can free the slots whose thread was deleted or archived.

Slots live next to your checkout in `pensive-pool/`, four at most. Set `PENSIVE_POOL_DIR` or `PENSIVE_POOL_SIZE` to change either. A slot with uncommitted or untracked files is never handed out or released, so nobody's work gets overwritten. Claiming a branch that already exists picks it up where it left off.

Each slot is locked with `git worktree lock`, so a tool that deletes a worktree along with its task leaves slots alone. To shrink the pool, unlock and remove a slot yourself: `git worktree unlock <path> && git worktree remove <path>`.

### Settings for your machine

`.cargo/local.toml` holds Cargo settings for one machine. Git ignores it, and every pool slot links to the one in your main checkout. Keep it to settings that change how fast Pensive builds, not what it builds, so your builds match CI:

```toml
[build]
rustc-wrapper = "sccache"  # compiles each dependency once for every worktree
```

`.cargo/config.toml` wins where both set a value, so this file can add settings but not change the repo's.

[sccache](https://github.com/mozilla/sccache) needs `cargo install sccache --locked` first. Keep incremental compilation on. sccache can't cache Pensive's own crates, which incremental compilation already rebuilds in seconds, and it caches the dependencies, which are most of a cold build.

Old builds pile up in `target/` folders. [cargo-sweep](https://github.com/holmgr/cargo-sweep) deletes the ones not used for a number of days, for example `cargo sweep --recursive --time 7 ../pensive-pool`.

## Before opening a pull request

CI rejects formatting differences, any compiler or clippy warning, and failing tests. To run the same checks locally:

```sh
script/check
```

`script/check` only covers the platform you run it on. CI builds every pull request on Linux, and all three platforms after each merge to master. To build another platform before merging, add its label to the pull request:

| Label | Add it when the pull request changes |
|---|---|
| `ci:macos` | Keyboard shortcuts, or code behind `cfg(target_os = "macos")` |
| `ci:windows` | File paths and file names, how Pensive runs `git`, the config folder, or code behind `cfg(windows)` |
| `ci:all` | The window frame or title bar, code behind `cfg(unix)` or `cfg(target_os = "linux")`, dependencies in `Cargo.lock`, the CI workflow, or anything you're unsure about |

Adding or removing a label reruns CI with the new set of platforms. Windows skips the mock render test, since its CI runner can't render mocks yet (PEN-24).
