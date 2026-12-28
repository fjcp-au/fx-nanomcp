# fx-nanomcp

<img src="docs/images/logo.svg" alt="microtools logo" width="128">

The **MCP relay** of fx-microharness (MICA): `fx-nanomcp`, the stdio MCP server that Claude Code spawns inside its seatbelt, relaying MCP both ways to the toolbox's Unix socket.

Claude Code only spawns stdio MCP servers, and it runs inside fx-microclaude's seatbelt, where the toolbox can't (seatbelt doesn't nest, and the toolbox needs the harness's gates and credentials). So Claude Code spawns this relay inside its cage, and the relay connects out to the long-lived toolbox: `fx-nanomcp --socket PATH`, the session token in `MICA_TOOLBOX_TOKEN`. The first line on the socket is `{"token": ...}`; after that, bytes pass through untouched both ways. The client hanging up half-closes the socket; the toolbox hanging up ends the relay (exit 1, with a reason on stderr, if it closed before replying at all while the client was still there: a refused token, most likely). A toolbox not yet listening gets a few seconds to start: a relay that gave up at once would leave Claude's session without tools.

The crate began as `crates/mica-nano-mcp/` in the fx-microclaude repo and was carved out to this one at fx-microclaude `7cd9561`; its history stayed behind in that repo. The name constant (`microprotocol::NANOMCP_BIN`) and the token convention live in `microprotocol`, a git dependency on the fx-microprotocol checkout in fx-agents, pinned to a tag.

```
claude -p ──stdio── fx-nanomcp ──unix socket── fx-microtoolbox
            (Claude's seatbelt)        (the harness's host, token-first)
```


## Docs

- [Functional design](docs/functional-design.md): what the relay does for Claude Code, the toolbox and the human, and how it fails
- [Technical design](docs/technical-design.md): the protocol on the wire, the connect window, the tests and the layout


## Layout

The shared crate `microprotocol` lives in fx-microprotocol and is a git dependency pinned by tag over a `file:///` URL of a fx-agents checkout, so a checkout with fx-microprotocol directly in it must exist at the path in `Cargo.toml`, with the tag in it. On GitHub the CI run rewrites that URL to the public repo:

```
fx-agents/
  fx-microprotocol/             the shared crates (microprotocol, microprotocol-testkit)
  fx-microharness/              the harness
  fx-microloop/                 the micro core
  fx-microclaude/               the claude core (spawns this relay inside Claude's cage)
  fx-microtoolbox/              the toolbox (the relay's other end)
  fx-nanomcp/                   this repo
  fx-microproxy/                the session proxy
```

The relay builds into `tmp/target/` (set in `.cargo/config.toml`): `tmp/` is gitignored and made once by `mkdir tmp` (a sandboxed first build needs it to exist), and `cargo clean` leaves it in place. To keep that directory small, the dev profile (which the test profile inherits) builds with `debug = "line-tables-only"` and no debug info for dependencies: backtraces keep file and line, but a debugger sees no variables. For the same reason `xcrun`'s lookup cache goes in `tmp/xcrun_db` (`[env] xcrun_db` in `.cargo/config.toml`): rustc and the `/usr/bin/cc` shim look their tools up through `xcrun`, whose default cache in `/var/folders/` the sandbox denies. It is tested end to end by installing it (the shared global `install-binaries` script, configured by `.microspace/install-binaries.toml`; the release gate is the shared global `release-gate`, configured by `.microspace/release-gate.toml`) and running the installed `fx-microharness --core claude`: fx-microclaude writes the relay into Claude's `claude-mcp.json` and its seatbelt profile allows exactly that binary, so a change to its name or arguments is a change there too.


## Install

There is no install-from-git: `microprotocol` is a `file:///` git dependency, so `cargo install --git` of this repo cannot work elsewhere. Install from a checkout of this repo, beside the fx-agents checkout --- the `install-binaries` script, which puts `fx-nanomcp` in `~/.cargo/bin/` beside the harness binaries.

Without the source, install a release instead: each release publishes `fx-nanomcp-<version>-aarch64-apple-darwin.tar.gz` (the binary at its top level) and `SHA256SUMS` on its GitHub release, and `fx-agents-install` (fx-microskills) downloads it into `~/.cargo/bin/`. Shipping builds and publishes them after the tag is pushed, then installs that published release with the `install-release` script, so what is installed is exactly what is published (the `ship` skill in `.microspace/skills/`; the layout is fx-agents-arch's `docs/binary-distribution-design.md`). `install-binaries` is for development builds, never a release.

Each repo of the suite installs only its own binaries: the harness's `install-binaries` does not install the relay, so this repo's `install-binaries` (or its release asset) is how the relay is installed, and `install-binaries` is the way to try a change: install from here, restart a session, try it.


## Build and test

```bash
cargo clippy --workspace --all-targets   # warnings are errors (.cargo/config.toml)
cargo nextest run --workspace --profile ci
```

Every test runs inside the sandbox: the end-to-end tests serve a Unix socket in a tempdir under `$TMPDIR` (`tmp/`), so there is no outside suite. `docs/technical-design.md` has the details, and the release gate has two modes: `quick` (the default, for daytime releases) runs the tests of the packages changed since the last tag, and `full` (`cargo llvm-cov nextest`) runs the whole suite under instrumentation, only in arch's end-of-day regression run.
