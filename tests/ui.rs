mod common;

use std::{path::Path, sync::Arc};

use clap::Parser;
use common::{Fake, launchd, plists};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use launchctl_tui::{
    cli::Cli,
    launchd::{
        logs::{LogEvent, LogLine, MAX_LINES, StyledText, parse_event},
        model::Snapshot,
        plist::read_text,
    },
    tui::{
        app::{App, Effect, Msg, Paged, Pane},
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

/// Switch to the unified log, returning the request's generation.
fn generation(app: &mut App) -> u64 {
    while !app.logs.sources[app.logs.choice].0.starts_with("unified") {
        press(app, KeyCode::Char('t'));
    }
    // Requesting a different log and coming back always makes a new request.
    press(app, KeyCode::Char('t'));
    for _ in 1..app.logs.sources.len().max(2) {
        for effect in press(app, KeyCode::Char('t')) {
            if let Effect::FollowLog(request) = effect {
                return request.generation;
            }
        }
    }
    panic!("no log was requested")
}

fn numbered(range: std::ops::Range<usize>) -> LogEvent {
    LogEvent::Lines(
        range
            .map(|n| LogLine {
                text: StyledText::plain(format!("line {n}")),
                ..LogLine::default()
            })
            .collect(),
    )
}

/// An app with hotkeys selected, which has a stdout log and a unified log.
async fn app_on_hotkeys() -> App {
    let mut app = app(&[]).await;
    type_text(&mut app, "/hotkeys");
    press(&mut app, KeyCode::Enter);
    app
}

fn draw(app: &mut App, width: u16, height: u16) -> Terminal<TestBackend> {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal.draw(|frame| ui::draw(frame, app)).unwrap();
    terminal
}

#[tokio::test]
async fn wide_layout_with_log() {
    let mut app = app(&[]).await;
    type_text(&mut app, "/hotkeys");
    press(&mut app, KeyCode::Enter);
    let id = app.selected().unwrap().id.clone();
    let details = launchd(Fake::default()).inspect(&id).await.unwrap();
    app.update(Msg::Inspected(id, Box::new(Ok(details))));
    let generation = generation(&mut app);
    let event = r#"{"eventType":"logEvent","timestamp":"2026-01-02 03:04:05.678901+0100","machTimestamp":1,"threadID":1,"messageType":"Error","category":"net","eventMessage":"could not connect"}"#;
    let lines = parse_event(event).unwrap().1;
    app.update(Msg::Log(generation, LogEvent::Lines(lines)));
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
    draw(&mut app, 80, 24);
    press(&mut app, KeyCode::Char('G'));
    draw(&mut app, 80, 24);
    press(&mut app, KeyCode::Char('k'));
    let (label, offset) = (selected(&app).to_owned(), app.offset);
    assert!(offset > 0);

    let mut next = portable_snapshot().await;
    next.services.remove(3);
    app.update(Msg::Snapshot(next));
    draw(&mut app, 80, 24);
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
    assert!(matches!(effects[0], Effect::Inspect(_)));
    assert!(matches!(effects[1], Effect::FollowLog(_)));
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

#[tokio::test]
async fn plist_view_shows_binary_files_as_xml() {
    let mut app = app(&[]).await;
    type_text(&mut app, "/example.off");
    press(&mut app, KeyCode::Enter);
    let effects = press(&mut app, KeyCode::Char('p'));
    let Some(Effect::ReadPlist(Some(path))) = effects.into_iter().next() else {
        panic!("the plist was not requested");
    };
    let text = read_text(&plists().join("user-agents/com.example.off.plist"));
    app.update(Msg::PlistText(path, text));
    insta::assert_snapshot!(draw(&mut app, 120, 50).backend());
}

#[tokio::test]
async fn late_lines_from_another_log_are_dropped() {
    let mut app = app_on_hotkeys().await;
    let old = generation(&mut app);
    let new = generation(&mut app);
    assert_ne!(old, new);
    app.update(Msg::Log(old, numbered(0..5)));
    assert!(app.logs.lines.is_empty());
    app.update(Msg::Log(new, numbered(0..5)));
    assert_eq!(app.logs.lines.len(), 5);
}

#[tokio::test]
async fn an_unchanged_service_keeps_its_log() {
    let mut app = app_on_hotkeys().await;
    let current = generation(&mut app);
    app.update(Msg::Log(current, numbered(0..5)));
    let effects = app.update(Msg::Snapshot(portable_snapshot().await));
    assert!(!effects.iter().any(|e| matches!(e, Effect::FollowLog(_))));
    assert_eq!(app.logs.lines.len(), 5);
}

#[tokio::test]
async fn scrolling_up_pauses_and_the_view_holds_still() {
    let mut app = app_on_hotkeys().await;
    let current = generation(&mut app);
    app.update(Msg::Log(current, numbered(0..MAX_LINES)));
    app.focus = Pane::Logs;
    draw(&mut app, 120, 40);
    let height = app.logs.height;
    assert_eq!(app.logs.shown, MAX_LINES - height..MAX_LINES);

    press(&mut app, KeyCode::Char('k'));
    draw(&mut app, 120, 40);
    assert!(!app.logs.follow);
    let first = app.logs.lines[app.logs.shown.start].text.text.clone();
    assert_eq!(first, format!("line {}", MAX_LINES - height - 1));

    // New lines push old ones out, but what's on screen stays.
    app.update(Msg::Log(current, numbered(MAX_LINES..MAX_LINES + 700)));
    draw(&mut app, 120, 40);
    assert_eq!(app.logs.lines.len(), MAX_LINES);
    assert_eq!(app.logs.lines[app.logs.shown.start].text.text, first);

    press(&mut app, KeyCode::Char('G'));
    draw(&mut app, 120, 40);
    assert!(app.logs.follow);
    assert_eq!(app.logs.shown.end, MAX_LINES);
    press(&mut app, KeyCode::Char('g'));
    draw(&mut app, 120, 40);
    assert_eq!(app.logs.shown.start, 0);
}

#[tokio::test]
async fn long_and_wide_log_lines_draw_at_any_size() {
    let mut app = app_on_hotkeys().await;
    let current = generation(&mut app);
    let lines = ["x".repeat(100_000), "日本語".repeat(500), String::new()]
        .map(|text| LogLine {
            text: StyledText::parse(&text),
            ..LogLine::default()
        })
        .to_vec();
    app.update(Msg::Log(current, LogEvent::Lines(lines)));
    app.focus = Pane::Logs;
    for (width, height) in [(1, 1), (5, 6), (40, 15), (100, 30), (200, 60)] {
        for key in ['g', 'j', 'G', 'k'] {
            press(&mut app, KeyCode::Char(key));
            draw(&mut app, width, height);
        }
    }
}

#[tokio::test]
async fn the_pager_gets_the_whole_unified_log() {
    let mut app = app_on_hotkeys().await;
    let current = generation(&mut app);
    assert!(press(&mut app, KeyCode::Char('o')).is_empty());
    assert!(app.notice.is_some());
    app.update(Msg::Log(current, numbered(0..300)));
    let effects = press(&mut app, KeyCode::Char('o'));
    let [Effect::Page(Paged::Text(text))] = effects.as_slice() else {
        panic!("expected one page request, got {effects:?}");
    };
    assert_eq!(text.lines().count(), 300);
}
