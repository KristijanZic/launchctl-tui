//! Compares our view with this Mac's launchd. Read-only, and ignored by
//! default: `cargo test --test live -- --ignored --nocapture`

use std::{collections::BTreeSet, process::Command, time::Instant};

use launchctl_tui::{
    cli::Cli,
    launchd::{
        backend::Launchd,
        discovery::standard_roots,
        launchctl::Launchctl,
        model::{Domain, Runtime},
    },
};

/// Loaded labels, taken from `launchctl` without using our parser.
fn labels(domain: Domain) -> BTreeSet<String> {
    let script = format!(
        "/bin/launchctl print {domain} | awk '/^\\tservices = /{{f=1;next}} /^\\t}}/{{f=0}} f' \
         | sed -E 's/^[[:space:]]*[0-9]+[[:space:]]+[^[:space:]]+[[:space:]]+//'"
    );
    let output = Command::new("/bin/sh")
        .args(["-c", &script])
        .output()
        .unwrap();
    String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect()
}

#[tokio::test]
#[ignore = "reads the real launchd"]
async fn matches_launchctl_print() {
    let uid = rustix::process::getuid().as_raw();
    let domains = Cli::default().domains(uid);
    let launchd = Launchd::new(
        Launchctl,
        domains.clone(),
        standard_roots(&std::env::home_dir().unwrap()),
    );
    for pass in ["first", "second"] {
        let start = Instant::now();
        let snapshot = launchd.snapshot().await;
        println!(
            "{pass} snapshot: {} services in {:?}, warnings {:?}",
            snapshot.services.len(),
            start.elapsed(),
            snapshot.warnings
        );
    }
    for domain in domains {
        // Jobs come and go, so only flag what is stable across our snapshot.
        let before = labels(domain);
        let snapshot = launchd.snapshot().await;
        let after = labels(domain);
        let ours: BTreeSet<String> = snapshot
            .services
            .into_iter()
            .filter(|s| s.id.domain == domain && matches!(s.runtime, Runtime::Loaded { .. }))
            .map(|s| s.id.label)
            .collect();
        println!("{domain}: launchctl {}, ours {}", after.len(), ours.len());
        assert!(!before.is_empty());
        let missing: Vec<_> = before
            .intersection(&after)
            .filter(|label| !ours.contains(*label))
            .collect();
        assert!(missing.is_empty(), "{domain} is missing {missing:?}");
        let extra: Vec<_> = ours
            .iter()
            .filter(|label| !before.contains(*label) && !after.contains(*label))
            .collect();
        assert!(extra.is_empty(), "{domain} has extra {extra:?}");
    }
}
