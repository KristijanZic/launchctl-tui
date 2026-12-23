use std::{
    fs::{self, OpenOptions},
    io::Write,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    time::Duration,
};

use launchctl_tui::launchd::logs::{LogEvent, LogRequest, LogTarget, Tail, follow_requests};
use tempfile::TempDir;
use tokio::{
    sync::{mpsc, watch},
    task::JoinHandle,
    time::{sleep, timeout},
};

fn append(path: &Path, text: &str) {
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .unwrap();
    file.write_all(text.as_bytes()).unwrap();
}

/// Events in a form that is easy to compare.
fn describe(events: Vec<LogEvent>) -> Vec<String> {
    events
        .into_iter()
        .flat_map(|event| match event {
            LogEvent::Lines(lines) => lines.into_iter().map(|line| line.text.text).collect(),
            LogEvent::CaughtUp => vec!["<caught up>".into()],
            LogEvent::Problem(problem) => vec![format!("<{problem}>")],
        })
        .collect()
}

fn log_file() -> (TempDir, PathBuf) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("service.log");
    (directory, path)
}

#[test]
fn a_growing_file_is_followed() {
    let (_directory, path) = log_file();
    append(&path, "one\ntwo\n");
    let mut tail = Tail::new(path.clone());
    assert_eq!(describe(tail.poll()), ["one", "two", "<caught up>"]);
    assert_eq!(describe(tail.poll()), [""; 0]);
    append(&path, "thr");
    assert_eq!(describe(tail.poll()), [""; 0]);
    append(&path, "ee\n");
    assert_eq!(describe(tail.poll()), ["three"]);
    // A line that never gets its newline is still shown, a poll later.
    append(&path, "prompt> ");
    assert_eq!(describe(tail.poll()), [""; 0]);
    assert_eq!(describe(tail.poll()), ["prompt> "]);
}

#[test]
fn rotation_loses_nothing() {
    let (directory, path) = log_file();
    append(&path, "old\n");
    let mut tail = Tail::new(path.clone());
    tail.poll();
    append(&path, "last words\n");
    fs::rename(&path, directory.path().join("service.log.0")).unwrap();
    append(&path, "new\n");
    assert_eq!(
        describe(tail.poll()),
        ["last words", "file was replaced", "new"]
    );
}

#[test]
fn truncation_starts_over() {
    let (_directory, path) = log_file();
    append(&path, "a long first line\n");
    let mut tail = Tail::new(path.clone());
    tail.poll();
    fs::write(&path, "new\n").unwrap();
    assert_eq!(describe(tail.poll()), ["file was truncated", "new"]);
}

#[test]
fn a_missing_file_is_reported_once_then_picked_up() {
    let (_directory, path) = log_file();
    let mut tail = Tail::new(path.clone());
    let problem = format!("<{} doesn't exist yet>", path.display());
    assert_eq!(describe(tail.poll()), [problem]);
    assert_eq!(describe(tail.poll()), [""; 0]);
    append(&path, "hello\n");
    assert_eq!(describe(tail.poll()), ["hello", "<caught up>"]);
}

#[test]
fn only_the_end_of_a_big_file_is_read() {
    let (_directory, path) = log_file();
    let text: String = (0..100_000).map(|n| format!("line {n}\n")).collect();
    append(&path, &text);
    let mut tail = Tail::new(path.clone());
    let lines = describe(tail.poll());
    assert_eq!(lines[0], "earlier lines not shown");
    assert!(lines.len() < 30_000);
    // The first line is whole, and none are missing after it.
    let numbers: Vec<usize> = lines[1..lines.len() - 1]
        .iter()
        .map(|line| line.strip_prefix("line ").unwrap().parse().unwrap())
        .collect();
    assert!(numbers.windows(2).all(|pair| pair[0] + 1 == pair[1]));
    assert_eq!(numbers.last(), Some(&99_999));
}

#[test]
fn devices_and_directories_are_refused() {
    for path in ["/dev/null", "/dev/zero", "/tmp"] {
        let events = describe(Tail::new(path.into()).poll());
        assert_eq!(events.len(), 1);
        assert!(events[0].contains("not a regular file"), "{events:?}");
    }
}

/// A stand-in for `/usr/bin/log` that records the PID of every run.
fn fake_log(directory: &Path, stream: &str, show: &str) -> PathBuf {
    let path = directory.join("log");
    let script = format!(
        "#!/bin/sh\n\
         echo $$ >> '{pids}'\n\
         event() {{ echo \"{{\\\"eventType\\\":\\\"logEvent\\\",\\\"timestamp\\\":\\\"2026-01-02 03:04:05.000000+0100\\\",\\\"machTimestamp\\\":$1,\\\"threadID\\\":1,\\\"eventMessage\\\":\\\"$2\\\"}}\"; }}\n\
         case $1 in\n\
         stream) {stream} ;;\n\
         show) {show} ;;\n\
         esac\n",
        pids = directory.join("pids").display(),
    );
    fs::write(&path, script).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    path
}

struct Follower {
    requests: watch::Sender<LogRequest>,
    events: mpsc::Receiver<(u64, LogEvent)>,
    task: JoinHandle<()>,
}

impl Follower {
    fn new(program: PathBuf) -> Self {
        let (requests, wanted) = watch::channel(LogRequest::default());
        let (sender, events) = mpsc::channel(64);
        Self {
            requests,
            events,
            task: tokio::spawn(follow_requests(program, wanted, sender)),
        }
    }

    fn request(&self, generation: u64) {
        self.requests.send_replace(LogRequest {
            generation,
            target: Some(LogTarget::Unified(format!("generation {generation}"))),
        });
    }

    async fn next(&mut self) -> (u64, Vec<String>) {
        let (generation, event) = timeout(Duration::from_secs(5), self.events.recv())
            .await
            .expect("an event in time")
            .unwrap();
        (generation, describe(vec![event]))
    }
}

/// Recorded PIDs that are still running.
fn survivors(directory: &Path) -> (usize, Vec<String>) {
    let pids = fs::read_to_string(directory.join("pids")).unwrap_or_default();
    let alive = pids
        .lines()
        .filter(|pid| {
            let pid = rustix::process::Pid::from_raw(pid.parse().unwrap()).unwrap();
            rustix::process::test_kill_process(pid).is_ok()
        })
        .map(str::to_owned)
        .collect();
    (pids.lines().count(), alive)
}

#[tokio::test]
async fn history_and_stream_join_without_gaps_or_repeats() {
    let directory = tempfile::tempdir().unwrap();
    let program = fake_log(
        directory.path(),
        // "both" and "live" arrive while history is still loading.
        "echo banner; event 200 both; event 300 live; sleep 1; event 200 both; event 400 later; exec sleep 60",
        "sleep 0.4; event 100 old; event 200 both; echo '{\"count\":2,\"finished\":1}'",
    );
    let mut follower = Follower::new(program);
    follower.request(1);
    let lines = ["old", "both", "live"].map(String::from).to_vec();
    assert_eq!(follower.next().await, (1, lines));
    assert_eq!(follower.next().await, (1, vec!["<caught up>".into()]));
    assert_eq!(follower.next().await, (1, vec!["later".into()]));
}

#[tokio::test]
async fn failures_carry_the_reason() {
    let directory = tempfile::tempdir().unwrap();
    let program = fake_log(
        directory.path(),
        "echo 'log: Bad predicate' >&2; exit 64",
        "exit 1",
    );
    let mut follower = Follower::new(program);
    follower.request(1);
    assert_eq!(follower.next().await.1, ["<log: Bad predicate>"]);

    let mut follower = Follower::new("/nonexistent/log".into());
    follower.request(1);
    assert!(follower.next().await.1[0].contains("No such file"));
}

#[tokio::test]
async fn fast_switching_leaves_no_processes_behind() {
    let directory = tempfile::tempdir().unwrap();
    let program = fake_log(
        directory.path(),
        "echo banner; exec sleep 60",
        "exec sleep 60",
    );
    let follower = Follower::new(program);
    for generation in 0..50 {
        follower.request(generation);
        sleep(Duration::from_millis(5)).await;
    }
    assert_eq!(survivors(directory.path()).0, 0, "nothing should start");

    // Let each one start both of its processes before the next replaces it.
    for round in 1..=5 {
        follower.request(50 + round);
        until("both processes start", || {
            survivors(directory.path()).0 == round as usize * 2
        })
        .await;
    }
    until("only the last pair is left", || {
        survivors(directory.path()).1.len() == 2
    })
    .await;

    follower.task.abort();
    let _ = follower.task.await;
    until("nothing is left", || {
        survivors(directory.path()).1.is_empty()
    })
    .await;
}

/// Wait for a condition, however slow the machine is.
async fn until(what: &str, condition: impl Fn() -> bool) {
    for _ in 0..1000 {
        if condition() {
            return;
        }
        sleep(Duration::from_millis(10)).await;
    }
    panic!("timed out waiting until {what}");
}
