//! Running the system `git` without console windows, prompts or hangs.
use super::GitResult;
use std::io::{Read, Write};
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Network commands are killed after this long without any output. Generous so
/// that an interactive credential manager login still has time to finish.
const NETWORK_IDLE: Duration = Duration::from_secs(300);

/// How long to keep draining the pipes after git exited (a daemon spawned by
/// git may inherit them and never close them).
const DRAIN_AFTER_EXIT: Duration = Duration::from_millis(500);

pub(super) struct Output {
    pub code: i32,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

impl Output {
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.stdout).into_owned()
    }

    /// stderr and stdout combined, with progress meters collapsed.
    pub fn message(&self) -> String {
        let mut all = String::from_utf8_lossy(&self.stderr).into_owned();
        if !all.is_empty() && !all.ends_with('\n') {
            all.push('\n');
        }
        all.push_str(&String::from_utf8_lossy(&self.stdout));
        all.split('\n')
            // A progress line is rewritten with '\r'; keep its last state.
            .filter_map(|l| l.trim_end_matches('\r').rsplit('\r').next())
            .map(str::trim_end)
            .filter(|l| !l.is_empty())
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn error(&self) -> String {
        let msg = self.message();
        if msg.is_empty() { format!("git failed with exit code {}", self.code) } else { msg }
    }
}

pub(super) struct Git<'a> {
    repo: &'a Path,
    args: Vec<String>,
    input: Option<Vec<u8>>,
    read_only: bool,
    idle_timeout: Option<Duration>,
    env: Vec<(&'static str, &'static str)>,
}

/// A command that only reads: never takes optional locks (index.lock).
pub(super) fn read<'a>(repo: &'a Path, args: &[&str]) -> Git<'a> {
    Git { read_only: true, ..write(repo, args) }
}

/// A command that modifies the repository.
pub(super) fn write<'a>(repo: &'a Path, args: &[&str]) -> Git<'a> {
    Git {
        repo,
        args: args.iter().map(|s| s.to_string()).collect(),
        input: None,
        read_only: false,
        idle_timeout: None,
        env: Vec::new(),
    }
}

impl Git<'_> {
    pub fn args<S: AsRef<str>>(mut self, args: &[S]) -> Self {
        self.args.extend(args.iter().map(|s| s.as_ref().to_string()));
        self
    }

    pub fn input(mut self, data: Vec<u8>) -> Self {
        self.input = Some(data);
        self
    }

    pub fn env(mut self, key: &'static str, value: &'static str) -> Self {
        self.env.push((key, value));
        self
    }

    pub fn network(mut self) -> Self {
        self.idle_timeout = Some(NETWORK_IDLE);
        self
    }

    #[cfg(test)]
    pub fn idle_timeout(mut self, d: Duration) -> Self {
        self.idle_timeout = Some(d);
        self
    }

    fn command(&self) -> Command {
        let mut c = Command::new("git");
        c.current_dir(self.repo)
            .args(["-c", "core.quotepath=false", "-c", "color.ui=false"])
            .args(&self.args)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_MERGE_AUTOEDIT", "no")
            .env("GIT_EDITOR", "true")
            // Never inherit a repository location from whoever started us.
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .stdin(if self.input.is_some() { Stdio::piped() } else { Stdio::null() })
            .creation_flags(CREATE_NO_WINDOW);
        c.envs(self.env.iter().copied());
        if self.read_only {
            c.env("GIT_OPTIONAL_LOCKS", "0");
        }
        c
    }

    /// Run and return the raw result whatever the exit code is.
    pub fn output(&self) -> GitResult<Output> {
        if !self.repo.is_dir() {
            return Err(format!("Folder not found: {}", self.repo.display()));
        }
        let mut child = self.command().spawn().map_err(|e| format!("Cannot run git: {e}"))?;

        if let (Some(mut pipe), Some(data)) = (child.stdin.take(), self.input.clone()) {
            // Own thread so a full stdout pipe cannot deadlock us; dropping closes stdin.
            thread::spawn(move || {
                let _ = pipe.write_all(&data);
            });
        }

        let (tx, rx) = mpsc::channel::<(bool, Vec<u8>)>();
        pump(child.stdout.take().expect("piped stdout"), false, tx.clone());
        pump(child.stderr.take().expect("piped stderr"), true, tx);

        let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
        let mut last_output = Instant::now();
        loop {
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok((is_err, chunk)) => {
                    last_output = Instant::now();
                    if is_err { &mut stderr } else { &mut stdout }.extend_from_slice(&chunk);
                }
                Err(RecvTimeoutError::Disconnected) => break,
                Err(RecvTimeoutError::Timeout) => {
                    let exited = matches!(child.try_wait(), Ok(Some(_)));
                    if exited && last_output.elapsed() >= DRAIN_AFTER_EXIT {
                        break;
                    }
                    if !exited && self.idle_timeout.is_some_and(|t| last_output.elapsed() >= t) {
                        kill_tree(&mut child);
                        return Err(format!(
                            "git timed out (no output for {} s) and was stopped.\n{}",
                            last_output.elapsed().as_secs(),
                            String::from_utf8_lossy(&stderr).trim()
                        ));
                    }
                }
            }
        }
        let status = child.wait().map_err(|e| format!("git did not finish: {e}"))?;
        Ok(Output { code: status.code().unwrap_or(-1), stdout, stderr })
    }

    /// Run, failing on a non-zero exit code.
    pub fn run(&self) -> GitResult<Output> {
        let mut attempt = 0;
        loop {
            let out = self.output()?;
            if out.code == 0 {
                return Ok(out);
            }
            // Somebody else (an agent) holds the index for a moment: try again.
            let locked = !self.read_only
                && String::from_utf8_lossy(&out.stderr).contains("index.lock': File exists");
            if !locked || attempt >= 5 {
                return Err(out.error());
            }
            attempt += 1;
            thread::sleep(Duration::from_millis(100 * attempt));
        }
    }
}

fn pump(mut pipe: impl Read + Send + 'static, is_err: bool, tx: mpsc::Sender<(bool, Vec<u8>)>) {
    thread::spawn(move || {
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            match pipe.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if tx.send((is_err, buf[..n].to_vec())).is_err() {
                        break;
                    }
                }
            }
        }
    });
}

/// git starts helpers (ssh, git-remote-https); stop all of them.
fn kill_tree(child: &mut Child) {
    let _ = Command::new("taskkill")
        .args(["/T", "/F", "/PID", &child.id().to_string()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .status();
    let _ = child.kill();
    let _ = child.wait();
}
