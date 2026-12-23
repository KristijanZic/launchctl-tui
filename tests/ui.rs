mod common;

use std::{path::Path, sync::Arc};

use clap::Parser;
use common::{Fake, launchd, plists};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use launchctl_tui::{
    cli::Cli,
    launchd::model::Snapshot,
    tui::{
        app::{App, Effect, Msg, Pane},
        ui,
    },
};
use ratatui::{Terminal, backend::TestBackend};

/// The fixture services, with paths that don't depend on this checkout.
async fn portable_snapshot() -> Snapshot {
    let mut snapshot = common::snapshot().await;
    let portable = |path: &Path| Path::new("/fixtures").join(path.strip_prefix(plists()).unwrap());
    for service in &mut snapshot.services {
        if let Some(plist) = &mut service.plist
            && plist.path.starts_with(plists())
        {
            let plist = Arc::make_mut(plist);
            plist.path = portable(&plist.path);
        }
        for path in &mut service.shadowed {
            *path = portable(path);
        }
    }
    snapshot
}

async fn app(args: &[&str]) -> App {
    let cli = Cli::parse_from([&["launchctl-tui"], args].concat());
    let mut app = App::new(&cli);
    app.update(Msg::Snapshot(portable_snapshot().await));
    app
}

fn press(app: &mut App, code: KeyCode) -> Vec<Effect> {
    app.update(Msg::Key(KeyEvent::new(code, KeyModifiers::NONE)))
}

fn type_text(app: &mut App, text: &str) {
    for c in text.chars() {
        press(app, KeyCode::Char(c));
    }
}

fn selected(app: &App) -> &str {
    app.selected().map_or("", |service| &service.id.label)
}

fn draw(app: &mut App, width: u16, height: u16) -> Terminal<TestBackend> {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal.draw(|frame| ui::draw(frame, app)).unwrap();
    terminal
}

#[tokio::test]
async fn wide_layout() {
    let mut app = app(&[]).await;
    type_text(&mut app, "/hotkeys");
    press(&mut app, KeyCode::Enter);
    let id = app.selected().unwrap().id.clone();
    let details = launchd(Fake::default()).inspect(&id).await.unwrap();
    app.update(Msg::Inspected(id, Box::new(Ok(details))));
    insta::assert_snapshot!(draw(&mut app, 120, 24).backend());
}

#[tokio::test]
async fn narrow_layout() {
    insta::assert_snapshot!(draw(&mut app(&[]).await, 80, 24).backend());
}

#[tokio::test]
async fn tiny_and_huge_terminals_do_not_panic() {
    let mut app = app(&["--all"]).await;
    for (width, height) in [(1, 1), (3, 2), (10, 4), (40, 15), (400, 100)] {
        draw(&mut app, width, height);
    }
}

#[tokio::test]
async fn apple_and_submitted_jobs_are_hidden_until_asked_for() {
    let mut app = app(&[]).await;
    assert_eq!(app.rows.len(), 13);
    press(&mut app, KeyCode::Char('a'));
    assert_eq!(app.rows.len(), 16);
}

#[tokio::test]
async fn filters_combine_and_esc_peels_them_off() {
    let mut app = app(&["--filter", "failed,disabled"]).await;
    assert_eq!(app.rows.len(), 4);
    type_text(&mut app, "/sync");
    assert_eq!((app.rows.len(), selected(&app)), (1, "com.example.sync"));
    press(&mut app, KeyCode::Esc);
    assert_eq!(app.rows.len(), 4);
    press(&mut app, KeyCode::Esc);
    assert_eq!(app.rows.len(), 13);
    assert_eq!(selected(&app), "com.example.sync");
}

#[tokio::test]
async fn letters_are_text_while_searching() {
    let mut app = app(&[]).await;
    type_text(&mut app, "/qa");
    assert!(!app.quit);
    assert_eq!(app.query, "qa");
    assert!(app.rows.is_empty());
    draw(&mut app, 80, 24);
}

#[tokio::test]
async fn a_refresh_keeps_the_selection_and_scroll_position() {
    let mut app = app(&[]).await;
    draw(&mut app, 80, 14);
    press(&mut app, KeyCode::Char('G'));
    draw(&mut app, 80, 14);
    press(&mut app, KeyCode::Char('k'));
    let (label, offset) = (selected(&app).to_owned(), app.offset);
    assert!(offset > 0);

    let mut next = portable_snapshot().await;
    next.services.remove(3);
    app.update(Msg::Snapshot(next));
    draw(&mut app, 80, 14);
    assert_eq!(selected(&app), label);
}

#[tokio::test]
async fn an_unchanged_refresh_does_not_redraw() {
    let mut app = app(&[]).await;
    app.dirty = false;
    app.update(Msg::Snapshot(portable_snapshot().await));
    assert!(!app.dirty);
}

#[tokio::test]
async fn details_for_an_earlier_selection_are_dropped() {
    let mut app = app(&[]).await;
    let stale = app.selected().unwrap().id.clone();
    let effects = press(&mut app, KeyCode::Char('j'));
    assert_eq!(effects.len(), 1);
    app.update(Msg::Inspected(stale, Box::new(Err("late".into()))));
    assert!(app.details.is_none());
}

#[tokio::test]
async fn navigation_stays_in_bounds() {
    let mut app = app(&[]).await;
    draw(&mut app, 120, 24);
    press(&mut app, KeyCode::Char('k'));
    assert_eq!(app.cursor, 0);
    press(&mut app, KeyCode::Char('G'));
    press(&mut app, KeyCode::Char('j'));
    assert_eq!(app.cursor, app.rows.len() - 1);
    press(&mut app, KeyCode::Char('g'));
    assert_eq!(app.cursor, 0);
    press(&mut app, KeyCode::Tab);
    assert_eq!(app.focus, Pane::Details);
    press(&mut app, KeyCode::Char('G'));
    assert_eq!(app.cursor, 0);
    press(&mut app, KeyCode::Char('q'));
    assert!(app.quit);
}
