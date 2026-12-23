use std::{process::Stdio, time::Duration};

use tokio::{process::Command, time::timeout};

const LAUNCHCTL: &str = "/bin/launchctl";
const TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LaunchctlError {
    #[error("launchctl {command}: {message}")]
    Failed { command: String, message: String },
    #[error("launchctl {command}: no answer after {}s", TIMEOUT.as_secs())]
    TimedOut { command: String },
}

/// Runs `launchctl`. Tests swap in captured output here, so they never touch
/// real services.
pub trait Runner: Send + Sync + 'static {
    fn run(&self, args: &[&str]) -> impl Future<Output = Result<String, LaunchctlError>> + Send;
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
}
