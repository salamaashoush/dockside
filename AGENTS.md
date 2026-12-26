# Dockside

A desktop app for Docker, Kubernetes, Colima and local models, in Rust on GPUI (through `gpui-kit`).

**Done** means that `just ready` exits with 0 and you have seen the change in the running app. `CONTRIBUTING.md` has the commands: read it before running the app from a script, or tests against a real engine.

## Where things go

- `crates/core` talks to engines, clusters and machines. It knows nothing of the interface or the settings; callers pass in what to act on.
- `src/services` is the only way from the interface to the core. It runs the work, reports progress, and updates the state.
- `src/state` holds what is known, and says what changed as a `StateChanged`.
- `src/ui` draws the state and calls services.

## Adding a kind of thing

A page is one implementation of `Resource` (`src/ui/resource/mod.rs`). Lists, filters, menus, details and shortcuts follow from it. For a namespaced Kubernetes object, implement `ObjectScreen` (`src/ui/k8s/mod.rs`) instead, which adds YAML, events and deletion. `src/ui/k8s/releases.rs` is a complete example of the first, `src/ui/k8s/kinds.rs` of the second.

Register it in all of these: `CurrentView`, `src/ui/pages.rs`, `src/ui/catalog.rs` and `build_page` in `src/app.rs`.

## Use what exists

| For | Use |
|---|---|
| A dialog that takes input | `FormDialog` in `src/ui/form` |
| One or two short answers | `ask` in `src/ui/prompt.rs` |
| Any other dialog | `DialogShell` in `src/ui/shell.rs` |
| Anything that destroys | `Destructive`, which asks first |
| Text that is code | `code_editor` or `TextPane` |
| Logs | `LogsPane`, with a function that writes `LogChunk`s |
| Work with progress and a message | `start_task` and `finish_operation` |

## Things that surprise

- A page is built on its first visit and stays. Hidden pages get no redraws, so a screen catches up when it is next drawn. Poll only while visible: `Resource::poll` does this already.
- `with_cluster` and `with_docker` fix the target before the work starts, so that switching meanwhile can't redirect it. Pass the target along rather than reading the state again later.
- A dialog takes the focus when it opens. Focus an input in it with `window.defer`.
- The number of columns of a table can't change while drawing. Give a column no width instead.
- The dependency graph has two versions of `jiff`. The one of `k8s-openapi` ends in `Age`; everything else uses ours, through `dockside_core::time`.
- There is no menu bar icon on Linux, and closing the window there ends the app.

## Safety

- Secrets reach other programs through standard input or files, never as arguments, which every process can see. Keep them out of logs.
- Quote whatever goes into a shell script with `files::shell_quote`.
- Write files that belong to the user with `files::replace_file`. It keeps links and permissions, and can't leave half a file.
- Send a change to a cluster with the version it was based on, so that it can't undo what someone else did.
- Test against engines and clusters made for that. The user's own may be running.

## Style

- **Words on screen** are plain and short: "Couldn't stop web", "Stopped web". Name the thing. A menu entry that opens a dialog ends in `…`.
- **Comments** give the reason that the code can't show. Most code needs none.
- **Lints** are fixed at the cause. Where one is wrong about the code, use `#[allow(..., reason = "...")]` on that item.
- **Examples and test data** use `acme` and `example.com`, since the repository is public.
