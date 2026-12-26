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
- Optional: `kubectl` for terminals in pods, `helm` to roll back and uninstall releases, the `buildx` plugin for build history, `trivy` and `hadolint` for checks. **Settings, Tools** shows which were found

## Installation

```bash
curl -fsSL https://raw.githubusercontent.com/salamaashoush/dockside/main/scripts/install.sh | bash
```

This installs the latest release to `/Applications/Dockside.app` on macOS and `~/.local/bin/dockside` on Linux. To pick a version, run `./scripts/install.sh v0.5.0` from a checkout.

Or download it from the [Releases page](https://github.com/salamaashoush/dockside/releases):

| System | File | Install |
|---|---|---|
| macOS, Apple Silicon | `.dmg` | Drag to Applications |
| Any Linux, x86_64 | `.AppImage` | `chmod +x`, then run it |
| Debian, Ubuntu | `.deb` | `sudo dpkg -i Dockside_*_amd64.deb` |
| Arch and relatives | `PKGBUILD` and `.tar.gz` | Put both in one folder, then `makepkg -si` |

## Getting started

Open Dockside. If something it needs is missing, it shows what, with the command that installs it. It can create and start a Colima machine for you; on Linux it uses the Docker that already runs.

Press `Cmd+K` to find anything, or `Ctrl+K` on Linux.

To open containers in the browser by name, as in `http://web.dockside.test`, see [Local DNS](docs/local-dns.md).

## Contributing

[CONTRIBUTING.md](CONTRIBUTING.md) covers building, testing and releasing. [AGENTS.md](AGENTS.md) has the conventions of the code, for people as much as for coding agents.

## License

MIT
