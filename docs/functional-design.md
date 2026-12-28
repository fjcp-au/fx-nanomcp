# fx-nanomcp functional design

fx-nanomcp is the MCP relay of fx-microharness (MICA). It lets Claude Code, which only spawns stdio MCP servers inside its own seatbelt, reach the toolbox's tools. This document says what the relay does for its users. The technical design (`docs/technical-design.md`) says how.


## Purpose

- **Give Claude its tools:** Claude Code starts the relay as its only MCP server; the relay passes Claude's MCP traffic to the toolbox and the toolbox's replies back.
- **Keep the toolbox outside the cage:** the toolbox needs the harness's gates and credentials, so it runs outside Claude's seatbelt. The relay is the one piece that runs inside it.
- **Stay out of the way:** the relay does not read, change or answer the traffic. The MCP protocol belongs to the toolbox.


## Who uses it

- **Claude Code** (through fx-microclaude), which spawns the relay at session start and talks to it on stdio.
- **The harness and fx-microclaude,** which find the relay beside the harness's own executable and write its path into Claude's MCP configuration.
- **The human,** who may run it by hand to check a build (`fx-nanomcp --version`).


## What a session looks like

- **Start:** Claude Code runs `fx-nanomcp --socket PATH` with the session token in `MICA_TOOLBOX_TOKEN`.
- **Connect:** the relay tries the toolbox's socket for a few seconds, so a toolbox that is still starting is not a failure.
- **Greet:** the relay sends the token as the first line. The toolbox checks it.
- **Relay:** after the greeting, bytes pass both ways untouched, and each reply is passed on at once.
- **End:** when Claude hangs up, the relay closes its side and exits. When the toolbox hangs up, the relay exits too.


## Failures the user sees

- **Refused token:** the toolbox closes without a word, and the relay exits 1 with `the toolbox closed the connection before replying (token refused?)` on stderr. Claude Code's logs show this as the only sign.
- **Toolbox not running:** after the connect window the relay exits 1 with the connection error on stderr.
- **Broken link:** a read or write error mid-session exits 1 with the reason on stderr.
- **Clean end:** the relay exits 0 when Claude hangs up first, or when the toolbox has replied and then closed.
- **Bad command line:** a usage line on stderr, then `fx-nanomcp: <reason>` (for example `missing argument for option '--socket'`), and exit 2.


## Command line

- **`--socket PATH`:** the one way to run the relay. `--socket=PATH` works too.
- **`--log-level LEVEL`:** with `--socket` only; the level of the relay's log. It beats the `FX_LOG_LEVEL` environment variable. An unknown level is usage-style refusal: a line on stderr and exit 2.
- **`--version`:** the relay's name and release, and the shared crate's version. It takes nothing else.
- **`--check-data`:** prints nothing and exits 0. The installer asks every program this, so the relay always answers yes. It takes nothing else.
- **Refused:** each option more than once, any other argument, a value that is not UTF-8, and anything after a `--`. A trailing `--` (the end of the options) is allowed.


## Data

- **No data of its own:** the relay keeps no config, state, cache, conversation or mail, and reads nothing from disk. There is nothing to migrate or to archive.
- **A log, which is not data:** it writes plain log lines to `$(user-state)/logs/fx-nanomcp/` (`current.log`), kept 30 days by the shared log writer.


## Logging

- **Level:** `--log-level LEVEL`, else `FX_LOG_LEVEL` (set by fx-microclaude), else info.
- **Agent:** `FX_LOG_AGENT` names the agent on each line; it is left off when unset.
- **At info:** start (with the version), connected to the toolbox, the toolbox closing the connection after replying (normal when the harness stops), and the client hanging up.
- **At debug:** each failed connect try within the connect window.
- **At critical:** the relay is about to exit 1: it could not connect or greet, or the copy broke or the toolbox closed without a reply.
- **Never logged:** the session token and the bytes relayed.
- **Stderr** is unchanged: it keeps the same notes as before, and nothing else, since Claude Code shows it.
- **A log that cannot be written** never stops the relay. The shared writer drops the line.


## Installing and versions

- **Releases:** each release publishes a macOS binary and its checksums on GitHub, and `fx-agents-install` installs it into `~/.cargo/bin/`.
- **Development:** `install-binaries` from a checkout of this repo, to try a change in a new session.
- **Version:** the workspace version moves with each release. The relay checks no version of the harness, and the harness checks none of the relay's.
