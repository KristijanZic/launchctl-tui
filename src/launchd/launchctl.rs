use std::{fmt, process::Stdio, time::Duration};

use tokio::{process::Command, time::timeout};

const LAUNCHCTL: &str = "/bin/launchctl";
const SUDO: &str = "/usr/bin/sudo";
const TIMEOUT: Duration = Duration::from_secs(5);
/// Changes can wait for a service to shut down, which takes a while.
const CHANGE_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LaunchctlError {
    #[error("launchctl {command}: {message}")]
    Failed { command: String, message: String },
    #[error("launchctl {command}: no answer after {}s", TIMEOUT.as_secs())]
    TimedOut { command: String },
}

/// A command that changes something.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invocation {
    pub program: &'static str,
    pub args: Vec<String>,
    pub root: bool,
}

impl Invocation {
    pub fn launchctl(args: &[&str], root: bool) -> Self {
        Self {
            program: LAUNCHCTL,
            args: args.iter().map(|&arg| arg.to_owned()).collect(),
            root,
        }
    }
}

/// The command as someone would type it.
impl fmt::Display for Invocation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.root {
            f.write_str("sudo ")?;
        }
        f.write_str(self.program.rsplit('/').next().unwrap_or(self.program))?;
        for arg in &self.args {
            if arg.contains(|c: char| c.is_whitespace() || "'\"$`\\".contains(c)) {
                write!(f, " '{}'", arg.replace('\'', r"'\''"))?;
            } else {
                write!(f, " {arg}")?;
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChangeError {
    /// `sudo` needs a password, and nothing was run.
    NeedsPassword,
    Failed(String),
}

/// Runs `launchctl`. Tests swap in captured output here, so they never touch
/// real services.
pub trait Runner: Send + Sync + 'static {
    fn run(&self, args: &[&str]) -> impl Future<Output = Result<String, LaunchctlError>> + Send;

    /// Change something. `may_prompt` says `sudo` may use the terminal to ask
    /// for a password, which is only safe while the UI isn't using it.
    fn change(
        &self,
        command: &Invocation,
        may_prompt: bool,
    ) -> impl Future<Output = Result<(), ChangeError>> + Send;
}

/// The real `/bin/launchctl`.
#[derive(Debug, Default)]
pub struct Launchctl;

impl Runner for Launchctl {
    async fn run(&self, args: &[&str]) -> Result<String, LaunchctlError> {
        let command = args.join(" ");
        let output = Command::new(LAUNCHCTL)
            .args(args)
            .stdin(Stdio::null())
            .kill_on_drop(true)
            .output();
        let failed = |message: String| LaunchctlError::Failed {
            command: command.clone(),
            message,
        };
        match timeout(TIMEOUT, output).await {
            Err(_) => Err(LaunchctlError::TimedOut { command }),
            Ok(Err(e)) => Err(failed(e.to_string())),
            Ok(Ok(output)) if output.status.success() => {
                Ok(String::from_utf8_lossy(&output.stdout).into_owned())
            }
            Ok(Ok(output)) => {
                let stderr = String::from_utf8_lossy(&output.stderr);
                // The last line is specific; earlier ones say "Bad request."
                let message = stderr.lines().rfind(|line| !line.trim().is_empty());
                Err(failed(
                    message.map_or_else(|| output.status.to_string(), str::to_owned),
                ))
            }
        }
    }
    async fn change(&self, invocation: &Invocation, may_prompt: bool) -> Result<(), ChangeError> {
        let mut command = if invocation.root {
            let mut sudo = Command::new(SUDO);
            if !may_prompt {
                sudo.arg("-n");
            }
            // sudo prompts on the terminal itself, so its output can be piped.
            sudo.arg("--").arg(invocation.program);
            sudo
        } else {
            Command::new(invocation.program)
        };
        // Not killed on timeout or exit: a half-finished change is worse than
        // one that finishes unobserved.
        let output = command
            .args(&invocation.args)
            .env("LC_ALL", "C")
            .stdin(Stdio::null())
            .output();
        let output = match timeout(CHANGE_TIMEOUT, output).await {
            Err(_) => {
                return Err(ChangeError::Failed(format!(
                    "{invocation}: still not finished after {}s",
                    CHANGE_TIMEOUT.as_secs()
                )));
            }
            Ok(Err(e)) => return Err(ChangeError::Failed(format!("{invocation}: {e}"))),
            Ok(Ok(output)) => output,
        };
        if output.status.success() {
            return Ok(());
        }
        let stderr = String::from_utf8_lossy(&output.stderr);
        if invocation.root && !may_prompt && stderr.starts_with("sudo:") {
            return Err(ChangeError::NeedsPassword);
        }
        let lines: Vec<&str> = stderr
            .lines()
            .filter(|line| !line.trim().is_empty())
            .collect();
        Err(ChangeError::Failed(if lines.is_empty() {
            format!("{invocation}: {}", output.status)
        } else {
            lines.join(" ")
        }))
    }
}
