pub mod app;
pub mod keymap;
pub mod logs;
mod terminal;
pub mod ui;

use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use anyhow::Result;
use crossterm::event::{Event, EventStream, KeyEventKind};
use futures::StreamExt;
use ratatui::DefaultTerminal;
use tokio::{
    signal::unix::{SignalKind, signal},
    sync::{Notify, mpsc, watch},
    task::JoinSet,
    time::{Instant, MissedTickBehavior, interval, timeout_at},
};

use crate::{
    cli::Cli,
    launchd::{
        backend::Launchd,
        launchctl::Runner,
        logs::{LogEvent, LogRequest, follow_requests},
        model::ServiceId,
        plist::read_text,
    },
};

use app::{App, Effect, Msg, Paged};

const REFRESH: Duration = Duration::from_secs(2);
const FRAME: Duration = Duration::from_millis(16);

/// Run the UI until the user quits, restoring the terminal however it ends.
/// `log_program` is `/usr/bin/log`, or a stand-in for it.
pub async fn run<R: Runner>(launchd: Launchd<R>, log_program: &Path, cli: &Cli) -> Result<()> {
    // Also installs a panic hook that restores the terminal.
    let mut terminal = ratatui::try_init()?;
    let result = event_loop(&mut terminal, launchd, log_program.into(), App::new(cli)).await;
    ratatui::restore();
    result
}

async fn event_loop<R: Runner>(
    terminal: &mut DefaultTerminal,
    launchd: Launchd<R>,
    log_program: PathBuf,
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
    let requests = Requests {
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
    tasks.spawn(inspect(launchd, inspect_rx, tx.clone()));
    tasks.spawn(read_plists(plist_rx, tx.clone()));
    tasks.spawn(follow_requests(log_program, follow_rx, log_tx));

    let mut next_frame = Instant::now();
    while !app.quit {
        // Draw as soon as a frame is due, however fast messages come in.
        if app.dirty && Instant::now() >= next_frame {
            terminal.draw(|frame| ui::draw(frame, &mut app))?;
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
        for effect in app.update(msg) {
            let Some(paged) = requests.send(effect) else {
                continue;
            };
            input.shutdown().await;
            if let Err(e) = terminal::page(terminal, paged).await {
                app.notice = Some(format!("{e:#}"));
            }
            input.spawn(read_input(tx.clone()));
            app.dirty = true;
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
    refresh: Arc<Notify>,
    inspect: watch::Sender<Option<ServiceId>>,
    plist: watch::Sender<Option<PathBuf>>,
    follow: watch::Sender<LogRequest>,
}

impl Requests {
    /// Paging needs the terminal, so it is handed back to the caller.
    fn send(&self, effect: Effect) -> Option<Paged> {
        match effect {
            Effect::Refresh => self.refresh.notify_one(),
            Effect::Inspect(id) => drop(self.inspect.send_replace(id)),
            Effect::ReadPlist(path) => drop(self.plist.send_replace(path)),
            Effect::FollowLog(request) => drop(self.follow.send_replace(request)),
            Effect::Page(paged) => return Some(paged),
        }
        None
    }
}

async fn read_input(tx: mpsc::Sender<Msg>) {
    let mut events = EventStream::new();
    while let Some(Ok(event)) = events.next().await {
        let msg = match event {
            Event::Key(key) if key.kind != KeyEventKind::Release => Msg::Key(key),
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
    let mut ticks = interval(REFRESH);
    ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            _ = ticks.tick() => {}
            () = refresh.notified() => launchd.forget_origins(),
        }
        if tx
            .send(Msg::Snapshot(launchd.snapshot().await))
            .await
            .is_err()
        {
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
