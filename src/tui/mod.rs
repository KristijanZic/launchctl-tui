pub mod app;
pub mod keymap;
pub mod ui;

use std::{sync::Arc, time::Duration};

use anyhow::Result;
use crossterm::event::{Event, EventStream, KeyEventKind};
use futures::StreamExt;
use tokio::{
    signal::unix::{SignalKind, signal},
    sync::{Notify, mpsc, watch},
    time::{Instant, MissedTickBehavior, interval, timeout_at},
};

use crate::{
    cli::Cli,
    launchd::{backend::Launchd, launchctl::Runner, model::ServiceId},
};

use app::{App, Effect, Msg};

const REFRESH: Duration = Duration::from_secs(2);
const FRAME: Duration = Duration::from_millis(16);

/// Run the UI until the user quits, restoring the terminal however it ends.
pub async fn run<R: Runner>(launchd: Launchd<R>, cli: &Cli) -> Result<()> {
    // Also installs a panic hook that restores the terminal.
    let mut terminal = ratatui::try_init()?;
    let result = event_loop(&mut terminal, Arc::new(launchd), App::new(cli)).await;
    ratatui::restore();
    result
}

async fn event_loop<R: Runner>(
    terminal: &mut ratatui::DefaultTerminal,
    launchd: Arc<Launchd<R>>,
    mut app: App,
) -> Result<()> {
    let (tx, mut rx) = mpsc::channel(256);
    let refresh = Arc::new(Notify::new());
    // A watch channel holds only the newest selection, so scrolling past a row
    // never queues work for it.
    let (selection, selected) = watch::channel(None);

    // Dropping the set on return stops every task.
    let mut tasks = tokio::task::JoinSet::new();
    tasks.spawn(read_input(tx.clone()));
    tasks.spawn(watch_signals(tx.clone()));
    tasks.spawn(poll(launchd.clone(), refresh.clone(), tx.clone()));
    tasks.spawn(inspect(launchd, selected, tx));

    let mut next_frame = Instant::now();
    while !app.quit {
        if app.dirty {
            // Fold in whatever arrives before the next frame is due.
            while let Ok(Some(msg)) = timeout_at(next_frame, rx.recv()).await {
                handle(&mut app, msg, &refresh, &selection);
                if app.quit {
                    return Ok(());
                }
            }
            terminal.draw(|frame| ui::draw(frame, &mut app))?;
            app.dirty = false;
            next_frame = Instant::now() + FRAME;
        }
        let Some(msg) = rx.recv().await else { break };
        handle(&mut app, msg, &refresh, &selection);
    }
    Ok(())
}

fn handle(app: &mut App, msg: Msg, refresh: &Notify, selection: &watch::Sender<Option<ServiceId>>) {
    for effect in app.update(msg) {
        match effect {
            Effect::Refresh => refresh.notify_one(),
            Effect::Inspect(id) => {
                selection.send_replace(id);
            }
        }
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
