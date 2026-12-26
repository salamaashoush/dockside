# Dockside

A native desktop app for containers, Kubernetes, Colima machines and local AI models.

Built with [GPUI](https://gpui.rs) for a fast, native experience on **macOS (Apple Silicon)** and **Linux (x86_64)**.

> Windows and Intel macOS are not supported.

## Features

**Docker**

- Containers, Compose projects, images, volumes and networks, with everything about each in one place and links between them
- Find images on Docker Hub as you type, pull, tag, push and build them
- Build history: how long each step took, what was cached, and the line of the Dockerfile that failed
- Vulnerabilities of images with Trivy, and hints for Dockerfiles with Hadolint
- Clean up by picking what goes, with how much space that frees

**Kubernetes**

- Several clusters, with workloads, networking, storage, nodes, namespaces and events
- Config maps and secrets edited key by key, without undoing what others changed meanwhile
- Helm releases with their values, objects and history, and rolling back
- Port forwards, rolling restarts, scaling, draining, and adding nodes over SSH

**Machines and models**

- Create and configure Colima machines, and see what they use
- Download and chat with local models through Docker Model Runner or Ollama

**Everywhere**

- One log of all containers or pods, with levels, colors, filters and JSON laid out
- Terminals in tabs and splits, with search through the whole history. Containers without a shell get one beside them
- Browse, edit, upload and download files in containers, volumes and machines
- Processes with their memory and age
- `Cmd+K` (`Ctrl+K` on Linux) finds any resource, page, command or setting
- Containers and machines in the menu bar (macOS)
- Dozens of themes that reload as you edit them

## Requirements

- **macOS 13.0+** on Apple Silicon, or **Linux** with glibc 2.31+
- A Docker runtime:
  - macOS: [Colima](https://github.com/abiosoft/colima) (managed in-app)
  - Linux: native `dockerd` (or Colima)
- `docker` CLI on PATH
- Optional: `kubectl` for terminals in pods, `helm` to roll back and uninstall releases, the `buildx` plugin for build history, `trivy` and `hadolint` for checks. **Check setup** in the app shows what is missing

## Installation

### One-line install (latest release)

```bash
curl -fsSL https://raw.githubusercontent.com/salamaashoush/dockside/main/scripts/install.sh | bash
```

- macOS arm64 → `/Applications/Dockside.app` (quarantine xattr stripped). The privileged `dockside-helper` lives inside `Contents/MacOS/` next to the main app — keep them together.
- Linux x86_64 → `~/.local/bin/dockside` (an AppImage with the helper bundled inside).

Pin a version: `./scripts/install.sh v0.3.1`.

### Manual install

All artifacts on the [Releases page](https://github.com/salamaashoush/dockside/releases) are produced by [`cargo-packager`](https://github.com/crabnebula-dev/cargo-packager):

- **macOS (Apple Silicon)** — `Dockside_X.Y.Z_aarch64.dmg` (drag to `/Applications`) or `Dockside-vX.Y.Z-macos-arm64.zip` (zipped `.app`).
- **Linux (x86_64) AppImage** — `Dockside_X.Y.Z_x86_64.AppImage`. `chmod +x`, run anywhere.
- **Linux (Debian / Ubuntu)** — `Dockside_X.Y.Z_amd64.deb`. `sudo dpkg -i …` auto-installs the polkit policy at `/usr/share/polkit-1/actions/dev.dockside.helper.policy`, so the in-app **Set up Local DNS** step is skipped.
- **Linux (Arch / CachyOS / Manjaro)** — `PKGBUILD` + matching `Dockside-X.Y.Z.tar.gz`. Drop both into the same directory and run `makepkg -si`. Same polkit policy install as `.deb`.

### First-time DNS setup

1. **Settings → Local DNS → Set up Local DNS** — one polkit / Touch ID prompt. Installs the helper to `/usr/local/libexec/dockside-helper` (AppImage / tarball) or recognises the package-installed copy at `/usr/bin/dockside-helper` (`.deb`), registers the system resolver for `*.dockside.test`, trusts the local root CA.
2. **Settings → Local DNS → Drop port from URL** *(optional)* — Linux installs an `nftables` NAT redirect plus a `dockside-port-redirect.service` systemd unit so `http://name.dockside.test/` works without a `:47080` suffix. macOS installs an equivalent `pf` redirect rule. Both persist across reboots and rebuilds.

## Build from source

```bash
git clone https://github.com/salamaashoush/dockside
cd dockside

# One-shot: install Rust + Zig 0.17.1 + system libs for your host
just install-build-deps     # or: bash scripts/install-deps.sh

# Run / build
just run                    # debug
just build-release          # release binary

# Native installers (cargo-packager). Install once: cargo install cargo-packager --locked
just package-macos          # Dockside.app + .dmg
just package-linux          # .deb + .AppImage
```

`scripts/install-deps.sh` auto-detects:

- **macOS**: ensures `brew install pkg-config cmake`, runs `rustup`, downloads pinned Zig
- **Linux**: detects `apt-get` / `dnf` / `pacman` / `zypper` and installs gtk3 + webkit2gtk + libxdo + libappindicator + libxcb + libxkbcommon + openssl + vulkan + alsa development headers, plus Rust + Zig

## Usage

### Starting a Docker runtime

**macOS / Linux (Colima):**

```bash
colima start --cpu 4 --memory 8 --disk 60
# With Kubernetes
colima start --cpu 4 --memory 8 --disk 60 --kubernetes
```

Or via justfile: `just start-colima` / `just start-colima-k8s`.

**Linux (native Docker):** ensure `dockerd` is running and `/var/run/docker.sock` is reachable.

### Running Dockside

```bash
# Run from source
just run

# Run installed binary
dockside

# macOS bundle
open /Applications/Dockside.app
```

## Development

### Prerequisites

- Rust 1.96+
- [Zig](https://ziglang.org/) 0.17.1 (vendored Ghostty C core via `libghostty-vt-sys`)
- [just](https://github.com/casey/just) command runner

`just install-build-deps` installs all of the above.

### Common commands

```bash
just              # list recipes
just check        # fast compile check
just build        # debug build
just test         # run tests
just lint         # clippy
just fmt          # rustfmt
just ready        # run all CI checks
just watch        # cargo-watch loop
```

### Build / package

```bash
just build-release     # release binary
just build-native      # native CPU opts
just package-macos     # macOS .app bundle and .dmg
just install-app       # install bundle to /Applications
```

### Releasing

```bash
just bump patch|minor|major   # bumps Cargo.toml + lock
just release patch            # bump + changelog + commit + tag + push
```

A pushed `vX.Y.Z` tag triggers `.github/workflows/release.yml`, which:

1. Builds macOS arm64 + Linux x86_64
2. Bundles `Dockside.app` (macOS) and `Dockside-vX.Y.Z-linux-x86_64.tar.gz`
3. Generates release notes from `CHANGELOG.md`
4. Creates the GitHub release with both artifacts

## Project structure

```
dockside/
├── crates/core/         # Docker, Kubernetes, Colima, models, logs and files,
│                        # with no dependency on the interface
├── src/
│   ├── bin/             # the privileged helper for local DNS
│   ├── services/        # what the interface asks for, and watching for changes
│   ├── state/           # what is known, and settings
│   ├── terminal/        # terminals, on libghostty
│   └── ui/
│       ├── resource/    # the list and detail screen every resource uses
│       ├── form/        # the dialogs that create things
│       └── docker/, k8s/, machines/, models/, files/, settings/
├── themes/              # bundled themes
├── scripts/             # installing, building and releasing
└── justfile             # tasks
```

A resource is one implementation of the `Resource` trait: its columns, facts, tabs and actions. Lists, filters, menus, the finder and keyboard shortcuts follow from it.

Some tests of `crates/core` need a real engine or cluster and pass without testing anything unless `DOCKSIDE_TEST_DOCKER` or `DOCKSIDE_TEST_KUBECONFIG` is set. They create and delete things, so point them at one that is for testing.

## License

MIT
