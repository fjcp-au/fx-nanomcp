//! fx-nanomcp
//!
//! See docs/*-design.md

use std::ffi::OsString;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use microprotocol::{NANOMCP_BIN, TOOLBOX_TOKEN_ENV};
use microprotocol_log::Options;


const CONNECT_WINDOW: Duration = Duration::from_secs  (3  ); // how long the relay keeps trying to reach the toolbox
const CONNECT_PAUSE:  Duration = Duration::from_millis(100); // the pause between tries

const USAGE: &str = "usage: fx-nanomcp --socket PATH [--log-level LEVEL] | --version | --check-data";

const LOG_LEVEL_ENV: &str = "FX_LOG_LEVEL"; // the level its starter passes; `--log-level` beats it
const LOG_AGENT_ENV: &str = "FX_LOG_AGENT"; // the agent it runs for, named on each log line


#[derive(Debug, PartialEq)]
enum Command {
    Version,
    CheckData,
    Relay { socket: String, log_level: Option<String> },
}


fn main() {
    let cmd = parse(std::env::args_os().skip(1));

    let ec = match cmd {
        Ok(Command::Version) => {
            println!("{} {} (microprotocol {})", NANOMCP_BIN, env!("CARGO_PKG_VERSION"), microprotocol::VERSION);
            0
        }

        Ok(Command::CheckData  ) => 0,

        Ok(Command::Relay { socket, log_level }) => match start_logging(log_level.as_deref()) {
            Ok(()) => relay(&socket),
            Err(e) => {
                eprintln!("{}: {e}", NANOMCP_BIN);
                2
            }
        },

        Err(e) => {
            eprintln!("{USAGE}\n{}: {e}", NANOMCP_BIN);
            2
        }
    };

    std::process::exit(ec);
}


fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Command, lexopt::Error> {
    use lexopt::prelude::*;

    let mut parser = lexopt::Parser::from_args(args);

    let mut socket    = None;
    let mut log_level = None;

    let mut arg = parser.next()?;

    // --version and --check-data take nothing else
    if let Some(Long(name @ ("version" | "check-data"))) = arg {
        let cmd = if name == "version" { Command::Version } else { Command::CheckData };
        return match parser.next()? {
            None      => Ok(cmd),
            Some(arg) => Err(arg.unexpected()),
        };
    }

    while let Some(a) = arg {
        match a {
            Long("socket"   ) if socket   .is_none() => socket    = Some(parser.value()?.string()?),
            Long("log-level") if log_level.is_none() => log_level = Some(parser.value()?.string()?),
            _                                        => return Err(a.unexpected()),
        }
        arg = parser.next()?;
    }

    match socket {
        Some(socket) => Ok(Command::Relay { socket, log_level }),
        None         => Err("no option given".into()),
    }
}


/// the log level (the flag, else `FX_LOG_LEVEL`, else info) and the log file; a bad level is an error,
/// a log file that cannot be written is not: the relay still relays
fn start_logging(flag: Option<&str>) -> Result<(), String> {
    // resolve counts a blank flag or variable as unset
    let level = microprotocol_log::resolve(flag, std::env::var(LOG_LEVEL_ENV).ok().as_deref()).map_err(|e| e.to_string())?;
    let agent = std::env::var(LOG_AGENT_ENV).ok().filter(|v| !v.trim().is_empty());
    let options = Options { level, agent, stderr: false };
    let _ = microprotocol_log::init(NANOMCP_BIN, options);
    tracing::info!(version = env!("CARGO_PKG_VERSION"), "started");
    Ok(())
}


fn relay(path: &str) -> i32 {
    let token = std::env::var(TOOLBOX_TOKEN_ENV).unwrap_or_default();

    let conn = retrying(CONNECT_WINDOW, CONNECT_PAUSE, || {
        UnixStream::connect(path).inspect_err(|e| tracing::debug!("cannot connect yet: {e}"))
    });

    let mut stream = match conn {
        Ok (s) => s,
        Err(e) => {
            microprotocol_log::critical!("cannot connect to {path}: {e}");
            eprintln!("{}: cannot connect to {path}: {e}", NANOMCP_BIN);
            return 1;
        }
    };

    let greeting = hello(&mut stream, &token).and_then( |()| stream.try_clone() );

    let mut to_socket = match greeting {
        Ok (s) => s,
        Err(e) => {
            microprotocol_log::critical!("cannot greet the toolbox at {path}: {e}");
            eprintln!("{}: cannot greet the toolbox at {path}: {e}", NANOMCP_BIN);
            return 1;
        }
    };
    tracing::info!(socket = path, "connected to the toolbox");

    // stdin -> socket on its own thread; socket -> stdout here
    let client_gone = Arc::new  (AtomicBool::new(false));
    let gone        = Arc::clone(&client_gone          );

    std::thread::spawn(move || {
        let _ = copy(&mut std::io::stdin().lock(), &mut to_socket);
        // set before the half-close, so a toolbox closing in answer to it is seen as such
        gone.store(true, Ordering::SeqCst);
        let _ = to_socket.shutdown(std::net::Shutdown::Write);
    });

    let copied = copy(&mut stream, &mut std::io::stdout().lock());
    let client_gone = client_gone.load(Ordering::SeqCst); // once: the exit code and the log line agree
    let (code, reason) = ending(copied, client_gone);

    match &reason {
        Some(reason) => microprotocol_log::critical!("{reason}"),
        None if client_gone => tracing::info!("the client hung up"),
        None => tracing::info!("the toolbox closed the connection after replying (normal when the harness stops)"),
    }
    if let Some(reason) = reason {
        eprintln!("{}: {reason}", NANOMCP_BIN);
    }

    code
}


/// the exit code, and the reason for a failure, once the toolbox -> client copy ends;
/// a toolbox silent until the client hung up had nothing to answer, not a token to refuse
fn ending(copied: std::io::Result<u64>, client_gone: bool) -> (i32, Option<String>) {
    match copied {
        Ok(0) if !client_gone => (1, Some("the toolbox closed the connection before replying (token refused?)".into())),
        Ok(_) => (0, None),
        Err(e) => (1, Some(format!("relaying from the toolbox failed: {e}"))),
    }
}

/// the first line on the socket: the session token, for the toolbox to check
fn hello(to: &mut impl Write, token: &str) -> std::io::Result<()> {
    to.write_all(format!("{}\n", serde_json::json!({"token": token})).as_bytes())
}

/// `attempt` until it succeeds or `window` has passed: the last error then
fn retrying<T, E>(window: Duration, pause: Duration, mut attempt: impl FnMut() -> Result<T, E>) -> Result<T, E> {
    let deadline = Instant::now() + window;
    loop {
        match attempt() {
            Err(_) if Instant::now() + pause < deadline => std::thread::sleep(pause),
            done => return done,
        }
    }
}

/// io::copy with a flush after every read: MCP is line-at-a-time, and a
/// buffered reply would leave the client waiting. Like io::copy, an
/// interrupted read is retried, not taken for a hang-up. The bytes copied, on EOF
fn copy(from: &mut impl Read, to: &mut impl Write) -> std::io::Result<u64> {
    let mut buf = [0u8; 64 * 1024];
    let mut copied = 0;
    loop {
        let n = match from.read(&mut buf) {
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            read => read?,
        };
        if n == 0 {
            return Ok(copied);
        }
        to.write_all(&buf[..n])?;
        to.flush()?;
        copied += n as u64;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// records each flush as a boundary, to show nothing waits in a buffer
    #[derive(Default)]
    struct Flushes {
        pending: Vec<u8>,
        flushed: Vec<Vec<u8>>,
    }

    impl Write for Flushes {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.pending.extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            self.flushed.push(std::mem::take(&mut self.pending));
            Ok(())
        }
    }

    /// hands out one chunk per read, then EOF; an empty chunk is an interrupted read
    struct Chunks(Vec<&'static [u8]>);

    impl Read for Chunks {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            if self.0.is_empty() {
                return Ok(0);
            }
            let chunk = self.0.remove(0);
            if chunk.is_empty() {
                return Err(std::io::ErrorKind::Interrupted.into());
            }
            buf[..chunk.len()].copy_from_slice(chunk);
            Ok(chunk.len())
        }
    }

    struct Broken;

    impl Read for Broken {
        fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("read broke"))
        }
    }

    impl Write for Broken {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("write broke"))
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn every_read_is_flushed_through() {
        let mut to = Flushes::default();
        assert_eq!(copy(&mut Chunks(vec![b"{\"a\":1}\n", b"{\"b\":2}\n"]), &mut to).unwrap(), 16);
        assert_eq!(to.flushed, [b"{\"a\":1}\n".to_vec(), b"{\"b\":2}\n".to_vec()]);
        assert!(to.pending.is_empty());
    }

    #[test]
    fn an_interrupted_read_is_retried() {
        let mut to = Flushes::default();
        assert_eq!(copy(&mut Chunks(vec![b"a\n", b"", b"b\n"]), &mut to).unwrap(), 4);
        assert_eq!(to.flushed, [b"a\n".to_vec(), b"b\n".to_vec()]);
    }

    #[test]
    fn the_hello_is_one_json_line() {
        let mut to = Vec::new();
        hello(&mut to, "a\"b").unwrap();
        assert_eq!(to, b"{\"token\":\"a\\\"b\"}\n");
        assert_eq!(hello(&mut Broken, "t").unwrap_err().to_string(), "write broke");
    }

    #[test]
    fn eof_at_once_copies_nothing() {
        let mut to = Flushes::default();
        assert_eq!(copy(&mut Chunks(vec![]), &mut to).unwrap(), 0);
        assert!(to.flushed.is_empty());
    }

    #[test]
    fn a_silent_toolbox_is_a_refusal_only_while_the_client_is_there() {
        assert_eq!(ending(Ok(1), false), (0, None));
        assert_eq!(ending(Ok(0), false),
                   (1, Some("the toolbox closed the connection before replying (token refused?)".into())));
        assert_eq!(ending(Ok(0), true), (0, None));
        assert_eq!(ending(Err(std::io::Error::other("reset")), true), (1, Some("relaying from the toolbox failed: reset".into())));
    }

    #[test]
    fn connecting_is_retried_within_the_window() {
        let mut tries = 0;
        let third = retrying(Duration::from_secs(5), Duration::ZERO, || {
            tries += 1;
            if tries < 3 { Err(tries) } else { Ok(tries) }
        });
        assert_eq!(third, Ok(3));
        let start = Instant::now();
        let never: Result<(), &str> = retrying(Duration::from_millis(50), Duration::from_millis(10), || Err("no"));
        assert_eq!(never, Err("no"));
        assert!(start.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn errors_end_the_copy() {
        assert_eq!(copy(&mut Broken, &mut Flushes::default()).unwrap_err().to_string(), "read broke");
        assert_eq!(copy(&mut Chunks(vec![b"x"]), &mut Broken).unwrap_err().to_string(), "write broke");
    }

    fn parsed(args: &[&str]) -> Result<Command, lexopt::Error> {
        parse(args.iter().map(OsString::from))
    }

    #[test]
    fn each_option_is_accepted_alone() {
        assert_eq!(parsed(&["--version"]).unwrap(),          Command::Version);
        assert_eq!(parsed(&["--check-data"]).unwrap(),       Command::CheckData);
        assert_eq!(parsed(&["--socket", "a.sock"]).unwrap(), relay_of("a.sock", None));
        assert_eq!(parsed(&["--socket=a.sock"]).unwrap(),    relay_of("a.sock", None));
    }

    #[test]
    fn a_trailing_double_dash_ends_the_options() {
        assert_eq!(parsed(&["--version", "--"]).unwrap(),          Command::Version);
        assert_eq!(parsed(&["--check-data", "--"]).unwrap(),       Command::CheckData);
        assert_eq!(parsed(&["--socket", "a", "--"]).unwrap(),      relay_of("a", None));
    }

    fn relay_of(socket: &str, log_level: Option<&str>) -> Command {
        Command::Relay { socket: socket.into(), log_level: log_level.map(String::from) }
    }

    #[test]
    fn the_log_level_goes_with_the_socket_in_either_order() {
        assert_eq!(parsed(&["--socket", "a", "--log-level", "debug"]).unwrap(), relay_of("a", Some("debug")));
        assert_eq!(parsed(&["--log-level=trace", "--socket=a"]).unwrap(),        relay_of("a", Some("trace")));
    }

    #[test]
    fn anything_else_is_refused() {
        for args in [&[][..], &["--socket"], &["--socket", "a", "b"], &["--bogus"], &["-x"], &["a.sock"],
                     &["--version", "--check-data"], &["--check-data", "x"], &["--socket", "a", "--version"],
                     &["--log-level", "debug"], &["--log-level"], &["--version", "--log-level", "debug"],
                     &["--socket", "a", "--socket", "b"], &["--socket", "a", "--log-level", "x", "--log-level", "y"],
                     &["--version=x"], &["--check-data=x"], &["--", "--socket", "a"], &["--socket", "a", "--", "b"],
                     &["--version", "--", "b"]] {
            assert!(parsed(args).is_err(), "{args:?}");
        }
    }

    #[test]
    fn a_value_that_is_not_utf8_is_refused() {
        use std::os::unix::ffi::OsStringExt;
        let bad = OsString::from_vec(vec![b'a', 0xff]);
        for args in [vec![OsString::from("--socket"), bad.clone()], vec![OsString::from("--socket=a"), OsString::from("--log-level"), bad]] {
            assert!(parse(args.clone()).is_err(), "{args:?}");
        }
    }

    #[test]
    fn the_reason_is_named() {
        let reason = |args: &[&str]| parsed(args).unwrap_err().to_string();
        assert_eq!(reason(&["--socket"]), "missing argument for option '--socket'");
        assert_eq!(reason(&["--bogus"]), "invalid option '--bogus'");
        assert_eq!(reason(&[]), "no option given");
    }
}
