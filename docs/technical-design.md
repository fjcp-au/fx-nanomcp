# fx-nanomcp technical design

The relay's place in the harness is designed in fx-microclaude (`src/sandbox.rs`, the cage that fits Claude and the relay; the README's diagram) and the harness (its `link.rs`, which finds the relay as a sibling of its own executable and passes its path to fx-microclaude). This doc covers what is specific to this crate. What the relay does for its users is in `docs/functional-design.md`.


## The whole protocol is one line, then bytes

`main` (`src/main.rs`) parses argv with `lexopt` (`parse`, a small strict parser with no other dependencies) and takes either `--version` or `--check-data` (which prints nothing and exits 0), with nothing after it, or `--socket PATH` (or `--socket=PATH`) with an optional `--log-level LEVEL`, each at most once, in either order. Anything else is `USAGE` on stderr, then `fx-nanomcp: <lexopt's reason>`, and exit 2: an extra argument, a value that is not UTF-8, `--version=x`, and anything after a `--`. A trailing `--` is the end of the options, which lexopt drops, so it is accepted. It reads the session token from `MICA_TOOLBOX_TOKEN` (`microprotocol::TOOLBOX_TOKEN_ENV`; an unset variable is sent as an empty token --- the toolbox refuses it, and the empty-hello case stays testable). The hello (`hello`) is one `serde_json` object `{"token": ...}` and a newline; a hello that cannot be written exits 1 with the reason on stderr. After writing it, the relay is a dumb pipe:

- **stdin → socket** on its own thread; on EOF it half-closes the socket (`shutdown(Write)`), so the toolbox sees the hang-up (and cancels whatever the client was still waiting on), while anything it has already written still reaches stdout.
- **socket → stdout** on the main thread; when the toolbox hangs up, the copy ends and the process exits, taking the stdin thread with it (`ending`): 0 if the toolbox had sent anything; 1 if it closed before a single byte while the client was still there, with `the toolbox closed the connection before replying (token refused?)` on stderr --- the toolbox refuses a bad hello by closing without a word, and this is the only sign of it Claude Code's logs get; 0 again if the client had hung up first (the stdin thread sets `client_gone` before the half-close), since a toolbox silent until then had nothing to answer, not a token to refuse; 1 too if the copy broke (a socket read error, or a write to a stdout the client has closed), with the reason on stderr. A reset during the toolbox's teardown counts as broken: the human may want to see it.

Every read is flushed through immediately (`copy`): MCP is line-at-a-time JSON-RPC, and a buffered reply would leave Claude waiting on a response that is already on the wire. Like `io::copy`, an interrupted read (`EINTR`) is retried, not taken for a hang-up. There is no framing, no parsing and no timeout after connect: the relay cannot understand the traffic it carries, by design --- the toolbox owns the protocol. The wire has no version number, so `--version` prints the name, the release and the shared crate's, as the suite does (`fx-nanomcp X.Y.Z (microprotocol A.B.C)`, `microprotocol::VERSION` for the latter), and no protocol: the relay speaks neither the core protocol nor the UI protocol. The hello line's shape is shared by the toolbox's clients (this relay, and fx-microloop's MCP client) and fx-microtoolbox, which checks it, and the MCP revision is the toolbox's to negotiate, not the relay's.


## The connect window

`retrying` keeps attempting `UnixStream::connect` for `CONNECT_WINDOW` (3 s), pausing `CONNECT_PAUSE` (100 ms) between tries, and returns the last error when the window closes (exit 1, reason on stderr). This is the whole of the relay's resilience: the toolbox is long-lived but starts lazily, and Claude Code spawns the relay at session start, so a first try that failed at once would leave a fresh session without its tools. The same retry covers a stale socket file race on the toolbox's side.


## Why a relay at all

Claude Code speaks stdio MCP only; the toolbox speaks MCP on a Unix socket (token-first, 0700 run dir). The seatbelt cannot nest, so the toolbox cannot serve from inside Claude's cage, and a TCP port would be reachable by every local process and browser tab (fx-microclaude's spike, `docs/spike-drop-nano-mcp.md`, weighed dropping the relay for MCP over HTTP and kept it: the relay's only exit is the harness's private socket). The relay runs *inside* Claude's cage, where its seatbelt profile allows exactly one thing on the network: `connect` to the toolbox's socket (`microprotocol::cage`, `network-outbound (remote unix-socket ...)`). Bind is not needed, and nothing else is reachable.


## Testing

`tests/relay.rs` runs the compiled binary (`CARGO_BIN_EXE`) end to end against a `UnixListener` standing in for the toolbox: usage and version text (the version line through `microprotocol::NANOMCP_BIN`; the usage line is written out, as fx-microclaude's is), the absent-toolbox failure, the token-first hello (real token and missing), a toolbox that closes without a word (the refused token) and one silent until the client hangs up (a clean end), bidirectional byte passthrough with flush-per-read, both hang-up directions, and a client gone from stdout; and the log: the info lines of a connected run and the absence of the token and the relayed bytes, a critical line and the debug retries for an absent toolbox, the level from `FX_LOG_LEVEL` and the flag beating it, an unknown level refused, and a log folder that cannot be written not stopping the relay (each run gets its own `XDG_STATE_HOME`). The unit tests in `src/main.rs` cover the parser (including `--log-level`), the hello's shape and write failure, the copy loop's flush-per-read shape, byte count, EOF, interrupted reads and mid-stream errors, the exit codes and reasons, and the retry window. The parser tests include the refused forms above and the reason text of each lexopt error. Every test runs inside the sandbox: the socket tests bind a Unix socket in a `tempfile` directory under `$TMPDIR` (`tmp/`, which the sandbox allows), and the shipped rules allow Unix-socket bind and connect there. No test must run outside the sandbox, so there is no outside suite: `.config/nextest.toml` has one profile, `inside` (it inherits `ci`'s timeouts, and its `default-filter` is `all()`), `.microspace/release-gate.toml` names it as `inside-profile` and names no `outside-profile`, and the plain `release-gate` is the whole test run, with no prompt. If a test ever must run outside the sandbox (a pty, a TCP listener, a nested sandbox), it takes an `outside_` name prefix and an `outside` profile whose filter selects it (and `inside`'s excludes it), and the gate's partition check keeps a test from falling between the two. The gate has two modes: `quick`, the default for daytime releases, runs plain `cargo nextest run` on the workspace packages changed since the last `v*` tag (and what depends on them), narrowed by an optional nextest filter, with no coverage; `full` runs the whole workspace under `cargo llvm-cov`, and only for arch's end-of-day regression run.


## Logging

The what (levels, lines, what is never logged) is in [functional-design.md](functional-design.md#logging).

- **Start:** `start_logging` runs before the relay, for `--socket` only.
- **Level:** `microprotocol_log::resolve(flag, FX_LOG_LEVEL)`; it counts a blank value as unset. An unknown level is exit 2 with the error on stderr.
- **Agent:** `FX_LOG_AGENT`, none when blank.
- **Init:** `microprotocol_log::init("fx-nanomcp", ...)` with `stderr: false`, so stderr keeps its old notes alone. A failed `init` is ignored: the relay never stops for its log.
- **Lines:** the `tracing` macros. Info for start, connect and loss; debug for each failed connect try; `critical!` before each exit 1.
- **Never logged:** the token and relayed bytes.
- **Exit and log agree:** `relay` loads `client_gone` once, for both `ending` and the log line.


## Layout and versioning

```
crates/nanomcp/
  src/main.rs     the relay: argv, hello, retry, copy; unit tests inline
  tests/relay.rs  end to end: the real binary between a pipe and a socket
```

`microprotocol` is a git dependency on the fx-microprotocol checkout in fx-agents, pinned by tag (`tag = "v8.59.2"` in the workspace `Cargo.toml`, over a `file:///` URL); `Cargo.lock` is committed and records the tag's commit, and a newer fx-microprotocol reaches this repo only when the tag is moved. The workspace version moves on its own; the harness does not check the relay's version against its own. The name the harness looks for (`microprotocol::NANOMCP_BIN`) and the token environment variable are the shared surface: a change to either starts in fx-microprotocol, and moves fx-microclaude and the harness with it.


## No data

The relay keeps no data of its own: no config, state, cache, conversation or mail, and it reads nothing from disk. Its only inputs are its `--socket` and `--log-level` arguments and the `MICA_TOOLBOX_TOKEN`, `FX_LOG_LEVEL` and `FX_LOG_AGENT` environment variables, and its only output besides the relay is the plain log in `$(user-state)/logs/fx-nanomcp/`, written by `microprotocol-log` (rotation and 30 days are its), which is not data to migrate, so there is nothing to migrate or archive under the fresh-install design. `--check-data` is accepted only because the installer asks every program: it prints nothing and exits 0, always.
