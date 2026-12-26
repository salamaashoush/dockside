# Local DNS

Every running container gets a name: the container `web` answers at `web.dockside.test`, and the service `web` of the Compose project `shop` also at `web.shop.dockside.test`.

## Set it up

1. In **Settings, Local DNS**, choose **Set up Local DNS**. It asks once for administrator rights, tells the system to ask Dockside about `*.dockside.test`, and trusts a certificate authority made on this computer.
2. Optional: **Drop port from URL** redirects ports 80 and 443, so that addresses work without `:47080`. It lasts across restarts.

The private key of the certificate authority stays on this computer. Whoever gets it can pose as any website to you, so leave this off on shared computers.

## Labels

| Label | Meaning |
|---|---|
| `dockside.port=8080` | The port to send requests to. Otherwise the lowest one |
| `dockside.alias=api,admin` | More names, separated by commas |
| `dockside.backend=bridge` or `host` | Reach the container by its own address, or by its published port |
| `dockside.https=true` | Refuse plain HTTP |
| `dockside.http_only=true` | Never redirect to HTTPS |
| `dockside.disable=true` | No name at all |

## A name doesn't work

- **It says that no port is published.** With Colima or Docker Desktop, containers run in a virtual machine and can only be reached through a published port. Run it with `-p`.
- **The wrong port answers.** Set `dockside.port`.

## Why it is built this way

- **`.test`** is reserved for this purpose (RFC 6761). `.local` belongs to Bonjour, which bypasses the resolver on macOS, and browsers force HTTPS on `.dev`.
- **A proxy besides DNS**, because the addresses of containers can't be reached where Docker runs in a virtual machine. DNS always answers `127.0.0.1`, and the proxy finds the container, so names work the same everywhere.
- **A separate helper** (`src/bin/dockside_helper.rs`) does the few things that need administrator rights. The app itself never runs with them.
- **HTTP moves to HTTPS** only once the system trusts the certificate authority. Before that it would lead to a warning.
