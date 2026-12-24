mod common;

use std::{path::Path, sync::Arc};

use clap::Parser;
use common::{Fake, launchd, plists};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use launchctl_tui::{
    cli::Cli,
    launchd::{
        actions::Action,
        backend::JobError,
        draft::{Draft, Review},
        logs::{LogEvent, LogLine, MAX_LINES, StyledText, parse_event},
        model::Snapshot,
        parse::Inspection,
        plist::read_text,
    },
    tui::{
        app::{App, Divider, EditRequest, Effect, Msg, Paged, Pane},
        keymap::{BINDINGS, Command},
        layout::{self, Layout, Share},
        modal::{Help, Menu, Modal},
        ui,
    },
};
use ratatui::{
    Terminal,
    backend::TestBackend,
    layout::Rect,
    style::{Color, Modifier},
};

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
    press(&mut app, KeyCode::PageUp);
    assert_eq!(app.cursor, 0);
    press(&mut app, KeyCode::Char('G'));
    press(&mut app, KeyCode::PageDown);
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
async fn moving_past_either_end_leads_to_the_other() {
    let mut app = app(&[]).await;
    draw(&mut app, 120, 24);
    let last = app.rows.len() - 1;
    for (up, down) in [
        (KeyCode::Char('k'), KeyCode::Char('j')),
        (KeyCode::Up, KeyCode::Down),
    ] {
        press(&mut app, up);
        assert_eq!(app.cursor, last);
        draw(&mut app, 120, 24);
        assert!(app.cursor_in_view());
        press(&mut app, down);
        assert_eq!(app.cursor, 0);
    }

    // The details scroll, if there is more than fits.
    let mut app = app_on_hotkeys().await;
    press(&mut app, KeyCode::Char('2'));
    draw(&mut app, 120, 16);
    let end = app.details_lines - app.details_height;
    assert!(end > 0);
    press(&mut app, KeyCode::Char('k'));
    assert_eq!(app.details_scroll, end);
    press(&mut app, KeyCode::Char('j'));
    assert_eq!(app.details_scroll, 0);

    // Popups, also with fewer entries.
    let cursor = |app: &App| match app.modal.as_ref().unwrap() {
        Modal::Menu(menu) => menu.cursor,
        Modal::Filters(filters) => filters.cursor,
        Modal::Help(help) => help.cursor,
        Modal::Dialog(_) => panic!("a dialog has no cursor"),
    };
    for keys in ["\n", "f", "?", "?/go to"] {
        let mut app = app_on("com.example.hotkeys").await;
        for key in keys.chars() {
            let key = if key == '\n' {
                KeyCode::Enter
            } else {
                KeyCode::Char(key)
            };
            press(&mut app, key);
        }
        press(&mut app, KeyCode::Up);
        let last = cursor(&app);
        assert!(last > 1, "{keys}");
        press(&mut app, KeyCode::Down);
        assert_eq!(cursor(&app), 0, "{keys}");
        // The wheel stops instead.
        if !keys.starts_with('?') {
            mouse(&mut app, MouseEventKind::ScrollUp, 0, 0);
            assert_eq!(cursor(&app), 0, "{keys}");
        }
    }
    // Nothing to move through.
    let mut app = app_on("com.example.hotkeys").await;
    type_text(&mut app, "?/nothing like this");
    press(&mut app, KeyCode::Up);
    press(&mut app, KeyCode::Down);
    assert_eq!(cursor(&app), 0);
}

#[tokio::test]
async fn the_log_goes_around_as_well() {
    let (mut app, _) = app_on_log(0..100).await;
    let view = |app: &mut App| {
        let lines = log_lines(app);
        (lines[0].clone(), lines[lines.len() - 1].clone())
    };
    let newest = view(&mut app);
    assert_eq!(newest.1, "line 99");
    // From the newest line to the oldest, which holds still.
    press(&mut app, KeyCode::Char('j'));
    assert_eq!(view(&mut app).0, "line 0");
    assert!(!app.logs.follow);
    // And back, where new lines are followed again.
    press(&mut app, KeyCode::Char('k'));
    assert_eq!(view(&mut app), newest);
    assert!(app.logs.follow);

    // Keys pressed between two draws count one by one.
    press(&mut app, KeyCode::Char('k'));
    press(&mut app, KeyCode::Char('j'));
    assert_eq!(view(&mut app), newest);
    // Paused at the end is still the end.
    assert!(!app.logs.follow);
    press(&mut app, KeyCode::Char('j'));
    press(&mut app, KeyCode::Char('j'));
    assert_eq!(view(&mut app).0, "line 1");

    // Paging and the wheel stop there.
    press(&mut app, KeyCode::PageUp);
    press(&mut app, KeyCode::PageUp);
    assert_eq!(view(&mut app).0, "line 0");
    let area = app.areas.log_text;
    mouse(&mut app, MouseEventKind::ScrollUp, area.x, area.y);
    assert_eq!(view(&mut app).0, "line 0");
    press(&mut app, KeyCode::Char('G'));
    view(&mut app);
    press(&mut app, KeyCode::PageDown);
    assert_eq!(view(&mut app), newest);

    // A search has its own ends.
    type_text(&mut app, "/9");
    press(&mut app, KeyCode::Enter);
    press(&mut app, KeyCode::Char('g'));
    view(&mut app);
    press(&mut app, KeyCode::Char('k'));
    assert_eq!(view(&mut app).1, "line 99");

    // With everything in view, moving doesn't stop new lines from showing.
    let (mut app, current) = app_on_log(0..3).await;
    for key in ['j', 'k'] {
        view(&mut app);
        press(&mut app, KeyCode::Char(key));
        assert!(app.logs.follow);
    }
    app.update(Msg::Log(current, numbered(3..100)));
    assert_eq!(view(&mut app).1, "line 99");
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
    assert!(app.toast.is_some());
    app.update(Msg::Log(current, numbered(0..300)));
    let effects = press(&mut app, KeyCode::Char('o'));
    let [Effect::Page(Paged::Text(text))] = effects.as_slice() else {
        panic!("expected one page request, got {effects:?}");
    };
    assert_eq!(text.lines().count(), 300);
}

async fn app_on(label: &str) -> App {
    let mut app = app(&["--all"]).await;
    while selected(&app) != label {
        let before = app.cursor;
        press(&mut app, KeyCode::Char('j'));
        assert_ne!(app.cursor, before, "{label} isn't in the list");
    }
    app
}

fn toast(app: &App) -> &str {
    app.toast.as_ref().map_or("", |toast| &toast.text)
}

/// The commands of the only effect, which must be to run a job.
fn commands(effects: &[Effect]) -> Vec<String> {
    let [Effect::Perform(job)] = effects else {
        panic!("expected one job, got {effects:?}");
    };
    job.steps.iter().map(ToString::to_string).collect()
}

#[tokio::test]
async fn stopping_asks_first_and_shows_the_command() {
    let mut app = app_on("com.example.hotkeys").await;
    assert!(press(&mut app, KeyCode::Char('x')).is_empty());
    insta::assert_snapshot!(draw(&mut app, 100, 24).backend());
    // Unrelated keys neither answer nor leak through to the list.
    assert!(press(&mut app, KeyCode::Char('j')).is_empty());
    assert!(app.modal.is_some());
    assert_eq!(selected(&app), "com.example.hotkeys");
    assert!(press(&mut app, KeyCode::Esc).is_empty());
    assert!(app.modal.is_none() && app.busy.is_none());

    press(&mut app, KeyCode::Char('x'));
    let effects = press(&mut app, KeyCode::Char('y'));
    assert_eq!(
        commands(&effects),
        ["launchctl kill SIGTERM gui/501/com.example.hotkeys"]
    );
}

#[tokio::test]
async fn starting_a_user_agent_does_not_ask() {
    let mut app = app_on("com.example.sync").await;
    let effects = press(&mut app, KeyCode::Char('s'));
    assert_eq!(
        commands(&effects),
        ["launchctl kickstart gui/501/com.example.sync"]
    );
    // One job at a time.
    assert!(press(&mut app, KeyCode::Char('s')).is_empty());
    assert!(toast(&app).starts_with("Still working"));
}

#[tokio::test]
async fn the_action_menu_explains_what_is_unavailable() {
    let mut app = app_on("com.example.hotkeys").await;
    press(&mut app, KeyCode::Enter);
    insta::assert_snapshot!(draw(&mut app, 100, 24).backend());
    press(&mut app, KeyCode::Enter);
    assert_eq!(toast(&app), "Can't start: it is already running.");
}

#[tokio::test]
async fn a_menu_never_acts_on_a_different_service() {
    let mut app = app_on("com.example.hotkeys").await;
    press(&mut app, KeyCode::Enter);
    let mut next = portable_snapshot().await;
    next.services
        .retain(|s| s.id.label != "com.example.hotkeys");
    app.update(Msg::Snapshot(next));
    assert!(app.modal.is_none());
}

#[tokio::test]
async fn a_password_is_asked_for_only_when_sudo_needs_it() {
    let mut app = app_on("com.example.daemon").await;
    press(&mut app, KeyCode::Char('r'));
    let mut effects = press(&mut app, KeyCode::Enter);
    let Some(Effect::Perform(job)) = effects.pop() else {
        panic!("no job");
    };
    let effects = app.update(Msg::JobDone(job.clone(), Err(JobError::NeedsPassword)));
    assert!(matches!(effects.as_slice(), [Effect::Authorize(_)]));
    assert!(app.busy.is_some());
    let effects = app.update(Msg::JobDone(job, Ok(())));
    assert!(matches!(effects.as_slice(), [Effect::Refresh]));
    assert!(app.busy.is_none());
    assert_eq!(toast(&app), "Restart com.example.daemon: done");
}

#[tokio::test]
async fn quitting_waits_for_a_job_unless_repeated() {
    for insist in [false, true] {
        let mut app = app_on("com.example.sync").await;
        let mut effects = press(&mut app, KeyCode::Char('s'));
        let Some(Effect::Perform(job)) = effects.pop() else {
            panic!("no job");
        };
        press(&mut app, KeyCode::Char('q'));
        assert!(!app.quit);
        if insist {
            press(&mut app, KeyCode::Char('q'));
        } else {
            app.update(Msg::JobDone(job, Err(JobError::Failed("no".into()))));
        }
        assert!(app.quit);
    }
}

/// A draft of a copy of the hotkeys plist, and the directory it lives in.
fn draft(app: &App) -> (tempfile::TempDir, Arc<Draft>) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("com.example.hotkeys.plist");
    std::fs::copy(
        plists().join("user-agents/com.example.hotkeys.plist"),
        &path,
    )
    .unwrap();
    let id = app.selected().unwrap().id.clone();
    let draft = Draft::open(id, &path).unwrap();
    (directory, Arc::new(draft))
}

#[tokio::test]
async fn an_edit_is_only_lost_by_choosing_to_discard_it() {
    let mut app = app_on("com.example.hotkeys").await;
    let effects = press(&mut app, KeyCode::Char('e'));
    assert!(matches!(
        effects.as_slice(),
        [Effect::Edit(EditRequest::Open(..))]
    ));
    let (_directory, draft) = draft(&app);

    app.update(Msg::Edited(
        draft.clone(),
        Ok(Review::Invalid("line 3".into())),
    ));
    press(&mut app, KeyCode::Esc);
    assert!(app.modal.is_some(), "Esc must not discard");
    let effects = press(&mut app, KeyCode::Char('e'));
    assert!(matches!(
        effects.as_slice(),
        [Effect::Edit(EditRequest::Again(_))]
    ));

    app.update(Msg::Edited(draft.clone(), Ok(Review::Valid)));
    let mut effects = press(&mut app, KeyCode::Char('r'));
    let steps = commands(&effects);
    assert!(steps[0].starts_with("save "));
    assert_eq!(steps[1], "launchctl bootout gui/501/com.example.hotkeys");
    assert!(steps[2].starts_with("launchctl bootstrap gui/501 /"));

    // Saving fails: the edit is still there, to retry or change.
    let Some(Effect::Perform(job)) = effects.pop() else {
        panic!("no job");
    };
    app.update(Msg::JobDone(job.clone(), Err(JobError::Conflict)));
    assert!(app.modal.is_some());
    let effects = press(&mut app, KeyCode::Char('o'));
    assert_eq!(commands(&effects).len(), 3);

    // Saved, but reloading fails: say where that leaves things.
    let mut job = job;
    job.done = 2;
    app.update(Msg::JobDone(job, Err(JobError::Failed("error 5".into()))));
    assert!(toast(&app).contains("Your changes were saved."));
    assert!(toast(&app).contains("unloaded now"));
}

#[tokio::test]
async fn dialogs_fit_small_screens() {
    let mut app = app_on("com.example.hotkeys").await;
    let (_directory, draft) = draft(&app);
    let error = "a very long problem ".repeat(60);
    app.update(Msg::Edited(draft, Ok(Review::Invalid(error))));
    let screen = draw(&mut app, 40, 15).backend().to_string();
    assert!(screen.contains("Discard changes"), "{screen}");
    app.update(Msg::Failure("x".repeat(3000)));
    for (width, height) in [(1, 1), (5, 5), (40, 15), (200, 50)] {
        draw(&mut app, width, height);
    }
}

#[tokio::test]
async fn success_messages_fade_but_errors_stay() {
    let mut app = app(&[]).await;
    for (review, stays) in [(Ok(Review::Unchanged), false), (Err("no".into()), true)] {
        let mut hotkeys = app_on("com.example.hotkeys").await;
        let (_directory, draft) = draft(&hotkeys);
        hotkeys.update(Msg::Edited(draft, review));
        for _ in 0..5 {
            hotkeys.update(Msg::Snapshot(portable_snapshot().await));
        }
        assert_eq!(hotkeys.toast.is_some(), stays);
    }
    press(&mut app, KeyCode::Char('j'));
    assert!(app.toast.is_none());
}

#[tokio::test]
async fn a_delayed_restart_is_not_just_a_failure() {
    let mut app = app_on("com.example.sync").await;
    let id = app.selected().unwrap().id.clone();
    let details = Inspection {
        state: Some("spawn scheduled".into()),
        ..Inspection::default()
    };
    app.update(Msg::Inspected(id, Box::new(Ok(details))));
    let screen = draw(&mut app, 120, 24).backend().to_string();
    assert!(screen.contains("failed, spawn scheduled"), "{screen}");
}

fn control(app: &mut App, c: char) -> Vec<Effect> {
    app.update(Msg::Key(KeyEvent::new(
        KeyCode::Char(c),
        KeyModifiers::CONTROL,
    )))
}

fn mouse(app: &mut App, kind: MouseEventKind, column: u16, row: u16) -> Vec<Effect> {
    app.update(Msg::Mouse(MouseEvent {
        kind,
        column,
        row,
        modifiers: KeyModifiers::NONE,
    }))
}

fn click(app: &mut App, area: Rect) -> Vec<Effect> {
    mouse(app, MouseEventKind::Down(MouseButton::Left), area.x, area.y)
}

fn copied(effects: &[Effect]) -> Option<&str> {
    effects.iter().find_map(|effect| match effect {
        Effect::Copy(text) => Some(text.as_str()),
        _ => None,
    })
}

#[tokio::test]
async fn layouts_at_the_supported_sizes() {
    let mut app = app_on("com.example.hotkeys").await;
    insta::assert_snapshot!("size_40x15_list", draw(&mut app, 40, 15).backend());
    press(&mut app, KeyCode::Tab);
    insta::assert_snapshot!("size_40x15_details", draw(&mut app, 40, 15).backend());
    press(&mut app, KeyCode::BackTab);
    insta::assert_snapshot!("size_80x24", draw(&mut app, 80, 24).backend());
    insta::assert_snapshot!("size_160x50", draw(&mut app, 160, 50).backend());
}

#[tokio::test]
async fn help_lists_every_binding() {
    let mut app = app(&[]).await;
    press(&mut app, KeyCode::Char('?'));
    let terminal = draw(&mut app, 100, 70);
    let buffer = terminal.backend().buffer().clone();
    let screen = terminal.backend().to_string();
    for binding in BINDINGS {
        assert!(screen.contains(binding.help), "{} is missing", binding.help);
    }
    // Keys end, and descriptions start, in the same columns.
    for binding in BINDINGS {
        let row = format!("│ {:>5}  {}", binding.keys_text, binding.help);
        assert!(screen.contains(&row), "{row}");
    }
    // Headings line up with the descriptions.
    let column = |text: &str| {
        let line = screen.lines().find(|line| line.contains(text)).unwrap();
        line.chars().count() - line[line.find(text).unwrap()..].chars().count()
    };
    for heading in ["Move", "Act", "Find", "View", "Other", "Mouse"] {
        let heading = format!("─── {heading}");
        let x = column(&heading);
        assert_eq!(x, column("move down"), "{heading}");
        // In the colour of the border. Each line starts with a quote.
        let y = screen.lines().position(|line| line.contains(&heading));
        for at in [x - 1, x + 3] {
            assert_eq!(buffer[(at as u16, y.unwrap() as u16)].fg, Color::Green);
        }
    }
    // On a small screen, scrolling reaches the end.
    draw(&mut app, 80, 24);
    press(&mut app, KeyCode::Char('k'));
    let screen = draw(&mut app, 80, 24).backend().to_string();
    assert!(screen.contains("under the pointer"), "{screen}");
    press(&mut app, KeyCode::Char('?'));
    assert!(app.modal.is_none());
}

fn keybindings(app: &App) -> &Help {
    match &app.modal {
        Some(Modal::Help(help)) => help,
        other => panic!("expected the keybindings, got {other:?}"),
    }
}

/// The descriptions of what the filter lets through.
fn found(app: &App) -> Vec<&'static str> {
    let entries: Vec<_> = Help::entries().collect();
    let found = &keybindings(app).found;
    found.iter().map(|&index| entries[index].help).collect()
}

#[tokio::test]
async fn keybindings_can_be_filtered_by_description() {
    let mut app = app_on("com.example.hotkeys").await;
    press(&mut app, KeyCode::Char('?'));
    let before = draw(&mut app, 80, 24);
    let place = app.areas.modal;
    assert!(!before.backend().to_string().contains("Filter ("));
    // Letters that are bound elsewhere are only text here, and case and
    // the order of words don't matter.
    type_text(&mut app, "/PLIST reload");
    assert_eq!(found(&app), ["reload the service after its plist changed"]);
    insta::assert_snapshot!(draw(&mut app, 80, 24).backend());
    assert_eq!(app.areas.modal, place, "the popup keeps its size");
    // Enter keeps the results, and only then runs one.
    assert!(press(&mut app, KeyCode::Enter).is_empty());
    assert!(!keybindings(&app).typing);
    press(&mut app, KeyCode::Enter);
    assert!(matches!(&app.modal, Some(Modal::Dialog(dialog)) if dialog.title.contains("Reload")));
}

#[tokio::test]
async fn keybindings_can_be_filtered_by_key() {
    let mut app = app(&[]).await;
    let highlighted = |app: &App| keybindings(app).chosen();
    // Every key finds itself.
    for binding in BINDINGS.iter().filter(|b| !b.keys_text.is_empty()) {
        press(&mut app, KeyCode::Char('?'));
        type_text(&mut app, "/@");
        type_text(&mut app, binding.keys_text);
        assert_eq!(highlighted(&app), Some(binding.command), "{}", binding.help);
        press(&mut app, KeyCode::Esc);
        press(&mut app, KeyCode::Esc);
    }
    press(&mut app, KeyCode::Char('?'));
    type_text(&mut app, "/@x");
    assert_eq!(
        found(&app),
        ["stop the service (SIGTERM)", "kill the service (SIGKILL)"]
    );
    // An @ alone leaves out only what has no key.
    press(&mut app, KeyCode::Backspace);
    assert_eq!(found(&app).len(), Help::entries().count() - 1);
}

#[tokio::test]
async fn escape_clears_the_keybinding_filter_before_closing() {
    let mut app = app(&[]).await;
    press(&mut app, KeyCode::Char('?'));
    let all = found(&app).len();
    type_text(&mut app, "/zzzz");
    assert!(found(&app).is_empty());
    let screen = draw(&mut app, 80, 24).backend().to_string();
    assert!(screen.contains("No such keybinding"));
    // With nothing to move to or run, nothing happens.
    press(&mut app, KeyCode::Down);
    press(&mut app, KeyCode::Enter);
    assert!(press(&mut app, KeyCode::Enter).is_empty());
    assert!(keybindings(&app).chosen().is_none());

    // Typing can go on after keeping the results.
    press(&mut app, KeyCode::Char('/'));
    control(&mut app, 'u');
    assert_eq!(found(&app).len(), all);
    type_text(&mut app, "quit");
    let quit = keybindings(&app).chosen();
    assert_eq!(quit, Some(Command::Quit));
    press(&mut app, KeyCode::Enter);
    press(&mut app, KeyCode::Esc);
    // Everything is back, with the same line highlighted.
    assert_eq!(found(&app).len(), all);
    assert_eq!(keybindings(&app).chosen(), quit);
    press(&mut app, KeyCode::Esc);
    assert!(app.modal.is_none());
}

#[tokio::test]
async fn the_filter_popup_narrows_the_list() {
    let mut app = app(&[]).await;
    let all = app.rows.len();
    press(&mut app, KeyCode::Char('f'));
    insta::assert_snapshot!(draw(&mut app, 80, 24).backend());
    press(&mut app, KeyCode::Char(' '));
    assert!(app.rows.len() < all);
    let running = |app: &App| {
        app.rows
            .iter()
            .all(|row| app.services[row.service].pid().is_some())
    };
    assert!(running(&app));
    press(&mut app, KeyCode::Char(' '));
    assert_eq!(app.rows.len(), all);
    press(&mut app, KeyCode::Esc);
    assert!(app.modal.is_none());
}

#[tokio::test]
async fn sources_can_be_toggled_together_and_one_by_one() {
    let mut app = app(&[]).await;
    let apple = |app: &App| {
        app.rows
            .iter()
            .filter(|row| app.services[row.service].id.label.starts_with("com.apple."))
            .count()
    };
    let own = app.rows.len();
    // Apple is the last entry; turn it on alone, then everything.
    press(&mut app, KeyCode::Char('f'));
    press(&mut app, KeyCode::Char('k'));
    press(&mut app, KeyCode::Char(' '));
    assert_eq!(apple(&app), 2);
    press(&mut app, KeyCode::Esc);
    press(&mut app, KeyCode::Char('a'));
    let all = app.rows.len();
    assert!(all > own + 2);
    // Turning Apple off again must take one step.
    press(&mut app, KeyCode::Char('f'));
    press(&mut app, KeyCode::Char('k'));
    press(&mut app, KeyCode::Char(' '));
    assert_eq!(apple(&app), 0);
    press(&mut app, KeyCode::Esc);
    press(&mut app, KeyCode::Char('a'));
    assert_eq!(app.rows.len(), all);
    press(&mut app, KeyCode::Char('a'));
    assert_eq!(app.rows.len(), own);
}

#[tokio::test]
async fn paths_can_be_copied() {
    let mut app = app_on("com.example.hotkeys").await;
    let effects = press(&mut app, KeyCode::Char('y'));
    assert_eq!(
        copied(&effects),
        Some("/fixtures/user-agents/com.example.hotkeys.plist")
    );
    let effects = press(&mut app, KeyCode::Char('Y'));
    assert_eq!(copied(&effects), Some("/tmp/hotkeys.log"));
    generation(&mut app);
    assert_eq!(copied(&press(&mut app, KeyCode::Char('Y'))), None);
    assert_eq!(toast(&app), "The unified log isn't a file");
}

#[tokio::test]
async fn clicking_selects_rows_tabs_and_panes() {
    let mut app = app(&["--all"]).await;
    draw(&mut app, 120, 24);
    let rows = app.areas.rows;
    let effects = click(
        &mut app,
        Rect {
            y: rows.y + 3,
            ..rows
        },
    );
    assert_eq!(app.cursor, 3);
    assert!(effects.iter().any(|e| matches!(e, Effect::Inspect(_))));
    // Below the last row there is nothing to select.
    let empty = Rect {
        y: rows.bottom() - 1,
        ..rows
    };
    click(&mut app, empty);
    assert_eq!(app.cursor, 3);

    let plist = app.areas.details_tabs[1];
    click(&mut app, plist);
    assert!(app.show_plist);
    assert_eq!(app.focus, Pane::Details);
    // Clicking the open tab leaves it open.
    click(&mut app, plist);
    assert!(app.show_plist);

    // The wheel scrolls what's under it, not what's focused.
    mouse(&mut app, MouseEventKind::ScrollDown, rows.x, rows.y);
    assert_eq!(app.cursor, 3);
    assert_eq!(app.focus, Pane::Details);
}

#[tokio::test]
async fn tabs_are_where_they_are_drawn() {
    let mut app = app_on("com.example.hotkeys").await;
    let terminal = draw(&mut app, 120, 24);
    let buffer = terminal.backend().buffer();
    let text = |area: &Rect| -> String {
        (area.left()..area.right())
            .map(|x| buffer[(x, area.y)].symbol())
            .collect()
    };
    let details: Vec<_> = app.areas.details_tabs.iter().map(text).collect();
    assert_eq!(details, ["Details", "Plist"]);
    assert!(!app.areas.log_tabs.is_empty());
    for (area, (name, _)) in app.areas.log_tabs.iter().zip(&app.logs.sources) {
        assert_eq!(text(area), *name);
    }
}

#[tokio::test]
async fn clicking_a_wrapped_value_copies_all_of_it() {
    let mut app = app_on("com.example.hotkeys").await;
    draw(&mut app, 100, 30);
    let path = "/fixtures/user-agents/com.example.hotkeys.plist";
    let pieces: Vec<Rect> = app
        .areas
        .fields
        .iter()
        .filter(|(_, value)| value == path)
        .map(|(area, _)| *area)
        .collect();
    assert!(pieces.len() > 1, "the path should wrap here");
    for piece in pieces {
        assert_eq!(copied(&click(&mut app, piece)), Some(path));
    }
}

#[tokio::test]
async fn dragging_copies_log_text() {
    let mut app = app_on_hotkeys().await;
    let generation = generation(&mut app);
    app.update(Msg::Log(generation, numbered(0..100)));
    draw(&mut app, 120, 24);
    let area = app.areas.log_text;
    let first = app.logs.rows[0].line;
    let left = MouseButton::Left;

    // A plain click copies nothing and the log keeps following.
    click(&mut app, area);
    let up = mouse(&mut app, MouseEventKind::Up(left), area.x, area.y);
    assert_eq!(copied(&up), None);
    assert!(app.logs.follow);

    // New lines arriving mid-drag must not change what is selected.
    mouse(&mut app, MouseEventKind::Down(left), area.x + 5, area.y);
    app.update(Msg::Log(generation, numbered(100..150)));
    draw(&mut app, 120, 24);
    mouse(&mut app, MouseEventKind::Drag(left), area.x + 3, area.y + 2);
    draw(&mut app, 120, 24);
    let up = mouse(&mut app, MouseEventKind::Up(left), area.x + 3, area.y + 2);
    let expected = format!("{first}\nline {}\nline", first + 1);
    assert_eq!(copied(&up), Some(expected.as_str()));
    assert!(app.logs.follow);

    // Dragging backwards, and out of the pane, works too.
    mouse(
        &mut app,
        MouseEventKind::Down(left),
        area.right() - 1,
        area.y + 1,
    );
    mouse(&mut app, MouseEventKind::Drag(left), 0, 0);
    draw(&mut app, 120, 24);
    let up = mouse(&mut app, MouseEventKind::Up(left), 0, 0);
    assert_eq!(copied(&up).unwrap().lines().count(), 2);
}

#[tokio::test]
async fn trimming_the_log_during_a_drag_is_safe() {
    let mut app = app_on_hotkeys().await;
    let generation = generation(&mut app);
    app.update(Msg::Log(generation, numbered(0..MAX_LINES)));
    draw(&mut app, 120, 24);
    let area = app.areas.log_text;
    click(&mut app, area);
    app.update(Msg::Log(generation, numbered(0..MAX_LINES)));
    mouse(
        &mut app,
        MouseEventKind::Drag(MouseButton::Left),
        area.x + 4,
        area.y + 1,
    );
    draw(&mut app, 120, 24);
    mouse(
        &mut app,
        MouseEventKind::Up(MouseButton::Left),
        area.x + 4,
        area.y + 1,
    );
}

#[tokio::test]
async fn dialogs_can_be_clicked_but_not_clicked_away() {
    let mut app = app_on("com.example.hotkeys").await;
    press(&mut app, KeyCode::Char('x'));
    draw(&mut app, 100, 24);
    click(&mut app, Rect::new(0, 0, 1, 1));
    assert!(app.modal.is_some());
    let (yes, _) = app.areas.entries[0];
    let effects = click(&mut app, yes);
    assert_eq!(
        commands(&effects),
        ["launchctl kill SIGTERM gui/501/com.example.hotkeys"]
    );

    // A menu does close.
    let mut app = app_on("com.example.hotkeys").await;
    press(&mut app, KeyCode::Enter);
    draw(&mut app, 100, 24);
    click(&mut app, Rect::new(0, 0, 1, 1));
    assert!(app.modal.is_none());
}

#[tokio::test]
async fn every_popup_draws_at_any_size() {
    for keys in [
        "\n",
        "f",
        "?",
        "?/",
        "?/@zz",
        "?/a long description that is not there",
    ] {
        let mut app = app_on("com.example.hotkeys").await;
        for c in keys.chars() {
            press(
                &mut app,
                match c {
                    '\n' => KeyCode::Enter,
                    c => KeyCode::Char(c),
                },
            );
        }
        assert!(app.modal.is_some(), "{keys:?}");
        for (width, height) in [(1, 1), (3, 2), (12, 5), (40, 15), (300, 90)] {
            draw(&mut app, width, height);
            press(&mut app, KeyCode::Down);
            mouse(&mut app, MouseEventKind::ScrollDown, 0, 0);
        }
        // The cursor stays in view when the entries don't fit.
        let screen = draw(&mut app, 60, 8).backend().to_string();
        assert!(screen.contains('╭'), "{screen}");
    }
}

#[tokio::test]
async fn numbers_switch_panes_and_brackets_switch_tabs() {
    let mut app = app_on("com.example.hotkeys").await;
    // The list has no tabs, so nothing changes.
    press(&mut app, KeyCode::Char(']'));
    assert!(!app.show_plist && app.logs.choice == 0);

    press(&mut app, KeyCode::Char('2'));
    assert_eq!(app.focus, Pane::Details);
    let effects = press(&mut app, KeyCode::Char(']'));
    assert!(app.show_plist);
    assert!(effects.iter().any(|e| matches!(e, Effect::ReadPlist(_))));
    press(&mut app, KeyCode::Char('['));
    assert!(!app.show_plist);

    press(&mut app, KeyCode::Char('3'));
    assert_eq!(app.focus, Pane::Logs);
    let last = app.logs.sources.len() - 1;
    assert!(last > 0);
    let effects = press(&mut app, KeyCode::Char('['));
    assert_eq!(app.logs.choice, last);
    assert!(effects.iter().any(|e| matches!(e, Effect::FollowLog(_))));
    press(&mut app, KeyCode::Char(']'));
    assert_eq!(app.logs.choice, 0);

    press(&mut app, KeyCode::Char('1'));
    assert_eq!(app.focus, Pane::List);
    // In the search box they are ordinary text.
    type_text(&mut app, "/2]");
    assert_eq!(app.query, "2]");
    assert_eq!(app.focus, Pane::List);
}

#[tokio::test]
async fn the_wheel_scrolls_the_list_without_selecting() {
    // Seven of the sixteen rows fit.
    let mut app = app(&["--all"]).await;
    let show = |app: &mut App| {
        draw(app, 120, 11);
        app.offset
    };
    assert_eq!(show(&mut app), 0);
    let rows = app.areas.rows;
    assert_eq!(rows.height, 7);
    let before = selected(&app).to_owned();

    let effects = mouse(&mut app, MouseEventKind::ScrollDown, rows.x, rows.y);
    assert!(effects.is_empty(), "nothing new to load");
    assert_eq!(show(&mut app), 3);
    for _ in 0..10 {
        mouse(&mut app, MouseEventKind::ScrollDown, rows.x, rows.y);
    }
    assert_eq!(show(&mut app), 9, "stops at the last row");
    assert_eq!(selected(&app), before);

    // Redrawing, resizing and a refresh that changes things leave it there.
    assert_eq!(show(&mut app), 9);
    app.update(Msg::Resize);
    let mut next = portable_snapshot().await;
    next.services[15].disabled = true;
    app.update(Msg::Snapshot(next));
    assert_eq!(show(&mut app), 9);
    assert_eq!(selected(&app), before);

    // A click selects the row that is under the pointer.
    click(
        &mut app,
        Rect {
            y: rows.y + 2,
            ..rows
        },
    );
    assert_eq!(app.cursor, 11);
    assert_eq!(show(&mut app), 9);

    // Moving with the keys brings the selection back into view.
    for _ in 0..10 {
        mouse(&mut app, MouseEventKind::ScrollUp, rows.x, rows.y);
    }
    assert_eq!(show(&mut app), 0);
    press(&mut app, KeyCode::Char('1'));
    press(&mut app, KeyCode::Char('j'));
    assert_eq!(app.cursor, 12);
    assert_eq!(show(&mut app), 6);
}

#[tokio::test]
async fn titles_show_the_focused_pane_and_open_tabs() {
    let mut app = app_on("com.example.hotkeys").await;
    for (key, focus) in [('1', Pane::List), ('2', Pane::Details), ('3', Pane::Logs)] {
        press(&mut app, KeyCode::Char(key));
        let terminal = draw(&mut app, 120, 24);
        let buffer = terminal.backend().buffer();
        let panes = [
            (Pane::List, app.areas.list),
            (Pane::Details, app.areas.details),
            (Pane::Logs, app.areas.logs),
        ];
        for (number, (pane, area)) in panes.into_iter().enumerate() {
            let color = if pane == focus {
                Color::Green
            } else {
                Color::Reset
            };
            // The corner, the number and the border around it all match.
            for (x, symbol) in ["╭", "─", "[", &(number + 1).to_string(), "]", "─"]
                .into_iter()
                .enumerate()
            {
                let cell = &buffer[(area.x + x as u16, area.y)];
                assert_eq!((cell.symbol(), cell.fg), (symbol, color));
            }
        }
        // Open tabs don't depend on the focus.
        let services = (app.areas.list.x + 6, app.areas.list.y);
        assert_eq!(buffer[services].fg, Color::Green);
        for tabs in [&app.areas.details_tabs, &app.areas.log_tabs] {
            assert_eq!(buffer[(tabs[0].x, tabs[0].y)].fg, Color::Green);
            assert_eq!(buffer[(tabs[1].x, tabs[1].y)].fg, Color::Reset);
        }
    }
}

#[tokio::test]
async fn the_footer_always_leads_to_the_keybindings() {
    let mut app = app_on("com.example.hotkeys").await;
    let footer = |app: &mut App, width| {
        let terminal = draw(app, width, 24);
        let buffer = terminal.backend().buffer();
        let line: String = (0..width).map(|x| buffer[(x, 23)].symbol()).collect();
        line.trim().to_owned()
    };
    press(&mut app, KeyCode::Char('3'));
    assert_eq!(
        footer(&mut app, 120),
        "Move: j/k | Tabs: [/] | Search: / | Follow: F | Pager: o | Copy path: Y | Quit: q | Keybindings: ?"
    );
    for key in ['1', '2', '3'] {
        press(&mut app, KeyCode::Char(key));
        for width in 27..130 {
            let footer = footer(&mut app, width);
            assert!(footer.starts_with("Move: j/k | "), "{footer}");
            assert!(footer.ends_with(" | Keybindings: ?"), "{footer}");
        }
    }
}

#[tokio::test]
async fn the_list_shows_the_position_in_its_bottom_border() {
    let mut app = app(&[]).await;
    let position = |app: &mut App| {
        let terminal = draw(app, 120, 24);
        let buffer = terminal.backend().buffer();
        let bottom = |area: Rect| -> String {
            (area.left()..area.right())
                .map(|x| buffer[(x, area.bottom() - 1)].symbol())
                .collect()
        };
        // The other panes have no selected line to count.
        for area in [app.areas.details, app.areas.logs] {
            assert_eq!(bottom(area).trim_matches(['╰', '╯', '─']), "");
        }
        // Part of the border, so in its colour.
        let area = app.areas.list;
        let color = buffer[(area.right() - 3, area.bottom() - 1)].fg;
        assert_eq!(color, buffer[(area.x, area.y)].fg);
        let line = bottom(area);
        assert!(line.ends_with("─╯"), "{line}");
        line.trim_matches(['╰', '╯', '─']).to_owned()
    };
    let total = app.rows.len();
    assert_eq!(position(&mut app), format!("1 of {total}"));
    press(&mut app, KeyCode::Char('G'));
    assert_eq!(position(&mut app), format!("{total} of {total}"));
    press(&mut app, KeyCode::Char('2'));
    assert_eq!(position(&mut app), format!("{total} of {total}"));
    type_text(&mut app, "/zzzz");
    assert_eq!(position(&mut app), "0 of 0");
}

#[tokio::test]
async fn a_scrollbar_appears_only_when_there_is_more_to_see() {
    let mut app = app_on_hotkeys().await;
    let generation = generation(&mut app);
    // The rows of each pane's right border that hold the thumb.
    let bars = |app: &mut App, height| {
        let terminal = draw(app, 120, height);
        let buffer = terminal.backend().buffer();
        [app.areas.list, app.areas.details, app.areas.logs].map(|area| {
            (0..area.height - 2)
                .filter(|row| buffer[(area.right() - 1, area.y + 1 + row)].symbol() == "▐")
                .collect::<Vec<_>>()
        })
    };
    // One service, all the details, no log.
    assert!(bars(&mut app, 60).iter().all(Vec::is_empty));

    press(&mut app, KeyCode::Esc);
    app.update(Msg::Log(generation, numbered(0..500)));
    press(&mut app, KeyCode::Char('g'));
    let [list, details, logs] = bars(&mut app, 12);
    let [list_end, details_end, logs_end] =
        [app.areas.list, app.areas.details, app.areas.logs].map(|area| area.height - 3);
    assert!(list.first() == Some(&0) && !list.contains(&list_end));
    assert!(details.first() == Some(&0) && !details.contains(&details_end));
    if !logs.is_empty() {
        assert_eq!(logs, [logs_end], "following stays at the end");
    }
    // The wheel moves it, though the selection stays.
    let area = app.areas.rows;
    for _ in 0..10 {
        mouse(&mut app, MouseEventKind::ScrollDown, area.x, area.y);
    }
    assert_eq!(bars(&mut app, 12)[0].last(), Some(&list_end));

    // The same for a log, from its end to its start.
    let mut app = app_on_hotkeys().await;
    let generation = self::generation(&mut app);
    app.update(Msg::Log(generation, numbered(0..500)));
    let logs = bars(&mut app, 30)[2].clone();
    let end = app.areas.logs.height - 3;
    assert_eq!(logs, [end]);
    press(&mut app, KeyCode::Char('3'));
    press(&mut app, KeyCode::Char('k'));
    assert_eq!(bars(&mut app, 30)[2], [end - 1]);
    press(&mut app, KeyCode::Char('g'));
    assert_eq!(bars(&mut app, 30)[2], [0]);

    // A single line can be too long to fit as well.
    let mut app = app_on_hotkeys().await;
    let generation = self::generation(&mut app);
    let line = LogLine {
        text: StyledText::plain("x".repeat(900)),
        ..LogLine::default()
    };
    app.update(Msg::Log(generation, LogEvent::Lines(vec![line])));
    assert!(!bars(&mut app, 24)[2].is_empty());
    assert!(bars(&mut app, 60)[2].is_empty());
}

#[tokio::test]
async fn popups_that_scroll_have_a_scrollbar_too() {
    // The thumb's rows on the popup's right border, and that border's height.
    let bar = |app: &mut App, height| {
        let terminal = draw(app, 100, height);
        let buffer = terminal.backend().buffer();
        let area = app.areas.modal;
        let rows: Vec<_> = (0..area.height - 2)
            .filter(|row| buffer[(area.right() - 1, area.y + 1 + row)].symbol() == "▐")
            .collect();
        (rows, area.height - 2)
    };
    for key in ["?", "f", "enter"] {
        let mut app = app_on("com.example.hotkeys").await;
        match key {
            "enter" => press(&mut app, KeyCode::Enter),
            _ => press(&mut app, KeyCode::Char(key.chars().next().unwrap())),
        };
        assert!(bar(&mut app, 80).0.is_empty(), "{key}: it all fits");
        let (rows, height) = bar(&mut app, 10);
        assert_eq!(rows.first(), Some(&0), "{key}");
        assert!(!rows.contains(&(height - 1)), "{key}");
        press(&mut app, KeyCode::Up);
        let (rows, height) = bar(&mut app, 10);
        assert_eq!(rows.last(), Some(&(height - 1)), "{key}");
        assert!(!rows.contains(&0), "{key}");
    }
}

#[tokio::test]
async fn keybindings_popup() {
    let mut app = app(&[]).await;
    press(&mut app, KeyCode::Char('?'));
    insta::assert_snapshot!(draw(&mut app, 80, 24).backend());
    type_text(&mut app, &"j".repeat(17));
    insta::assert_snapshot!(
        "keybindings_popup_explains",
        draw(&mut app, 80, 24).backend()
    );
    insta::assert_snapshot!("keybindings_popup_40x15", draw(&mut app, 40, 15).backend());
}

#[tokio::test]
async fn popup_titles_have_the_color_of_their_border() {
    for (key, title, color) in [
        ('?', "Keybindings", Color::Green),
        ('f', "Filter", Color::Green),
        ('\n', "com.example.hotkeys", Color::Green),
        ('x', "Stop com.example.hotkeys?", Color::Green),
    ] {
        let mut app = app_on("com.example.hotkeys").await;
        match key {
            '\n' => press(&mut app, KeyCode::Enter),
            key => press(&mut app, KeyCode::Char(key)),
        };
        let terminal = draw(&mut app, 100, 40);
        let buffer = terminal.backend().buffer();
        let area = app.areas.modal;
        for (x, c) in format!("╭─{title}─").chars().enumerate() {
            let cell = &buffer[(area.x + x as u16, area.y)];
            assert_eq!((cell.symbol(), cell.fg), (c.to_string().as_str(), color));
        }
    }
}

#[tokio::test]
async fn keybindings_can_be_highlighted_and_explained() {
    let mut app = app_on("com.example.hotkeys").await;
    press(&mut app, KeyCode::Char('?'));
    let list = {
        draw(&mut app, 100, 40);
        app.areas.modal
    };
    // Every one can be reached, in the order shown, and is explained in full
    // unless it speaks for itself.
    for binding in BINDINGS {
        let terminal = draw(&mut app, 100, 40);
        let buffer = terminal.backend().buffer();
        let row = |area: Rect, y: u16| -> String {
            (area.left() + 2..area.right() - 2)
                .map(|x| buffer[(x, y)].symbol())
                .collect()
        };
        let highlighted = (list.top()..list.bottom())
            .find(|y| {
                buffer[(list.x + 2, *y)]
                    .modifier
                    .contains(Modifier::REVERSED)
            })
            .expect("the highlight is in view");
        assert!(row(list, highlighted).contains(binding.help));
        assert_eq!(app.areas.modal, list, "nothing jumps around");
        let about = app.areas.about;
        let shown: Vec<String> = (about.top() + 1..about.bottom().max(1) - 1)
            .map(|y| row(about, y).trim().to_owned())
            .collect();
        let expected = binding.command.about().unwrap_or("");
        assert_eq!(shown.join(" "), expected, "{}", binding.help);
        if !about.is_empty() {
            assert_eq!((about.y, about.width), (list.bottom(), list.width));
        }
        press(&mut app, KeyCode::Char('j'));
    }
    // What the mouse does can be read but not run.
    assert!(press(&mut app, KeyCode::Enter).is_empty());
    assert!(matches!(app.modal, Some(Modal::Help(_))));
    // Going back up ends at the first heading.
    for _ in BINDINGS {
        press(&mut app, KeyCode::Char('k'));
    }
    let screen = draw(&mut app, 100, 40).backend().to_string();
    assert!(screen.contains("─── Move"));
}

#[tokio::test]
async fn enter_runs_the_highlighted_keybinding() {
    let open_on = async |command: Command| {
        let mut app = app_on("com.example.hotkeys").await;
        press(&mut app, KeyCode::Char('?'));
        let index = BINDINGS.iter().position(|b| b.command == command).unwrap();
        for _ in 0..index {
            press(&mut app, KeyCode::Char('j'));
        }
        app
    };
    let mut app = open_on(Command::Focus(Pane::Logs)).await;
    press(&mut app, KeyCode::Enter);
    assert!(app.modal.is_none());
    assert_eq!(app.focus, Pane::Logs);

    // It still asks first where the key itself would.
    let mut app = open_on(Command::Act(Action::Stop)).await;
    assert!(press(&mut app, KeyCode::Enter).is_empty());
    let effects = press(&mut app, KeyCode::Char('y'));
    assert_eq!(
        commands(&effects),
        ["launchctl kill SIGTERM gui/501/com.example.hotkeys"]
    );
}

#[tokio::test]
async fn the_mouse_reads_keybindings_without_running_them() {
    let mut app = app_on("com.example.hotkeys").await;
    press(&mut app, KeyCode::Char('?'));
    draw(&mut app, 100, 40);
    let start = BINDINGS
        .iter()
        .position(|b| b.command == Command::Act(Action::Start))
        .unwrap();
    let (place, _) = *app.areas.entries.iter().find(|(_, i)| *i == start).unwrap();
    assert!(click(&mut app, place).is_empty());
    draw(&mut app, 100, 40);
    let about = app.areas.about;
    assert!(!about.is_empty());
    // Clicking the explanation doesn't close anything.
    click(&mut app, about);
    let cursor = |app: &App| match &app.modal {
        Some(Modal::Help(help)) => help.cursor,
        _ => panic!("closed"),
    };
    assert_eq!(cursor(&app), start);

    // The wheel scrolls to the end and back, leaving the highlight alone.
    for _ in 0..50 {
        mouse(&mut app, MouseEventKind::ScrollDown, place.x, place.y);
    }
    let screen = draw(&mut app, 100, 40).backend().to_string();
    assert!(screen.contains("under the pointer"));
    assert_eq!(cursor(&app), start);
    mouse(&mut app, MouseEventKind::ScrollUp, place.x, place.y);
    let screen = draw(&mut app, 100, 40).backend().to_string();
    assert!(!screen.contains("under the pointer"));
    press(&mut app, KeyCode::Char('j'));
    assert_eq!(cursor(&app), start + 1);
}

#[tokio::test]
async fn the_highlight_in_popups_spans_the_whole_row() {
    for (key, downs) in [('?', 0), ('?', 16), ('f', 0), ('\n', 1)] {
        let mut app = app_on("com.example.hotkeys").await;
        press(
            &mut app,
            match key {
                '\n' => KeyCode::Enter,
                key => KeyCode::Char(key),
            },
        );
        for _ in 0..downs {
            press(&mut app, KeyCode::Char('j'));
        }
        for width in [100, 40] {
            let terminal = draw(&mut app, width, 40);
            let buffer = terminal.backend().buffer();
            let area = app.areas.modal;
            let selected = |x, y| buffer[(x, y)].modifier.contains(Modifier::REVERSED);
            let rows: Vec<_> = (area.top()..area.bottom())
                .filter(|&y| selected(area.x + 2, y))
                .collect();
            assert_eq!(rows.len(), 1, "{key:?}");
            // Up to the padding inside the border, and no further.
            for x in area.left()..area.right() {
                let inside = x >= area.left() + 2 && x < area.right() - 2;
                assert_eq!(selected(x, rows[0]), inside, "{key:?} at {x}");
            }
        }
    }
}

/// An app following a log of `lines`, with the logs focused.
async fn app_on_log(lines: std::ops::Range<usize>) -> (App, u64) {
    let mut app = app_on_hotkeys().await;
    let generation = generation(&mut app);
    app.update(Msg::Log(generation, numbered(lines)));
    press(&mut app, KeyCode::Char('3'));
    (app, generation)
}

/// The log's lines in view.
fn log_lines(app: &mut App) -> Vec<String> {
    draw(app, 120, 30);
    let rows = app.logs.rows.iter();
    rows.map(|row| app.logs.line(row.line).text.text.clone())
        .collect()
}

#[tokio::test]
async fn the_logs_have_their_own_search() {
    let (mut app, generation) = app_on_log(0..100).await;
    let services = app.query.clone();
    type_text(&mut app, "/7 LINE");
    assert_eq!(app.query, services, "the services have their own");
    let found = log_lines(&mut app);
    assert!(found.iter().all(|line| line.contains('7')), "{found:?}");
    assert_eq!(app.logs.count(), 19);
    insta::assert_snapshot!(draw(&mut app, 100, 30).backend());

    // New lines are searched as they arrive.
    app.update(Msg::Log(generation, numbered(100..110)));
    assert_eq!(app.logs.count(), 20);
    assert_eq!(log_lines(&mut app).last().unwrap(), "line 107");

    // Enter keeps the results, and the keys work again.
    press(&mut app, KeyCode::Enter);
    assert!(!app.logs.typing);
    press(&mut app, KeyCode::Char('g'));
    assert_eq!(log_lines(&mut app)[0], "line 7");

    // Esc clears this search only, staying around the same place.
    for _ in 0..3 {
        press(&mut app, KeyCode::Char('j'));
    }
    let top = log_lines(&mut app)[0].clone();
    press(&mut app, KeyCode::Esc);
    assert_eq!(app.logs.count(), 110);
    assert_eq!(app.focus, Pane::Logs);
    assert_eq!(app.query, services);
    assert_eq!(log_lines(&mut app)[0], top);
}

#[tokio::test]
async fn a_log_search_survives_trimming_and_copying() {
    let (mut app, generation) = app_on_log(0..MAX_LINES).await;
    type_text(&mut app, "/99");
    press(&mut app, KeyCode::Enter);
    let before = app.logs.count();
    // As many again push out every old line.
    for start in (0..MAX_LINES).step_by(1000) {
        let next = numbered(start..(start + 1000).min(MAX_LINES));
        app.update(Msg::Log(generation, next));
        assert!(log_lines(&mut app).iter().all(|line| line.contains("99")));
    }
    assert_eq!(app.logs.lines.len(), MAX_LINES);
    assert_eq!(app.logs.count(), before);

    // Dragging copies only what is shown.
    let shown = log_lines(&mut app);
    let area = app.areas.log_text;
    let left = MouseButton::Left;
    mouse(&mut app, MouseEventKind::Down(left), area.x, area.y);
    mouse(
        &mut app,
        MouseEventKind::Drag(left),
        area.right(),
        area.y + 1,
    );
    let up = mouse(&mut app, MouseEventKind::Up(left), area.right(), area.y + 1);
    assert_eq!(copied(&up), Some(shown[..2].join("\n").as_str()));
}

#[tokio::test]
async fn searches_end_typing_when_leaving_the_pane() {
    let (mut app, _) = app_on_log(0..100).await;
    type_text(&mut app, "/zzz");
    let screen = draw(&mut app, 120, 30).backend().to_string();
    assert!(screen.contains("No lines match"), "{screen}");
    let list = app.areas.rows;
    click(&mut app, list);
    assert!(!app.logs.typing);
    // Keys are commands again, not text for the log's search.
    press(&mut app, KeyCode::Char('?'));
    assert!(matches!(app.modal, Some(Modal::Help(_))));
    press(&mut app, KeyCode::Esc);
    // Another log starts without a search.
    assert_eq!(app.logs.query, "zzz");
    press(&mut app, KeyCode::Char('t'));
    assert_eq!(app.logs.query, "");
}

#[tokio::test]
async fn search_boxes_fit_any_size() {
    let (mut app, _) = app_on_log(0..100).await;
    type_text(&mut app, "/a long text that will not fit in a small window");
    press(&mut app, KeyCode::Char('1'));
    for pane in ['3', '1'] {
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Esc);
        press(&mut app, KeyCode::Char(pane));
        type_text(&mut app, "/a long text that will not fit in a small window");
        for (width, height) in [(1, 1), (3, 3), (12, 5), (40, 15), (80, 12), (300, 90)] {
            draw(&mut app, width, height);
        }
        // The end stays in view, where the typing happens.
        let screen = draw(&mut app, 40, 15).backend().to_string();
        assert!(screen.contains("small window▏"), "{screen}");
    }
}

#[tokio::test]
async fn typed_text_has_the_usual_color() {
    // In the services, the logs and the keybindings.
    for (keys, label) in [
        ("/hot", "Search: "),
        ("3/hot", "Search: "),
        ("?/hot", "Filter ('@' for keybindings): "),
    ] {
        let mut app = app_on_hotkeys().await;
        press(&mut app, KeyCode::Esc);
        type_text(&mut app, keys);
        for typing in [true, false] {
            let terminal = draw(&mut app, 120, 40);
            let buffer = terminal.backend().buffer();
            let input = format!("{label}hot");
            let (x, y) = (0..40)
                .find_map(|y| {
                    let row: String = (0..120).map(|x| buffer[(x, y)].symbol()).collect();
                    let start = row.find(&input)?;
                    Some((row[..start].chars().count() as u16, y))
                })
                .expect("the input is in view");
            let text = x + label.len() as u16;
            assert!((x..text - 1).all(|x| buffer[(x, y)].fg == Color::Cyan));
            // With the caret, if there is one.
            assert!((text..text + 4).all(|x| buffer[(x, y)].fg == Color::Reset));
            if typing {
                press(&mut app, KeyCode::Enter);
            }
        }
    }
}

#[tokio::test]
async fn searching_a_full_log_is_quick() {
    let (mut app, _) = app_on_log(0..MAX_LINES).await;
    type_text(&mut app, "/");
    let start = std::time::Instant::now();
    type_text(&mut app, "line 99");
    let each = start.elapsed() / 7;
    assert!(each.as_millis() < 500, "{each:?}");
}

#[tokio::test]
async fn the_colors_are_those_of_lazygit() {
    let mut app = app_on("com.example.hotkeys").await;
    // The list's border. The highlight and the footer are always the same.
    let border = |app: &mut App| {
        let terminal = draw(app, 120, 30);
        let buffer = terminal.backend().buffer();
        let (list, rows) = (app.areas.list, app.areas.rows);
        let y = rows.y + (app.cursor - app.areas.first_row) as u16;
        let selected = &buffer[(rows.x + 3, y)];
        assert_eq!((selected.fg, selected.bg), (Color::Reset, Color::Reset));
        assert_eq!(selected.modifier, Modifier::REVERSED);
        assert_eq!(buffer[(1, 29)].fg, Color::Blue);
        buffer[(list.x, list.y)].fg
    };
    assert_eq!(border(&mut app), Color::Green);
    press(&mut app, KeyCode::Char('2'));
    assert_eq!(border(&mut app), Color::Reset);
    press(&mut app, KeyCode::Char('1'));
    // A popup takes the focus from the pane.
    press(&mut app, KeyCode::Char('?'));
    assert_eq!(border(&mut app), Color::Reset);
    // Searching turns what is focused cyan.
    type_text(&mut app, "/a");
    let terminal = draw(&mut app, 120, 30);
    let place = app.areas.modal;
    let corner = &terminal.backend().buffer()[(place.x, place.y)];
    assert_eq!(corner.fg, Color::Cyan);
    press(&mut app, KeyCode::Esc);
    press(&mut app, KeyCode::Esc);
    type_text(&mut app, "/hotkeys");
    assert_eq!(border(&mut app), Color::Cyan);
    press(&mut app, KeyCode::Enter);
    assert_eq!(border(&mut app), Color::Cyan, "until it is cleared");
    press(&mut app, KeyCode::Esc);
    assert_eq!(border(&mut app), Color::Green);
}

#[tokio::test]
async fn the_highlight_keeps_the_color_of_the_state() {
    let mut app = app(&["--all"]).await;
    let glyph = |app: &mut App, index: usize| {
        let terminal = draw(app, 120, 40);
        let (rows, buffer) = (app.areas.rows, terminal.backend().buffer());
        let cell = &buffer[(rows.x + 1, rows.y + index as u16)];
        // What is seen: reversing swaps the colours.
        let (mut front, mut back) = (cell.fg, cell.bg);
        let reversed = cell.modifier.contains(Modifier::REVERSED);
        assert_eq!(reversed, app.cursor == index);
        if reversed {
            (front, back) = (back, front);
        }
        assert_eq!(back, Color::Reset, "the same background as the row");
        (cell.symbol().to_owned(), front)
    };
    let mut colors = Vec::new();
    for index in 0..app.rows.len() - 1 {
        let (symbol, selected) = glyph(&mut app, index);
        press(&mut app, KeyCode::Char('j'));
        let (same, normal) = glyph(&mut app, index);
        assert_eq!(symbol, same);
        let expected = match normal {
            Color::DarkGray => Color::Reset,
            color => color,
        };
        assert_eq!(selected, expected, "{symbol}");
        colors.push(normal);
    }
    for color in [Color::Green, Color::Red, Color::DarkGray, Color::Reset] {
        assert!(colors.contains(&color), "{color} wasn't tried");
    }
}

#[tokio::test]
async fn the_highlight_has_room_around_the_text() {
    for width in [160, 80, 40] {
        let mut app = app_on("com.example.hotkeys").await;
        let terminal = draw(&mut app, width, 40);
        let (rows, buffer) = (app.areas.rows, terminal.backend().buffer());
        assert_eq!(
            rows.width,
            app.areas.list.width - 2,
            "from border to border"
        );
        for (index, y) in (rows.top()..rows.bottom()).enumerate() {
            for x in [rows.left(), rows.right() - 1] {
                assert_eq!(buffer[(x, y)].symbol(), " ");
            }
            for x in rows.left()..rows.right() {
                let reversed = buffer[(x, y)].modifier.contains(Modifier::REVERSED);
                assert_eq!(reversed, index == app.cursor - app.areas.first_row);
            }
        }
    }
}

#[tokio::test]
async fn dragging_its_border_resizes_the_list() {
    let left = MouseButton::Left;
    let mut app = app_on("com.example.hotkeys").await;
    press(&mut app, KeyCode::Char('3'));
    let width = |app: &mut App, screen: u16| {
        draw(app, screen, 30);
        let (list, details, logs) = (app.areas.list, app.areas.details, app.areas.logs);
        assert_eq!((details.x, logs.x), (list.right(), list.right()));
        assert_eq!(details.right(), screen);
        list.width
    };
    assert_eq!(width(&mut app, 120), 60);
    // Either of the two borders will do, and the grabbed one follows the mouse.
    for (grab, to, expected) in [(59, 79, 80), (80, 45, 45), (44, 44, 45)] {
        mouse(&mut app, MouseEventKind::Down(left), grab, 10);
        mouse(&mut app, MouseEventKind::Drag(left), 70, 12);
        mouse(&mut app, MouseEventKind::Drag(left), to, 25);
        assert_eq!(width(&mut app, 120), expected);
        mouse(&mut app, MouseEventKind::Up(left), to, 25);
        // Nothing follows the mouse any more.
        mouse(&mut app, MouseEventKind::Drag(left), 100, 5);
        assert_eq!(width(&mut app, 120), expected);
    }
    assert_eq!(app.focus, Pane::Logs, "resizing isn't a click on a pane");
    assert_eq!(selected(&app), "com.example.hotkeys");

    // It keeps its share of a wider screen, and comes back exactly.
    assert_eq!(width(&mut app, 240), 90);
    draw(&mut app, 80, 30);
    assert_eq!(width(&mut app, 120), 45);

    // Neither side can disappear.
    for (to, expected) in [(0, 30), (119, 90)] {
        let border = app.areas.list.right() - 1;
        mouse(&mut app, MouseEventKind::Down(left), border, 10);
        mouse(&mut app, MouseEventKind::Drag(left), to, 10);
        mouse(&mut app, MouseEventKind::Up(left), to, 10);
        assert_eq!(width(&mut app, 120), expected);
    }

    // With the panes stacked there is nothing to drag, so it's a click.
    draw(&mut app, 80, 30);
    let list = app.areas.list;
    mouse(&mut app, MouseEventKind::Down(left), list.right() - 1, 3);
    assert_eq!(app.focus, Pane::List);
}

#[tokio::test]
async fn the_border_shows_that_it_can_be_dragged() {
    let left = MouseButton::Left;
    let mut app = app_on("com.example.hotkeys").await;
    // The two borders from top to bottom, if they are highlighted.
    let highlight = |app: &mut App| {
        let terminal = draw(app, 120, 30);
        app.dirty = false;
        let buffer = terminal.backend().buffer();
        let x = app.areas.list.right() - 1;
        let cells = |x| (0..29).map(move |y| &buffer[(x, y)]);
        let thick = cells(x).any(|cell| cell.symbol() == "┒");
        assert_eq!(thick, app.at_divider().is_some());
        for cell in cells(x).chain(cells(x + 1)).filter(|_| thick) {
            assert_eq!(cell.fg, Color::Green);
            assert!("┃▐┒┚┨┎┖┠".contains(cell.symbol()), "{}", cell.symbol());
        }
        thick
    };
    let moved = MouseEventKind::Moved;
    assert!(!highlight(&mut app));
    mouse(&mut app, moved, 30, 10);
    assert!(!app.dirty, "nothing to redraw");
    for (x, expected) in [(58, false), (59, true), (60, true), (61, false)] {
        mouse(&mut app, moved, x, 10);
        assert_eq!(highlight(&mut app), expected, "{x}");
    }

    // It stays while dragging, even where the border can't follow.
    mouse(&mut app, MouseEventKind::Down(left), 59, 10);
    mouse(&mut app, MouseEventKind::Drag(left), 5, 10);
    assert!(highlight(&mut app));
    mouse(&mut app, MouseEventKind::Up(left), 5, 10);
    assert!(app.dirty && !highlight(&mut app));

    // A search box joins the border, and a popup covers it.
    type_text(&mut app, "/hot");
    mouse(&mut app, moved, 29, 10);
    assert!(highlight(&mut app));
    press(&mut app, KeyCode::Esc);
    press(&mut app, KeyCode::Char('?'));
    assert!(!highlight(&mut app));
    press(&mut app, KeyCode::Esc);
    assert!(highlight(&mut app));

    // The mouse may have left the window along with the focus.
    app.update(Msg::FocusLost);
    assert!(app.dirty && !highlight(&mut app));

    // A release that wasn't reported doesn't leave it stuck to the mouse.
    mouse(&mut app, MouseEventKind::Down(left), 29, 10);
    mouse(&mut app, moved, 80, 10);
    assert!(!highlight(&mut app));
    mouse(&mut app, MouseEventKind::Drag(left), 90, 10);
    highlight(&mut app);
    assert_eq!(app.areas.list.width, 30);
}

#[tokio::test]
async fn dragging_between_the_details_and_logs_resizes_them() {
    let left = MouseButton::Left;
    // Beside the list, and below it.
    for (width, height, total) in [(120, 41, 40), (80, 37, 24)] {
        let mut app = app_on("com.example.hotkeys").await;
        let size = |app: &mut App, height: u16| {
            draw(app, width, height);
            let (details, logs) = (app.areas.details, app.areas.logs);
            assert_eq!(logs.y, details.bottom());
            assert_eq!(logs.bottom(), height - 1);
            details.height
        };
        assert_eq!(size(&mut app, height), total / 2);
        let list = app.areas.list;
        let x = app.areas.details.x + 20;
        let mut drag = |by: i16, off: u16| {
            size(&mut app, height);
            let from = app.areas.details.bottom() - 1 + off;
            mouse(&mut app, MouseEventKind::Down(left), x, from);
            let to = from.saturating_add_signed(by);
            mouse(&mut app, MouseEventKind::Drag(left), x, to);
            assert_eq!(app.at_divider(), Some(Divider::Details));
            mouse(&mut app, MouseEventKind::Up(left), x, to);
            assert_eq!(app.focus, Pane::List, "it wasn't a click");
            size(&mut app, height)
        };
        assert_eq!(drag(4, 0), total / 2 + 4);
        assert_eq!(drag(-6, 1), total / 2 - 2);
        // Neither can disappear.
        assert_eq!(drag(-100, 0), 5);
        assert_eq!(drag(100, 0), total - 5);
        assert_eq!(app.areas.list, list);
        // They keep their share, even where there is hardly any room.
        if width == 120 {
            assert_eq!(size(&mut app, 81), 70);
            assert_eq!(size(&mut app, 7), 3);
            assert_eq!(size(&mut app, height), 35);
        }
    }
}

#[tokio::test]
async fn the_line_between_details_and_logs_is_highlighted() {
    let left = MouseButton::Left;
    let mut app = app_on("com.example.hotkeys").await;
    draw(&mut app, 120, 30);
    let (details, logs) = (app.areas.details, app.areas.logs);
    let text = |app: &mut App, y: u16| {
        let terminal = draw(app, 120, 30);
        let buffer = terminal.backend().buffer();
        let row = (details.x..details.right()).map(|x| buffer[(x, y)].symbol());
        row.collect::<String>()
    };
    let title = text(&mut app, logs.y);
    for y in [logs.y - 1, logs.y] {
        mouse(&mut app, MouseEventKind::Moved, details.x + 30, y);
        assert_eq!(app.at_divider(), Some(Divider::Details));
        let above = text(&mut app, logs.y - 1);
        assert!(above.starts_with("┕━") && above.ends_with("━┙"), "{above}");
        let below = text(&mut app, logs.y);
        assert!(below.starts_with("┍━[3]━Logs"), "{below}");
        assert!(below.ends_with("━┑"), "{below}");
        let thin = below.replace('━', "─").replace('┍', "╭").replace('┑', "╮");
        assert_eq!(thin, title, "only the line changes");
    }
    // Where the dividers meet, the one beside the list wins.
    mouse(&mut app, MouseEventKind::Moved, details.x, logs.y);
    assert_eq!(app.at_divider(), Some(Divider::List));
    for y in [logs.y - 2, logs.y + 1] {
        mouse(&mut app, MouseEventKind::Moved, details.x + 30, y);
        assert_eq!(app.at_divider(), None);
    }

    // The tabs on it can still be clicked.
    let tab = app.areas.log_tabs[1];
    assert_eq!(tab.y, logs.y);
    assert_eq!(app.logs.choice, 0);
    mouse(&mut app, MouseEventKind::Down(left), tab.x, tab.y);
    mouse(&mut app, MouseEventKind::Up(left), tab.x, tab.y);
    assert_eq!((app.focus, app.logs.choice), (Pane::Logs, 1));
}

#[tokio::test]
async fn pane_sizes_outlast_the_app() {
    let left = MouseButton::Left;
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("not/there/yet/layout.json");
    assert_eq!(Layout::load(&path), Layout::default());

    let mut app = app_on("com.example.hotkeys").await;
    let sizes = |app: &mut App| {
        draw(app, 120, 41);
        (app.areas.list.width, app.areas.details.height)
    };
    assert_eq!(sizes(&mut app), (60, 20));
    // Only the end of a drag saves, and a click doesn't.
    for (from, to, saves) in [
        ((59, 5), (44, 5), true),
        ((80, 19), (80, 27), true),
        ((44, 5), (44, 5), false),
    ] {
        mouse(&mut app, MouseEventKind::Down(left), from.0, from.1);
        if saves {
            let effects = mouse(&mut app, MouseEventKind::Drag(left), to.0, to.1);
            assert!(effects.is_empty());
        }
        let effects = mouse(&mut app, MouseEventKind::Up(left), to.0, to.1);
        let saved = effects.iter().find_map(|effect| match effect {
            Effect::SaveLayout(layout) => Some(*layout),
            _ => None,
        });
        assert_eq!(saved.is_some(), saves);
        if let Some(layout) = saved {
            layout.save(&path).unwrap();
        }
        sizes(&mut app);
    }

    let mut next = app_on("com.example.hotkeys").await;
    next.restore(Layout::load(&path));
    assert_eq!(sizes(&mut next), (45, 28));
    let files = std::fs::read_dir(path.parent().unwrap()).unwrap();
    assert_eq!(files.count(), 1, "nothing else is left behind");

    // Whatever is in the file, the panes can be drawn.
    for (json, expected) in [
        ("", (60, 20)),
        ("{\"list_width\": 7}", (60, 20)),
        ("{\"list_width\": {\"size\": 65535, \"of\": 0}}", (90, 20)),
        ("{\"details_height\": {\"size\": 0, \"of\": 9}}", (60, 5)),
    ] {
        std::fs::write(&path, json).unwrap();
        next.restore(Layout::load(&path));
        assert_eq!(sizes(&mut next), expected, "{json}");
    }
    let share = Share { size: 1, of: 3 };
    assert_eq!(share.out_of(1, 30), 0);
}

#[test]
fn the_layout_is_kept_with_other_state() {
    let file = |state: Option<&str>| layout::file("/home".as_ref(), state.map(Into::into));
    let usual = Path::new("/home/.local/state/launchctl-tui/layout.json");
    assert_eq!(file(None), usual);
    assert_eq!(file(Some("")), usual);
    assert_eq!(file(Some("relative")), usual);
    let other = Path::new("/state/launchctl-tui/layout.json");
    assert_eq!(file(Some("/state")), other);
}

#[tokio::test]
async fn pane_sizes_are_saved_however_a_drag_ends() {
    let left = MouseButton::Left;
    let q = || Msg::Key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE));
    let moved = || {
        Msg::Mouse(MouseEvent {
            kind: MouseEventKind::Moved,
            column: 44,
            row: 5,
            modifiers: KeyModifiers::NONE,
        })
    };
    // Terminals may report movement first, or no release at all.
    for end in [moved(), q(), Msg::Quit] {
        let mut app = app_on("com.example.hotkeys").await;
        draw(&mut app, 120, 41);
        mouse(&mut app, MouseEventKind::Down(left), 59, 5);
        assert!(mouse(&mut app, MouseEventKind::Drag(left), 44, 5).is_empty());
        let name = format!("{end:?}");
        let effects = app.update(end);
        let saves = |effects: &[Effect]| {
            let mut effects = effects.iter();
            effects.any(|effect| matches!(effect, Effect::SaveLayout(_)))
        };
        assert!(saves(&effects), "{name}");
        // Once is enough.
        assert!(!saves(&mouse(&mut app, MouseEventKind::Up(left), 44, 5)));
    }
}

#[tokio::test]
async fn the_action_menu_explains_what_actions_do() {
    // Side by side, stacked, and too low for more than the actions.
    for (width, height) in [(120, 40), (80, 24), (40, 24), (80, 15)] {
        let mut app = app_on("com.example.hotkeys").await;
        press(&mut app, KeyCode::Enter);
        draw(&mut app, width, height);
        let menu = app.areas.modal;
        for command in Menu::COMMANDS {
            let terminal = draw(&mut app, width, height);
            let buffer = terminal.backend().buffer();
            assert_eq!(app.areas.modal, menu, "nothing jumps around");
            assert_eq!(app.areas.entries.len(), Menu::COMMANDS.len());
            let about = app.areas.about;
            if height == 15 {
                assert!(about.is_empty());
            } else {
                assert_eq!((about.x, about.y), (menu.x, menu.bottom()));
                assert_eq!(about.width, menu.width);
                let shown: Vec<String> = (about.top() + 1..about.bottom() - 1)
                    .map(|y| {
                        let row = about.left() + 2..about.right() - 2;
                        let row: String = row.map(|x| buffer[(x, y)].symbol()).collect();
                        row.trim().to_owned()
                    })
                    .collect();
                assert_eq!(shown.join(" "), command.about().unwrap());
                // Clicking on it to read doesn't close the menu.
                click(&mut app, about);
                assert!(matches!(app.modal, Some(Modal::Menu(_))));
            }
            press(&mut app, KeyCode::Char('j'));
        }
    }
}
