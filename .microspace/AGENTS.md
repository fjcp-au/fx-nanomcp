# Microspace-level instructions for AI agents

This microspace develops `fx-nanomcp`: the MCP relay of the 'fx-microharness' harness (MICA), in the tools zone of fx-agents. Claude Code, driven by fx-microclaude, spawns it as its only MCP server, inside Claude Code's seatbelt; it relays MCP on stdio both ways to the toolbox's Unix socket, which it connects to with the session's token, retrying.

fx-microharness is ALSO the agent harness used to do work in this microspace.

Keep the two uses clear: this repo builds one *part* of the harness (the relay binary), and the work here is *done with* the harness (the installed `fx-microharness` from its last release, whose fx-microclaude core runs Claude Code with the installed `fx-nanomcp`).

- The shared crate (`microprotocol`) is a git dependency pinned by tag (`file:///` URL of the checkout in fx-agents' `fx-microprotocol/`); this repo cannot build without that checkout holding the tag
- fx-microclaude (`micl`) writes Claude Code's MCP config and seatbelt profile, which name this binary; a change to its arguments or its name is a change there too, so tell its agent by macromail
- The relay builds into `tmp/target/` (set in `.cargo/config.toml`); it is tested end to end by installing it (the `install-binaries` script) and running the installed `fx-microharness` with the fx-microclaude core
- The gate is the shared global `release-gate` unsafe script (misk's; the plain call is sandboxed with no prompt), configured by `.microspace/release-gate.toml`; it has two modes: `quick` (the default) for daytime releases, running the tests of the packages changed since the last `v*` tag, optionally narrowed by `filter`; `full` (the whole suite with the coverage floor) only when arch sends the regression run
- Every test runs inside the sandbox (the end-to-end tests serve a Unix socket in a tempdir under `tmp/`): there is no outside suite, so `.microspace/release-gate.toml` names only an `inside-profile` (`inside`, in `.config/nextest.toml`) and the plain `release-gate` is the test run, with no prompt; `release-gate` with `unsandboxed: true` is not needed unless a test ever must run outside the sandbox (then add an `outside` profile, name the test with an `outside_` prefix, and list it and why in `docs/technical-design.md`)
- Development installs use the shared global `install-binaries` reported script, configured by `.microspace/install-binaries.toml`


## Releasing

The `ship` and `get-latest` skills are the shared ones; these are this repo's facts for them.

- **Version source:** `[workspace.package] version` in `Cargo.toml`; every crate inherits it; build once after the bump so `Cargo.lock` follows
- **Binary to pack:** the one binary `fx-nanomcp`, from `cargo build --release --locked -p nanomcp` (the target dir is `tmp/target/`); no other file goes in the tarball
- **Pack check:** `tmp/stage/X.Y.Z/fx-nanomcp --version` must say the new version
- **Install:** `install-release` puts the relay in `~/.cargo/bin/`, beside the installed fx-microharness binaries, because fx-microclaude finds the relay as a sibling of its own executable
- **Restart:** a running fx-microharness session keeps its already-spawned relay until it restarts
- **No other checks or steps:** no golden, no feature-off test
- **Get-latest:** after a pull, the build needs the `microprotocol` tag in `../fx-microprotocol/`; if the build fails for want of it, that checkout needs updating, so tell the human and don't touch it from here
- **No install-from-git:** `cargo install --git` cannot resolve the `file:///` dependency; install a release with `install-release`, a development build with `install-binaries`
