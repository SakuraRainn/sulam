//! Runs Xray and Hysteria as child processes: starts them, restarts them
//! when they stop, and passes their output through the filter
//! ([`crate::filter`]) before it reaches the journal.
//!
//! sulam-node's own systemd unit is the only unit
//! (server/installer/src/system/units.rs); the children run in its sandbox,
//! as `sulam`, with an empty environment apart from what is set here.

use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use tokio::io::{AsyncBufReadExt as _, AsyncRead, BufReader};
use tokio::process::Command;
use tokio::sync::{Notify, watch};

use crate::filter::{self, Verdict};
use crate::{info, log, util, warn};

pub struct Program {
    pub name: &'static str,
    pub bin: PathBuf,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
}

pub type BeforeStart =
    Box<dyn FnMut() -> Pin<Box<dyn Future<Output = Result<(), String>> + Send>> + Send>;

/// A run this long resets the restart backoff.
const STABLE: Duration = Duration::from_secs(60);

/// Keeps `prog` running until `shutdown` turns true. `before_start` runs
/// before every start (it writes the config). `restart` stops the program
/// and starts it again at once. `running` tells whether it is up.
pub async fn supervise(
    prog: Program,
    mut before_start: BeforeStart,
    running: Arc<AtomicBool>,
    restart: Arc<Notify>,
    mut shutdown: watch::Receiver<bool>,
) {
    let mut attempt: u32 = 0;
    loop {
        if *shutdown.borrow() {
            return;
        }
        let mut delay = None;
        match before_start().await {
            Err(e) => {
                warn!("cannot prepare {}: {e}", prog.name);
                delay = Some(util::backoff(attempt));
            }
            Ok(()) => match spawn(&prog) {
                Err(e) => {
                    warn!("cannot start {}: {e}", prog.name);
                    delay = Some(util::backoff(attempt));
                }
                Ok(mut child) => {
                    running.store(true, Ordering::SeqCst);
                    let started = Instant::now();
                    let mut restarted = false;
                    tokio::select! {
                        status = child.wait() => {
                            let how = match status {
                                Ok(s) => s.to_string(),
                                Err(e) => e.to_string(),
                            };
                            warn!("{} stopped ({how}); starting it again", prog.name);
                        }
                        _ = restart.notified() => {
                            info!("restarting {}", prog.name);
                            let _ = child.kill().await;
                            restarted = true;
                        }
                        _ = shutdown.changed() => {
                            let _ = child.kill().await;
                            running.store(false, Ordering::SeqCst);
                            return;
                        }
                    }
                    running.store(false, Ordering::SeqCst);
                    if started.elapsed() >= STABLE || restarted {
                        attempt = 0;
                    }
                    if !restarted {
                        delay = Some(util::backoff(attempt));
                    }
                }
            },
        }
        if let Some(d) = delay {
            attempt = attempt.saturating_add(1);
            tokio::select! {
                _ = tokio::time::sleep(d) => {}
                _ = shutdown.changed() => return,
            }
        }
    }
}

fn spawn(prog: &Program) -> std::io::Result<tokio::process::Child> {
    let mut cmd = Command::new(&prog.bin);
    cmd.args(&prog.args)
        .env_clear()
        .envs(prog.env.iter().map(|(k, v)| (k.as_str(), v.as_str())))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut child = cmd.spawn()?;
    if let Some(out) = child.stdout.take() {
        tokio::spawn(pump(prog.name, out));
    }
    if let Some(err) = child.stderr.take() {
        tokio::spawn(pump(prog.name, err));
    }
    Ok(child)
}

/// Reads lines from a child and passes on only those the filter lets
/// through. Dropped lines leave no trace: not even a count or a notice,
/// whose time could tell when a buyer connected.
pub async fn pump<R: AsyncRead + Unpin>(name: &'static str, r: R) {
    pump_to(r, |line| log::child_line(name, line)).await;
}

pub async fn pump_to<R: AsyncRead + Unpin>(r: R, mut out: impl FnMut(&str)) {
    let mut reader = BufReader::new(r);
    let mut line: Vec<u8> = Vec::new();
    let mut too_long = false;
    loop {
        let buf = match reader.fill_buf().await {
            Ok(b) => b,
            Err(_) => return,
        };
        if buf.is_empty() {
            if !line.is_empty()
                && !too_long
                && let Verdict::Pass(l) = filter::judge(&line)
                && !l.is_empty()
            {
                out(&l);
            }
            return;
        }
        let (chunk, done) = match buf.iter().position(|&c| c == b'\n') {
            Some(p) => (&buf[..p], Some(p + 1)),
            None => (buf, None),
        };
        if !too_long {
            line.extend_from_slice(chunk);
            if line.len() > filter::MAX_LINE {
                too_long = true;
                line.clear();
            }
        }
        let used = done.unwrap_or(buf.len());
        reader.consume(used);
        if done.is_some() {
            if !too_long
                && let Verdict::Pass(l) = filter::judge(&line)
                && !l.is_empty()
            {
                out(&l);
            }
            line.clear();
            too_long = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn filtered(input: &[u8]) -> Vec<String> {
        let mut got = Vec::new();
        pump_to(input, |l| got.push(l.to_owned())).await;
        got
    }

    #[tokio::test]
    async fn drops_lines_with_addresses() {
        let input = b"server up and running\n\
            client connected {\"addr\": \"198.51.100.4:40000\", \"id\": \"c1\"}\n\
            TCP error {\"reqAddr\": \"example.com:443\"}\n\
            from [2001:db8::5]:1234\n\
            failed to load config\n\
            no newline at the end";
        assert_eq!(
            filtered(input).await,
            [
                "server up and running",
                "failed to load config",
                "no newline at the end"
            ]
        );
    }

    #[tokio::test]
    async fn drops_overlong_lines_whole() {
        let mut input = vec![b'x'; filter::MAX_LINE + 10];
        input.extend_from_slice(b" 203.0.113.1\nnext\n");
        assert_eq!(filtered(&input).await, ["next"]);
    }

    #[tokio::test]
    async fn restarts_a_program_that_stops() {
        let running = Arc::new(AtomicBool::new(false));
        let restart = Arc::new(Notify::new());
        let (tx, rx) = watch::channel(false);
        let starts = Arc::new(std::sync::atomic::AtomicU32::new(0));
        let s2 = starts.clone();
        let before: BeforeStart = Box::new(move || {
            s2.fetch_add(1, Ordering::SeqCst);
            Box::pin(async { Ok(()) })
        });
        let prog = Program {
            name: "true",
            bin: PathBuf::from("/bin/sh"),
            args: vec!["-c".into(), "exit 0".into()],
            env: vec![],
        };
        let task = tokio::spawn(supervise(prog, before, running, restart, rx));
        // Backoff: 0.5–1 s after the first stop, then 1–2 s.
        tokio::time::sleep(Duration::from_millis(1300)).await;
        assert!(starts.load(Ordering::SeqCst) >= 2);
        tx.send(true).unwrap();
        tokio::time::timeout(Duration::from_secs(5), task)
            .await
            .unwrap()
            .unwrap();
    }
}
