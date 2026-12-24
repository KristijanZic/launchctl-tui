//! Every change goes to a fake that only records it.

mod common;

use std::{
    fs::{self, Permissions},
    os::unix::fs::{PermissionsExt, symlink},
    path::PathBuf,
    sync::{Arc, atomic::AtomicUsize},
};

use common::{Fake, find, launchd, plists, snapshot};
use launchctl_tui::launchd::{
    actions::{Action, Job, Step, check_edit},
    backend::JobError,
    draft::{Draft, Review, SaveError},
    model::{Service, Source},
};
use tempfile::TempDir;

/// Run an action on a fixture service and report `(result, what ran)`.
async fn perform(fake: Fake, action: Action, target: &str) -> (Result<(), JobError>, Vec<String>) {
    let changes = fake.changes.clone();
    let mut job = plan(action, target).await;
    let result = launchd(fake).perform(&mut job, false).await;
    let changes = changes.lock().unwrap().clone();
    (result, portable(changes))
}

async fn plan(action: Action, target: &str) -> Job {
    action.plan(find(&snapshot().await, target)).unwrap().job
}

fn portable(commands: Vec<String>) -> Vec<String> {
    let root = plists().display().to_string();
    commands
        .into_iter()
        .map(|command| command.replace(&root, ""))
        .collect()
}

#[tokio::test]
async fn each_action_runs_exactly_these_commands() {
    let hotkeys = "gui/501/com.example.hotkeys";
    let daemon = "system/com.example.daemon";
    for (action, target, expected) in [
        (
            Action::Start,
            "gui/501/com.example.sync",
            vec!["launchctl kickstart gui/501/com.example.sync"],
        ),
        (
            Action::Stop,
            hotkeys,
            vec!["launchctl kill SIGTERM gui/501/com.example.hotkeys"],
        ),
        (
            Action::Kill,
            daemon,
            vec!["sudo launchctl kill SIGKILL system/com.example.daemon"],
        ),
        (
            Action::Restart,
            daemon,
            vec!["sudo launchctl kickstart -k system/com.example.daemon"],
        ),
        (
            Action::Load,
            "gui/501/com.example.override",
            vec!["launchctl bootstrap gui/501 /user-agents/com.example.override.plist"],
        ),
        (
            Action::Load,
            "user/501/com.example.background-off",
            vec!["launchctl bootstrap user/501 /user-agents/com.example.background-off.plist"],
        ),
        (
            // A disabled job can't load, so it is enabled first.
            Action::Load,
            "gui/501/com.example.off",
            vec![
                "launchctl enable gui/501/com.example.off",
                "launchctl bootstrap gui/501 /user-agents/com.example.off.plist",
            ],
        ),
        (
            Action::Unload,
            hotkeys,
            vec!["launchctl bootout gui/501/com.example.hotkeys"],
        ),
        (
            Action::Reload,
            daemon,
            vec![
                "sudo launchctl bootout system/com.example.daemon",
                "sudo launchctl bootstrap system /daemons/com.example.daemon.plist",
            ],
        ),
        (
            Action::Enable,
            "gui/501/com.example.off",
            vec!["launchctl enable gui/501/com.example.off"],
        ),
        (
            Action::Disable,
            hotkeys,
            vec!["launchctl disable gui/501/com.example.hotkeys"],
        ),
    ] {
        let (result, ran) = perform(Fake::default(), action, target).await;
        assert_eq!(result, Ok(()), "{action:?} {target}");
        assert_eq!(ran, expected, "{action:?} {target}");
    }
}

#[tokio::test]
async fn apple_services_refuse_everything() {
    let snapshot = snapshot().await;
    let apple: Vec<&Service> = snapshot
        .services
        .iter()
        .filter(|service| service.source == Source::Apple)
        .collect();
    assert_eq!(apple.len(), 2);
    for service in apple {
        // Whatever state it is in, not just the current one.
        for disabled in [false, true] {
            let service = Service {
                disabled,
                ..service.clone()
            };
            for action in Action::ALL {
                let reason = action.plan(&service).unwrap_err();
                assert!(reason.contains("SIP"), "{action:?}: {reason}");
            }
            assert!(check_edit(&service).unwrap_err().contains("SIP"));
        }
    }
}

#[tokio::test]
async fn interruptions_and_system_changes_need_confirmation() {
    let snapshot = snapshot().await;
    for service in &snapshot.services {
        for action in Action::ALL {
            let Ok(plan) = action.plan(service) else {
                continue;
            };
            let harmless = matches!(action, Action::Start | Action::Load | Action::Enable);
            let system = service.id.to_string().starts_with("system/");
            let several = plan.job.steps.len() > 1;
            assert_eq!(
                plan.confirm,
                !harmless || system || several,
                "{action:?} {}",
                service.id
            );
        }
    }
}

#[tokio::test]
async fn impossible_actions_say_why() {
    let snapshot = snapshot().await;
    for (action, target, reason) in [
        (
            Action::Start,
            "gui/501/com.example.hotkeys",
            "already running",
        ),
        (Action::Start, "gui/501/com.example.off", "isn't loaded"),
        (Action::Stop, "gui/501/com.example.sync", "isn't running"),
        (Action::Load, "gui/501/com.example.sync", "already loaded"),
        (
            Action::Load,
            "gui/501/com.example.broken",
            "plist isn't usable",
        ),
        (
            Action::Enable,
            "gui/501/com.example.sync",
            "already enabled",
        ),
        (
            Action::Disable,
            "gui/501/com.example.off",
            "already disabled",
        ),
        (
            Action::Unload,
            "gui/501/application.com.example.App.1.2",
            "managed by the app",
        ),
    ] {
        let error = action.plan(find(&snapshot, target)).unwrap_err();
        assert!(error.contains(reason), "{action:?} {target}: {error}");
    }
    let bundled = find(&snapshot, "gui/501/com.example.bundled");
    assert!(check_edit(bundled).unwrap_err().contains("signature"));
}

#[tokio::test]
async fn reload_waits_until_the_old_job_is_gone() {
    let fake = Fake {
        lingers: AtomicUsize::new(3),
        ..Fake::default()
    };
    let calls = fake.calls.clone();
    let (result, ran) = perform(fake, Action::Reload, "gui/501/com.example.hotkeys").await;
    assert_eq!(result, Ok(()));
    assert_eq!(ran.len(), 2);
    let polls = calls.lock().unwrap().len();
    assert!(polls >= 3, "only looked {polls} times");
}

#[tokio::test]
async fn an_unload_still_in_progress_is_not_a_failure() {
    let fake = Fake {
        refuses: Some(("bootout", "Boot-out failed: 36: Operation now in progress")),
        ..Fake::default()
    };
    let (result, _) = perform(fake, Action::Unload, "gui/501/com.example.hotkeys").await;
    assert_eq!(result, Ok(()));
}

#[tokio::test]
async fn a_failed_reload_reports_how_far_it_got() {
    let fake = Fake {
        refuses: Some(("bootstrap", "Bootstrap failed: 5: Input/output error")),
        ..Fake::default()
    };
    let mut job = plan(Action::Reload, "gui/501/com.example.hotkeys").await;
    let result = launchd(fake).perform(&mut job, false).await;
    assert!(matches!(result, Err(JobError::Failed(message)) if message.contains("5:")));
    assert_eq!(job.done, 1);
}

#[tokio::test]
async fn without_a_password_nothing_runs_and_the_job_can_continue() {
    let fake = Fake {
        password: true,
        ..Fake::default()
    };
    let changes = fake.changes.clone();
    let launchd = launchd(fake);
    let mut job = plan(Action::Reload, "system/com.example.daemon").await;
    let result = launchd.perform(&mut job, false).await;
    assert_eq!(result, Err(JobError::NeedsPassword));
    assert!(changes.lock().unwrap().is_empty());
    assert_eq!(launchd.perform(&mut job, true).await, Ok(()));
    assert_eq!(changes.lock().unwrap().len(), 2);
}

/// A private copy of a fixture plist.
struct Copy {
    directory: TempDir,
    path: PathBuf,
}

impl Copy {
    fn of(name: &str) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().canonicalize().unwrap().join(name);
        fs::copy(plists().join("user-agents").join(name), &path).unwrap();
        Self { directory, path }
    }

    async fn draft(&self) -> Draft {
        let snapshot = snapshot().await;
        let id = find(&snapshot, "gui/501/com.example.hotkeys").id.clone();
        Draft::open(id, &self.path).unwrap()
    }
}

/// Stand in for the editor.
fn edit(draft: &Draft, from: &str, to: &str) {
    let text = fs::read_to_string(draft.working_copy()).unwrap();
    assert!(text.contains(from), "{text}");
    fs::write(draft.working_copy(), text.replace(from, to)).unwrap();
}

#[tokio::test]
async fn only_valid_edits_can_be_saved() {
    let copy = Copy::of("com.example.hotkeys.plist");
    let before = fs::read(&copy.path).unwrap();
    let draft = copy.draft().await;
    assert_eq!(draft.review(), Review::Unchanged);
    edit(&draft, "</dict>", "");
    let Review::Invalid(error) = draft.review() else {
        panic!("a broken plist passed");
    };
    let copy_path = draft.working_copy().display().to_string();
    assert!(!error.contains(&copy_path), "{error}");
    assert!(error.contains("line"), "no reason given: {error:?}");
    fs::write(draft.working_copy(), "<plist><dict/></plist>").unwrap();
    assert_eq!(draft.review(), Review::Invalid("no Label key".into()));
    assert_eq!(fs::read(&copy.path).unwrap(), before);
}

#[tokio::test]
async fn saving_keeps_mode_format_and_neighbours() {
    let copy = Copy::of("com.example.off.plist");
    fs::set_permissions(&copy.path, Permissions::from_mode(0o444)).unwrap();
    let draft = copy.draft().await;
    edit(&draft, "/opt/example/bin/off", "/opt/example/bin/new");
    assert_eq!(draft.review(), Review::Valid);
    assert_eq!(draft.save(false), Ok(Vec::new()));

    let saved = fs::read(&copy.path).unwrap();
    assert!(saved.starts_with(b"bplist"), "it was binary before");
    let info = launchctl_tui::launchd::plist::parse(&saved).unwrap();
    assert_eq!(info.program.as_deref(), Some("/opt/example/bin/new"));
    let mode = fs::metadata(&copy.path).unwrap().permissions().mode();
    assert_eq!(mode & 0o7777, 0o444);
    assert_eq!(fs::read_dir(copy.directory.path()).unwrap().count(), 1);
}

#[tokio::test]
async fn someone_elses_change_is_not_overwritten_silently() {
    let copy = Copy::of("com.example.hotkeys.plist");
    let draft = copy.draft().await;
    edit(&draft, "hotkeys.log", "mine.log");
    fs::write(&copy.path, "theirs").unwrap();
    assert_eq!(draft.save(false), Err(SaveError::Conflict));
    assert_eq!(fs::read(&copy.path).unwrap(), b"theirs");
    assert_eq!(draft.save(true), Ok(Vec::new()));
    let saved = fs::read_to_string(&copy.path).unwrap();
    assert!(saved.contains("mine.log"));
}

#[tokio::test]
async fn a_linked_plist_stays_a_link() {
    let mut copy = Copy::of("com.example.hotkeys.plist");
    let real = copy.path.clone();
    copy.path = copy.directory.path().join("link.plist");
    symlink(&real, &copy.path).unwrap();
    let draft = copy.draft().await;
    edit(&draft, "hotkeys.log", "new.log");
    draft.save(false).unwrap();
    assert!(fs::symlink_metadata(&copy.path).unwrap().is_symlink());
    assert!(fs::read_to_string(&real).unwrap().contains("new.log"));
}

#[tokio::test]
async fn root_owned_directories_go_through_sudo() {
    let copy = Copy::of("com.example.hotkeys.plist");
    fs::set_permissions(&copy.path, Permissions::from_mode(0o644)).unwrap();
    let draft = Arc::new(copy.draft().await);
    edit(&draft, "hotkeys.log", "new.log");
    // Stands in for /Library/LaunchDaemons: readable, but not writable.
    let directory = copy.directory.path();
    fs::set_permissions(directory, Permissions::from_mode(0o555)).unwrap();
    let fake = Fake::default();
    let changes = fake.changes.clone();
    let mut job = Job {
        title: "Save".into(),
        steps: vec![Step::Save {
            draft: draft.clone(),
            overwrite: false,
        }],
        done: 0,
    };
    let result = launchd(fake).perform(&mut job, false).await;
    fs::set_permissions(directory, Permissions::from_mode(0o755)).unwrap();
    assert_eq!(result, Ok(()));
    let changes = changes.lock().unwrap();
    let path = copy.path.display();
    assert_eq!(changes.len(), 2);
    assert!(changes[0].starts_with("sudo install -m 644 -o "));
    assert!(changes[0].ends_with(&format!(" {path}.launchctl-tui")));
    assert_eq!(
        changes[1],
        format!("sudo mv -f {path}.launchctl-tui {path}")
    );
}

#[tokio::test]
async fn nix_generated_plists_are_recognised() {
    let copy = Copy::of("com.example.hotkeys.plist");
    let text = fs::read_to_string(&copy.path).unwrap();
    fs::write(&copy.path, text.replace("/bin/sh", "/nix/store/abc/bin/sh")).unwrap();
    assert!(!copy.draft().await.is_generated());
    fs::set_permissions(&copy.path, Permissions::from_mode(0o444)).unwrap();
    assert!(copy.draft().await.is_generated());
}
