# Contributing

## Build

You need Rust 1.96 or later, [Zig](https://ziglang.org/) 0.17.1 (it builds libghostty for the terminal), [just](https://github.com/casey/just), and some system libraries on Linux. This installs all but `just`:

```bash
bash scripts/install-deps.sh
```

Then:

```bash
just run      # build and start it
just ready    # formatting, lints and tests, as CI runs them
just          # everything else there is
```

`just ready` uses [cargo-nextest](https://nexte.st). `just install-tools` installs it and other tools.

## See what you changed

Demo mode fills every page with made-up data and contacts no engine or cluster:

```bash
DOCKSIDE_DEMO=1 cargo run --features driver
```

The `driver` feature also lets a script use the real window in a debug build. It reads commands from standard input:

```bash
printf 'wait 3000\nclick label:Images\nwait 500\nscreenshot /tmp/images.png\nquit\n' |
  DOCKSIDE_DEMO=1 GPUI_KIT_DRIVER=stdin cargo run --features driver
```

Screenshots don't work on Linux.

## Test against something real

The tests in `crates/core/tests` use a real engine, cluster or machine. Without these variables they pass without testing anything:

| Variable | What to set it to |
|---|---|
| `DOCKSIDE_TEST_DOCKER` | Address or socket of a Docker engine |
| `DOCKSIDE_TEST_KUBECONFIG` | Path of a kubeconfig |
| `DOCKSIDE_TEST_MACHINE` | Name of a Colima machine |
| `DOCKSIDE_TEST_REGISTRY` | Address of a registry that you are logged in to |

**They create, change and delete things, and one drains a node.** Use a machine made for this, such as `colima start dockside-test --cpu 2 --memory 4 --kubernetes`. Some need things set up first, which the top of each file describes.

## Commit

Use a conventional prefix (`feat`, `fix`, `perf`, `docs`, ...), a subject under 72 characters, and a body that says what was wrong and what now prevents it. `CHANGELOG.md` is made from these when releasing, so leave that file alone.

## Release

```bash
just changelog        # what would be in it
just release patch    # bump, changelog, commit, tag and push
```

Pushing a tag such as `v0.6.0` makes CI build and publish the release.
