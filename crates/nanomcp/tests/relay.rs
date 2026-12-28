//! fx-nanomcp end to end: the real binary between a pipe and a Unix socket
//! standing in for the toolbox.

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixListener;
use std::process::{Command, Stdio};

use microprotocol::{NANOMCP_BIN, TOOLBOX_TOKEN_ENV};
use serde_json::Value;

const BIN: &str = env!("CARGO_BIN_EXE_fx-nanomcp");

fn relay(args: &[&str]) -> Command {
    // a state folder of the test's own: the relay's log never lands in the real one
    relay_logging_in(std::path::Path::new(env!("CARGO_TARGET_TMPDIR")), args)
}

fn relay_logging_in(state: &std::path::Path, args: &[&str]) -> Command {
    let mut command = Command::new(BIN);
    command.args(args).env_remove(TOOLBOX_TOKEN_ENV).env_remove("FX_LOG_LEVEL").env_remove("FX_LOG_AGENT")
        .env("XDG_STATE_HOME", state);
    command
}

/// the relay's log file, as it is after the process has ended
fn log_of(state: &std::path::Path) -> String {
    std::fs::read_to_string(state.join("fx-agents/logs").join(NANOMCP_BIN).join("current.log")).unwrap_or_default()
}

#[test]
fn version() {
    let out = relay(&["--version"]).output().unwrap();
    assert!(out.status.success());
    assert_eq!(String::from_utf8(out.stdout).unwrap(),
               format!("{} {} (microprotocol {})\n", NANOMCP_BIN, env!("CARGO_PKG_VERSION"), microprotocol::VERSION));
}

#[test]
fn check_data_finds_nothing() {
    let out = relay(&["--check-data"]).output().unwrap();
    assert_eq!(out.status.code(), Some(0));
    assert!(out.stdout.is_empty() && out.stderr.is_empty());
}

#[test]
fn bad_arguments_print_usage() {
    let usage = "usage: fx-nanomcp --socket PATH [--log-level LEVEL] | --version | --check-data";
    for (args, reason) in [
        (&[][..],                      "no option given"),
        (&["--socket"],                "missing argument for option '--socket'"),
        (&["--socket", "a", "b"],      "unexpected argument \"b\""),
        (&["--bogus"],                 "invalid option '--bogus'"),
        (&["--version=x"],             "unexpected argument for option '--version': \"x\""),
    ] {
        let out = relay(args).output().unwrap();
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        assert_eq!(String::from_utf8(out.stderr).unwrap(), format!("{usage}\n{}: {reason}\n", NANOMCP_BIN), "{args:?}");
    }
}

#[test]
fn an_absent_toolbox_fails_the_relay() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("none.sock");
    let out = relay(&["--socket", socket.to_str().unwrap()]).output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert!(stderr.starts_with(&format!("{}: cannot connect to {}: ", NANOMCP_BIN, socket.display())), "{stderr}");
}

#[test]
fn the_token_goes_first_then_bytes_pass_both_ways() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("toolbox.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let mut child = relay(&["--socket", socket.to_str().unwrap()])
        .env(TOOLBOX_TOKEN_ENV, "s3cret")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();

    let (toolbox, _) = listener.accept().unwrap();
    let mut from_relay = BufReader::new(toolbox.try_clone().unwrap());
    let mut to_relay = toolbox;
    let mut line = String::new();
    from_relay.read_line(&mut line).unwrap();
    assert_eq!(serde_json::from_str::<Value>(&line).unwrap(), serde_json::json!({"token": "s3cret"}));

    // client -> toolbox
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(b"{\"jsonrpc\":\"2.0\",\"id\":1}\n").unwrap();
    line.clear();
    from_relay.read_line(&mut line).unwrap();
    assert_eq!(line, "{\"jsonrpc\":\"2.0\",\"id\":1}\n");

    // toolbox -> client, arriving without waiting for more
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    to_relay.write_all(b"{\"result\":{}}\n").unwrap();
    line.clear();
    stdout.read_line(&mut line).unwrap();
    assert_eq!(line, "{\"result\":{}}\n");

    // the client hanging up half-closes the socket ...
    drop(stdin);
    let mut rest = Vec::new();
    from_relay.read_to_end(&mut rest).unwrap();
    assert!(rest.is_empty());

    // ... and the toolbox hanging up ends the relay
    drop(to_relay);
    drop(from_relay);
    assert_eq!(child.wait().unwrap().code(), Some(0));
}

#[test]
fn a_missing_token_is_sent_empty_and_its_refusal_named() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("toolbox.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let mut child = relay(&["--socket", socket.to_str().unwrap()])
        .stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn().unwrap();
    let (toolbox, _) = listener.accept().unwrap();
    let mut line = String::new();
    BufReader::new(&toolbox).read_line(&mut line).unwrap();
    assert_eq!(line, "{\"token\":\"\"}\n");
    // the toolbox refuses a bad token by closing without a word, the client still there
    let stdin = child.stdin.take();
    drop(toolbox);
    let out = child.wait_with_output().unwrap();
    drop(stdin);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(String::from_utf8(out.stderr).unwrap(),
               format!("{}: the toolbox closed the connection before replying (token refused?)\n", NANOMCP_BIN));
}

#[test]
fn a_toolbox_silent_until_the_client_hangs_up_ends_cleanly() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("toolbox.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let child = relay(&["--socket", socket.to_str().unwrap()])
        .env(TOOLBOX_TOKEN_ENV, "s3cret")
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn().unwrap();
    let (toolbox, _) = listener.accept().unwrap();
    // the hello, then the client's hang-up (EOF on the half-closed socket), then the toolbox's
    let mut rest = String::new();
    BufReader::new(&toolbox).read_to_string(&mut rest).unwrap();
    assert_eq!(rest, "{\"token\":\"s3cret\"}\n");
    drop(toolbox);
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(0));
    assert!(out.stderr.is_empty(), "{}", String::from_utf8_lossy(&out.stderr));
}

#[test]
fn a_client_gone_from_stdout_fails_the_relay() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("toolbox.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let mut child = relay(&["--socket", socket.to_str().unwrap()])
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    let (mut toolbox, _) = listener.accept().unwrap();
    let mut line = String::new();
    BufReader::new(&toolbox).read_line(&mut line).unwrap();
    drop(child.stdout.take());
    // the relay's write to the closed stdout fails (EPIPE: Rust ignores SIGPIPE)
    toolbox.write_all(b"{\"result\":{}}\n").unwrap();
    let stdin = child.stdin.take();
    let out = child.wait_with_output().unwrap();
    drop(stdin);
    assert_eq!(out.status.code(), Some(1));
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert!(stderr.starts_with(&format!("{}: relaying from the toolbox failed: ", NANOMCP_BIN)), "{stderr}");
}

#[test]
fn a_connected_relay_logs_start_connect_and_the_toolbox_closing_at_info_without_the_token() {
    let state = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("toolbox.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let mut child = relay_logging_in(state.path(), &["--socket", socket.to_str().unwrap()])
        .env(TOOLBOX_TOKEN_ENV, "s3cret")
        .env("FX_LOG_AGENT", "nmcp/engineer")
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    let (mut toolbox, _) = listener.accept().unwrap();
    let mut line = String::new();
    BufReader::new(&toolbox).read_line(&mut line).unwrap();
    // a reply, then the toolbox hangs up with the client still there
    toolbox.write_all(b"{\"result\":{\"secret-body\":1}}\n").unwrap();
    let stdin = child.stdin.take(); // the client stays until the toolbox has gone
    drop(toolbox);
    let out = child.wait_with_output().unwrap();
    drop(stdin);
    assert_eq!(out.status.code(), Some(0));
    assert!(out.stderr.is_empty(), "stderr stays as it was: {}", String::from_utf8_lossy(&out.stderr));

    let log = log_of(state.path());
    assert!(log.contains(" info pid "), "{log}");
    assert!(log.contains(" agent nmcp/engineer "), "{log}");
    assert!(log.contains(": started version="), "{log}");
    assert!(log.contains("connected to the toolbox"), "{log}");
    assert!(log.contains("the toolbox closed the connection after replying (normal when the harness stops)"), "{log}");
    assert!(!log.contains("lost the toolbox"), "{log}");
    assert!(!log.contains("s3cret") && !log.contains("secret-body"), "{log}");
    assert!(!log.contains(" debug "), "debug is below the default level: {log}");
}

#[test]
fn an_absent_toolbox_is_logged_critical_and_the_retries_at_debug() {
    let state = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("none.sock");
    let out = relay_logging_in(state.path(), &["--socket", socket.to_str().unwrap(), "--log-level", "debug"])
        .output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    let log = log_of(state.path());
    assert!(log.contains(" critical pid ") && log.contains("cannot connect to"), "{log}");
    assert!(log.contains(" debug pid ") && log.contains("cannot connect yet"), "{log}");
}

#[test]
fn the_level_comes_from_the_environment_and_the_flag_beats_it() {
    let state = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("none.sock");
    let socket = socket.to_str().unwrap();

    relay_logging_in(state.path(), &["--socket", socket]).env("FX_LOG_LEVEL", "debug").output().unwrap();
    assert!(log_of(state.path()).contains(" debug pid "));

    let flagged = tempfile::tempdir().unwrap();
    relay_logging_in(flagged.path(), &["--socket", socket, "--log-level", "error"]).env("FX_LOG_LEVEL", "debug").output().unwrap();
    let log = log_of(flagged.path());
    assert!(log.contains(" critical pid ") && !log.contains(" debug pid ") && !log.contains(" info pid "), "{log}");
}

#[test]
fn an_unknown_level_refuses_to_start() {
    let state = tempfile::tempdir().unwrap();
    let out = relay_logging_in(state.path(), &["--socket", "none.sock", "--log-level", "loud"]).output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert!(stderr.starts_with(&format!("{}: ", NANOMCP_BIN)) && stderr.contains("loud"), "{stderr}");
    assert!(log_of(state.path()).is_empty());
}

#[test]
fn a_log_folder_that_cannot_be_written_does_not_stop_the_relay() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("toolbox.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    // the state "folder" is a file, so no log folder can be made under it
    let not_a_folder = dir.path().join("file");
    std::fs::write(&not_a_folder, b"x").unwrap();
    let child = relay_logging_in(&not_a_folder, &["--socket", socket.to_str().unwrap()])
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn().unwrap();
    let (toolbox, _) = listener.accept().unwrap();
    let mut rest = String::new();
    BufReader::new(&toolbox).read_to_string(&mut rest).unwrap();
    drop(toolbox);
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(0));
    assert!(out.stderr.is_empty(), "{}", String::from_utf8_lossy(&out.stderr));
}

#[test]
fn a_blank_level_counts_as_unset() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("none.sock");
    let socket = socket.to_str().unwrap();

    // a blank variable: info, and the relay still starts (it fails only for the absent toolbox)
    let state = tempfile::tempdir().unwrap();
    let out = relay_logging_in(state.path(), &["--socket", socket]).env("FX_LOG_LEVEL", "  ").output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    let log = log_of(state.path());
    assert!(log.contains(": started version=") && !log.contains(" debug pid "), "{log}");

    // a blank flag falls through to the variable
    let state = tempfile::tempdir().unwrap();
    relay_logging_in(state.path(), &["--socket", socket, "--log-level", ""]).env("FX_LOG_LEVEL", "debug").output().unwrap();
    assert!(log_of(state.path()).contains(" debug pid "));

    // a blank agent is no agent
    let state = tempfile::tempdir().unwrap();
    relay_logging_in(state.path(), &["--socket", socket]).env("FX_LOG_AGENT", " ").output().unwrap();
    assert!(!log_of(state.path()).contains(" agent "));
}
