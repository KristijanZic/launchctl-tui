mod common;

use common::{DOMAINS, Fake, find, launchd, plists, roots, snapshot};
use launchctl_tui::launchd::{
    backend::Launchd,
    model::{Domain, LastExit, ServiceId, Source, State},
};

#[tokio::test]
async fn every_domain_is_merged() {
    let snapshot = snapshot().await;
    assert_eq!(snapshot.warnings, [""; 0]);
    let states: Vec<_> = snapshot
        .services
        .iter()
        .map(|s| {
            format!(
                "{} {:?} {}{}",
                s.id,
                s.source,
                s.state().describe(),
                if s.disabled { " disabled" } else { "" }
            )
        })
        .collect();
    assert_eq!(
        states,
        [
            "gui/501/application.com.example.App.1.2 Submitted running",
            "gui/501/com.apple.example.agent Apple stopped",
            "system/com.apple.example.daemon Apple running",
            "user/501/com.example.background UserAgent running",
            "user/501/com.example.background-off UserAgent unloaded",
            "gui/501/com.example.broken UserAgent unloaded",
            "gui/501/com.example.bundled Bundled stopped",
            "system/com.example.daemon GlobalDaemon running",
            "gui/501/com.example.hotkeys UserAgent running",
            "gui/501/com.example.jetsam UserAgent stopped",
            "gui/501/com.example.killed UserAgent failed",
            "gui/501/com.example.off UserAgent unloaded disabled",
            "gui/501/com.example.override UserAgent unloaded",
            "gui/501/com.example.plist-disabled UserAgent unloaded disabled",
            "gui/501/com.example.sync UserAgent failed",
            "gui/501/com.example.twice GlobalAgent stopped",
        ]
    );
}

#[tokio::test]
async fn plists_join_by_label_not_file_name() {
    let snapshot = snapshot().await;
    let sync = find(&snapshot, "gui/501/com.example.sync");
    assert_eq!(sync.last_exit(), Some(&LastExit::Code(1)));
    let plist = sync.plist.as_ref().unwrap();
    assert!(plist.path.ends_with("file-name-differs.plist"));
    assert_eq!(plist.info.as_ref().unwrap().schedule, ["every 15m"]);
}

#[tokio::test]
async fn binary_and_broken_plists_are_both_listed() {
    let snapshot = snapshot().await;
    let off = find(&snapshot, "gui/501/com.example.off");
    let info = off.plist.as_ref().unwrap().info.as_ref().unwrap();
    assert!(info.binary);
    assert_eq!(info.schedule, ["Mon at 03:30"]);
    let broken = find(&snapshot, "gui/501/com.example.broken");
    assert!(broken.plist.as_ref().unwrap().info.is_err());
}

#[tokio::test]
async fn duplicate_labels_follow_the_path_launchd_reports() {
    let snapshot = snapshot().await;
    let twice = find(&snapshot, "gui/501/com.example.twice");
    let root = plists();
    assert_eq!(
        twice.plist.as_ref().unwrap().path,
        root.join("global-agents/com.example.twice.plist")
    );
    assert_eq!(
        twice.shadowed,
        [root.join("user-agents/com.example.twice.plist")]
    );
}

#[tokio::test]
async fn an_unreadable_domain_is_unknown_not_unloaded() {
    let launchd = launchd(Fake {
        broken: Some("gui/501"),
        ..Fake::default()
    });
    let snapshot = launchd.snapshot().await;
    assert_eq!(snapshot.warnings.len(), 2);
    let hotkeys = find(&snapshot, "gui/501/com.example.hotkeys");
    assert_eq!(hotkeys.state(), State::Unknown);
    let daemon = find(&snapshot, "system/com.example.daemon");
    assert_eq!(daemon.state(), State::Running);
}

#[tokio::test]
async fn origins_are_looked_up_once_and_only_read_commands_run() {
    let fake = Fake::default();
    let calls = fake.calls.clone();
    let launchd = launchd(fake);
    launchd.snapshot().await;
    let first = std::mem::take(&mut *calls.lock().unwrap());
    // Six domain reads, plus the three jobs without exactly one plist.
    assert_eq!(first.len(), 9, "{first:?}");
    launchd.snapshot().await;
    assert_eq!(calls.lock().unwrap().len(), 6);
    launchd.forget_origins();
    launchd.snapshot().await;
    let calls = calls.lock().unwrap();
    assert_eq!(calls.len(), 15);
    assert!(
        first
            .iter()
            .chain(calls.iter())
            .all(|call| call.starts_with("print"))
    );
}

#[tokio::test]
async fn system_scope_leaves_agents_out() {
    let launchd = Launchd::new(Fake::default(), vec![Domain::System], roots());
    let snapshot = launchd.snapshot().await;
    assert!(
        snapshot
            .services
            .iter()
            .all(|s| s.id.domain == Domain::System)
    );
    assert_eq!(snapshot.services.len(), 2);
}

#[tokio::test]
async fn inspection_survives_awkward_arguments() {
    let launchd = launchd(Fake::default());
    let id = ServiceId {
        domain: DOMAINS[0],
        label: "com.example.hotkeys".into(),
    };
    let details = launchd.inspect(&id).await.unwrap();
    assert_eq!(details.arguments.len(), 3);
    assert!(details.arguments[2].ends_with("--config = {"));
    assert_eq!(details.runs.as_deref(), Some("3"));
    assert_eq!(details.stdout.as_deref(), Some("/tmp/hotkeys.log"));
}

#[test]
fn sources_come_from_the_path() {
    use launchctl_tui::launchd::discovery::{classify, standard_roots};
    let roots = standard_roots("/Users/me".as_ref());
    for (path, source) in [
        ("/Users/me/Library/LaunchAgents/a.plist", Source::UserAgent),
        (
            "/Library/LaunchDaemons/com.apple.fake.plist",
            Source::GlobalDaemon,
        ),
        (
            "/Library/Apple/System/Library/LaunchDaemons/a.plist",
            Source::Apple,
        ),
        ("/System/Volumes/Preboot/Cryptexes/a.plist", Source::Apple),
        (
            "/Applications/A.app/Contents/Library/LaunchAgents/a.plist",
            Source::Bundled,
        ),
        ("(submitted by Example[1])", Source::Submitted),
    ] {
        assert_eq!(classify(path, &roots), source, "{path}");
    }
}
