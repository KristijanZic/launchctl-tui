pub mod app;
mod input;
pub mod keymap;
pub mod layout;
pub mod logs;
pub mod modal;
mod terminal;
pub mod ui;

use std::{
    collections::VecDeque,
    io::stdout,
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::Duration,
};

use anyhow::Result;
use crossterm::{
    clipboard::CopyToClipboard,
    event::{Event, EventStream, KeyEventKind},
    execute,
};
use futures::StreamExt;
use ratatui::DefaultTerminal;
use tokio::{
    io::AsyncWriteExt,
    process::Command,
    signal::unix::{SignalKind, signal},
    sync::{Notify, mpsc, watch},
    task::JoinSet,
    time::{Instant, sleep, timeout_at},
};

use crate::{
    cli::Cli,
    launchd::{
        actions::Job,
        backend::Launchd,
        launchctl::Runner,
        logs::{LogEvent, LogRequest, follow_requests},
        model::ServiceId,
        plist::read_text,
    },
};

use app::{App, Effect, Msg};
use layout::Layout;

const REFRESH: Duration = Duration::from_secs(2);
const REFRESH_SOON: Duration = Duration::from_secs(1);
const FRAME: Duration = Duration::from_millis(16);

/// Programs the UI runs, which tests replace.
#[derive(Debug, Clone)]
pub struct Tools {
    /// Reads the unified log.
    pub log: PathBuf,
    /// Copies its input to the clipboard.
    pub clipboard: PathBuf,
    /// Keeps the sizes of the panes, if they should outlast this run.
    pub layout: Option<PathBuf>,
}

impl Default for Tools {
    fn default() -> Self {
        Self {
            log: "/usr/bin/log".into(),
            clipboard: "/usr/bin/pbcopy".into(),
            layout: None,
        }
    }
}

/// Run the UI until the user quits, restoring the terminal however it ends.
pub async fn run<R: Runner>(launchd: Launchd<R>, tools: Tools, cli: &Cli) -> Result<()> {
    let mut terminal = terminal::start()?;
    let mut app = App::new(cli);
    if let Some(path) = &tools.layout {
        app.restore(Layout::load(path));
    }
    let result = event_loop(&mut terminal, launchd, tools, app).await;
    terminal::give_back();
    result
}

async fn event_loop<R: Runner>(
    terminal: &mut DefaultTerminal,
    launchd: Launchd<R>,
    tools: Tools,
    mut app: App,
) -> Result<()> {
    let (tx, rx) = mpsc::channel(256);
    let (log_tx, log_rx) = mpsc::channel(64);
    let mut inbox = Inbox { rx, log_rx };

    // Watch channels hold only the newest request, so scrolling past a row
    // never queues work for it.
    let refresh = Arc::new(Notify::new());
    let (inspect_tx, inspect_rx) = watch::channel(None);
    let (plist_tx, plist_rx) = watch::channel(None);
    let (follow_tx, follow_rx) = watch::channel(LogRequest::default());
    let (job_tx, job_rx) = mpsc::channel(1);
    let requests = Requests {
        jobs: job_tx,
        refresh: refresh.clone(),
        inspect: inspect_tx,
        plist: plist_tx,
        follow: follow_tx,
    };

    // Dropping a set stops its tasks. Input has its own, so that it can stop
    // while another program uses the terminal.
    let mut input = JoinSet::new();
    input.spawn(read_input(tx.clone()));
    let mut tasks = JoinSet::new();
    let launchd = Arc::new(launchd);
    tasks.spawn(watch_signals(tx.clone()));
    tasks.spawn(poll(launchd.clone(), refresh, tx.clone()));
    tasks.spawn(inspect(launchd.clone(), inspect_rx, tx.clone()));
    tasks.spawn(work(launchd.clone(), job_rx, tx.clone()));
    tasks.spawn(read_plists(plist_rx, tx.clone()));
    tasks.spawn(follow_requests(tools.log, follow_rx, log_tx));

    let mut next_frame = Instant::now();
    while !app.quit {
        // Draw as soon as a frame is due, however fast messages come in.
        if app.dirty && Instant::now() >= next_frame {
            terminal.draw(|frame| ui::draw(frame, &mut app))?;
            terminal::show_resizing(app.at_divider());
            app.dirty = false;
            next_frame = Instant::now() + FRAME;
            continue;
        }
        let msg = if app.dirty {
            match timeout_at(next_frame, inbox.next()).await {
                Ok(msg) => msg,
                Err(_) => continue,
            }
        } else {
            inbox.next().await
        };
        let mut effects = VecDeque::from(app.update(msg));
        while let Some(effect) = effects.pop_front() {
            let Some(effect) = requests.send(effect) else {
                continue;
            };
            if let Effect::Copy(text) = effect {
                tasks.spawn(copy(tools.clipboard.clone(), text, tx.clone()));
                continue;
            }
            if let Effect::SaveLayout(layout) = effect {
                // Done right here, so that quitting can't cut it short.
                if let Some(path) = &tools.layout
                    && let Err(e) = layout.save(path)
                {
                    let message = format!("Can't save the pane sizes: {e}");
                    effects.extend(app.update(Msg::Failure(message)));
                }
                continue;
            }
            // What's left needs the terminal, so stop reading from it.
            input.shutdown().await;
            let outcome = match effect {
                Effect::Page(paged) => terminal::page(terminal, paged).await?,
                Effect::Edit(request) => Some(terminal::edit(terminal, request).await?),
                Effect::Authorize(job) => Some(terminal::authorize(terminal, &launchd, job).await?),
                _ => None,
            };
            input.spawn(read_input(tx.clone()));
            app.dirty = true;
            if let Some(msg) = outcome {
                effects.extend(app.update(msg));
            }
        }
    }
    Ok(())
}

/// Everything the UI reacts to.
struct Inbox {
    rx: mpsc::Receiver<Msg>,
    log_rx: mpsc::Receiver<(u64, LogEvent)>,
}

impl Inbox {
    async fn next(&mut self) -> Msg {
        tokio::select! {
            // A busy log must not hold up the keyboard.
            biased;
            Some(msg) = self.rx.recv() => msg,
            Some((generation, event)) = self.log_rx.recv() => Msg::Log(generation, event),
            else => Msg::Quit,
        }
    }
}

/// Where effects go to be carried out.
struct Requests {
    jobs: mpsc::Sender<Job>,
    refresh: Arc<Notify>,
    inspect: watch::Sender<Option<ServiceId>>,
    plist: watch::Sender<Option<PathBuf>>,
    follow: watch::Sender<LogRequest>,
}

impl Requests {
    /// Effects that aren't for a task are handed back to the caller.
    fn send(&self, effect: Effect) -> Option<Effect> {
        match effect {
            Effect::Refresh => self.refresh.notify_one(),
            Effect::Inspect(id) => drop(self.inspect.send_replace(id)),
            Effect::ReadPlist(path) => drop(self.plist.send_replace(path)),
            Effect::FollowLog(request) => drop(self.follow.send_replace(request)),
            // The app runs one job at a time, so there is always room.
            Effect::Perform(job) => drop(self.jobs.try_send(job)),
            Effect::Page(_)
            | Effect::Edit(_)
            | Effect::Authorize(_)
            | Effect::Copy(_)
            | Effect::SaveLayout(_) => {
                return Some(effect);
            }
        }
        None
    }
}

async fn read_input(tx: mpsc::Sender<Msg>) {
    let mut events = EventStream::new();
    while let Some(Ok(event)) = events.next().await {
        let msg = match event {
            Event::Key(key) if key.kind != KeyEventKind::Release => Msg::Key(key),
            Event::Mouse(mouse) => Msg::Mouse(mouse),
            Event::FocusLost => Msg::FocusLost,
            Event::Resize(..) => Msg::Resize,
            _ => continue,
        };
        if tx.send(msg).await.is_err() {
            return;
        }
    }
    // The terminal is gone, so there is nothing left to show.
    let _ = tx.send(Msg::Quit).await;
}

/// Copy with the system's tool, and through the terminal as well: over SSH
/// only the terminal is on the user's own machine.
async fn copy(program: PathBuf, text: String, tx: mpsc::Sender<Msg>) {
    // Terminals drop longer sequences, or worse, print them.
    if text.len() <= 50_000 {
        let _ = execute!(stdout(), CopyToClipboard::to_clipboard_from(&text));
    }
    if let Err(e) = pipe_to(&program, &text).await {
        let message = format!("Can't copy with {}: {e}", program.display());
        let _ = tx.send(Msg::Failure(message)).await;
    }
}

async fn pipe_to(program: &Path, text: &str) -> std::io::Result<()> {
    let mut child = Command::new(program)
        // Without this pbcopy may not treat its input as UTF-8.
        .env("LC_CTYPE", "UTF-8")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(text.as_bytes()).await?;
    }
    let status = child.wait().await?;
    if status.success() {
        Ok(())
    } else {
        Err(std::io::Error::other(status.to_string()))
    }
}

async fn watch_signals(tx: mpsc::Sender<Msg>) {
    // Listening for SIGINT stops it from killing us. In our own UI Ctrl+C is an
    // ordinary key; the signal only comes when a pager or editor is running.
    let _interrupt = signal(SignalKind::interrupt());
    let (Ok(mut term), Ok(mut hangup)) = (
        signal(SignalKind::terminate()),
        signal(SignalKind::hangup()),
    ) else {
        return;
    };
    tokio::select! {
        _ = term.recv() => {}
        _ = hangup.recv() => {}
    }
    let _ = tx.send(Msg::Quit).await;
}

async fn poll<R: Runner>(launchd: Arc<Launchd<R>>, refresh: Arc<Notify>, tx: mpsc::Sender<Msg>) {
    let mut wait = Duration::ZERO;
    // Services keep changing for a moment after an action, so look more often.
    let mut soon = 0;
    loop {
        tokio::select! {
            () = sleep(wait) => {}
            () = refresh.notified() => {
                launchd.forget_origins();
                soon = 3;
            }
        }
        wait = if soon > 0 { REFRESH_SOON } else { REFRESH };
        soon = i32::max(soon - 1, 0);
        if tx
            .send(Msg::Snapshot(launchd.snapshot().await))
            .await
            .is_err()
        {
            return;
        }
    }
}

async fn work<R: Runner>(
    launchd: Arc<Launchd<R>>,
    mut jobs: mpsc::Receiver<Job>,
    tx: mpsc::Sender<Msg>,
) {
    while let Some(mut job) = jobs.recv().await {
        let result = launchd.perform(&mut job, false).await;
        if tx.send(Msg::JobDone(job, result)).await.is_err() {
            return;
        }
    }
}

async fn inspect<R: Runner>(
    launchd: Arc<Launchd<R>>,
    mut selected: watch::Receiver<Option<ServiceId>>,
    tx: mpsc::Sender<Msg>,
) {
    while selected.changed().await.is_ok() {
        let Some(id) = selected.borrow_and_update().clone() else {
            continue;
        };
        let result = launchd.inspect(&id).await.map_err(|e| e.to_string());
        if tx.send(Msg::Inspected(id, Box::new(result))).await.is_err() {
            return;
        }
    }
}

async fn read_plists(mut wanted: watch::Receiver<Option<PathBuf>>, tx: mpsc::Sender<Msg>) {
    while wanted.changed().await.is_ok() {
        let Some(path) = wanted.borrow_and_update().clone() else {
            continue;
        };
        let read = tokio::task::spawn_blocking(move || {
            let text = read_text(&path);
            (path, text)
        });
        let Ok((path, text)) = read.await else {
            continue;
        };
        if tx.send(Msg::PlistText(path, text)).await.is_err() {
            return;
        }
    }
}
