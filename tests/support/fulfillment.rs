//! The provider lives outside the deployment namespace. Its ledger survives
//! every worker restart and cannot read the workflow database.
#[path = "clean_cpu.rs"]
mod clean_cpu;
use crate::{native_cargo, native_inventory};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    fs,
    io::{BufRead, BufReader, Write},
    path::Path,
    process::Stdio,
};
use tessera::modules::Project;

fn deploy(app: &Path, version: u32) -> Value {
    let work = tempfile::tempdir().unwrap();
    let entry = work.path().join("fulfill.tes");
    fs::write(&entry, include_str!("../fixtures/durable/fulfill.tes")).unwrap();
    let linked = Project::load(&entry).unwrap().link().unwrap();
    let mut artifact = linked
        .scalar_plan()
        .unwrap()
        .durable_cpu_artifact("fulfill", version)
        .unwrap();
    artifact.include_workflow_events();
    artifact
        .rust
        .push_str(include_str!("../fixtures/durable/shipment_wait.rs"));
    artifact.rust.push_str("\nmod workflow_activities {\n");
    artifact
        .rust
        .push_str(include_str!("../../src/workflow_activities.rs"));
    artifact.rust.push_str("\n}\n");
    artifact
        .rust
        .push_str(include_str!("../fixtures/durable/fulfillment_driver.rs"));
    fs::write(work.path().join("report.rs"), artifact.rust).unwrap();
    let (binary, output) = native_cargo::compile(work.path(), &artifact.runtime_components)
        .unwrap()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    fs::copy(binary, app).unwrap();
    work.close().unwrap();
    let inventory = native_inventory::report(
        app,
        app,
        &artifact.runtime_components,
        None,
        Some("durable"),
    )
    .unwrap();
    serde_json::from_str(&inventory).unwrap()
}

#[derive(Default)]
struct Provider {
    keys: BTreeMap<String, String>,
    receipts: BTreeMap<String, String>,
    deliveries: Vec<(String, u32)>,
    lookup_unavailable: bool,
    lose_charge_reply: bool,
    advance_retry_clock: bool,
    reject_shipping_and_refund: bool,
    allow_operator: bool,
}

impl Provider {
    fn reply(&mut self, request: &str) -> String {
        if request == "retry clock charge" && self.advance_retry_clock {
            return "due".into();
        }
        let mut words = request.split_whitespace();
        let Some(verb @ ("dispatch" | "lookup" | "operator")) = words.next() else {
            return "continue".into();
        };
        let step = words.next().unwrap();
        assert!(matches!(step, "reserve" | "charge" | "ship" | "refund"));
        let key = words.next().unwrap();
        assert_eq!(key.len(), 64);
        assert!(key.bytes().all(|byte| byte.is_ascii_hexdigit()));
        assert!(
            self.keys
                .iter()
                .all(|(name, value)| name == step || value != key)
        );
        assert_eq!(
            self.keys.entry(step.into()).or_insert_with(|| key.into()),
            key
        );
        let result = match verb {
            "lookup" if self.lookup_unavailable && step == "charge" => "unknown".into(),
            "lookup" => self
                .receipts
                .get(key)
                .cloned()
                .unwrap_or_else(|| "absent".into()),
            "operator" => {
                assert_eq!(step, "refund");
                if self.allow_operator {
                    let receipt = self
                        .receipts
                        .entry(key.into())
                        .or_insert_with(|| "receipt-manual-refund".into());
                    format!("manual {receipt}")
                } else {
                    "pending".into()
                }
            }
            "dispatch" => {
                let attempt: u32 = words.next().unwrap().parse().unwrap();
                assert!(attempt > 0);
                assert!(
                    self.deliveries
                        .iter()
                        .all(|(name, previous)| name != step || *previous < attempt)
                );
                self.deliveries.push((step.into(), attempt));
                if self.reject_shipping_and_refund && matches!(step, "ship" | "refund") {
                    "rejected".into()
                } else {
                    let receipt = format!("receipt-{}", self.receipts.len() + 1);
                    let receipt = self.receipts.entry(key.into()).or_insert(receipt);
                    if step == "charge" && self.lose_charge_reply && attempt == 1 {
                        "timeout".into()
                    } else {
                        receipt.clone()
                    }
                }
            }
            _ => unreachable!(),
        };
        assert!(words.next().is_none());
        result
    }

    fn run(
        &mut self,
        app: &Path,
        inventory: &Value,
        store: &Path,
        cut: Option<&str>,
        end: &str,
    ) -> Vec<String> {
        let mut command = clean_cpu::command_with_storage(app, inventory, store);
        command
            .arg("--journal=/data/orders.db")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
        if end == "provisioned" {
            command.arg("--provision");
        } else if end == "after upgrade commit" {
            command.arg("--upgrade");
        }
        let mut child = command.spawn().unwrap();
        let mut input = child.stdin.take().unwrap();
        let mut history = Vec::new();
        for line in BufReader::new(child.stdout.take().unwrap()).lines() {
            let request = line.unwrap();
            let response = self.reply(&request);
            if cut == Some(&request) {
                writeln!(input, "kill").unwrap();
            } else {
                writeln!(input, "{response}").unwrap();
            }
            history.push(request);
        }
        let status = child.wait().unwrap();
        if let Some(point) = cut {
            assert_eq!(history.last().unwrap(), point);
            use std::os::unix::process::ExitStatusExt;
            assert!(
                status.signal() == Some(9) || status.code() == Some(137),
                "{status}"
            );
        } else {
            let code = match end {
                "unresolved charge" => 2,
                "failed refund" => 3,
                _ => 0,
            };
            assert_eq!(status.code(), Some(code), "{status}: {history:?}");
            assert_eq!(history.last().map(String::as_str), Some(end));
        }
        history
    }

    fn dispatch_steps(&self) -> Vec<&str> {
        self.deliveries
            .iter()
            .map(|(step, _)| step.as_str())
            .collect()
    }
}

const COMPLETE: &str = "complete ⟨result: 100⟩";
const COMPENSATED: &str = "compensated receipt-manual-refund";

#[test]
#[ignore = "requires bubblewrap, offline native Cargo and bundled SQLite"]
fn fulfillment_clean_cpu_namespace() {
    let deploy_dir = tempfile::tempdir().unwrap();
    let app = deploy_dir.path().join("worker");
    let inventory = deploy(&app, 1);
    let mut reference = Provider::default();
    let path = tempfile::tempdir().unwrap();
    reference.run(&app, &inventory, path.path(), None, "provisioned");
    let boundaries = reference.run(&app, &inventory, path.path(), None, COMPLETE);
    assert_eq!(reference.dispatch_steps(), ["reserve", "charge", "ship"]);
    for point in [
        "before checkpoint",
        "after checkpoint",
        "before wake",
        "after wake",
        "after duplicate",
    ] {
        assert!(boundaries.iter().any(|s| s == point));
    }
    let next = deploy_dir.path().join("worker-v2");
    let upgraded = deploy(&next, 2);
    for point in ["before upgrade commit", "after upgrade commit"] {
        let dir = tempfile::tempdir().unwrap();
        let store = dir.path();
        let mut peer = Provider::default();
        peer.run(&app, &inventory, store, None, "provisioned");
        peer.run(
            &app,
            &inventory,
            store,
            Some("after activity charge reply/1"),
            COMPLETE,
        );
        let descriptor = clean_cpu::command_with_storage(&app, &inventory, store)
            .args(["--journal=/data/orders.db", "--descriptor"])
            .output()
            .unwrap();
        assert!(descriptor.status.success());
        fs::write(store.join("source.json"), descriptor.stdout).unwrap();
        let denied = |binary: &Path, inv: &Value| {
            let out = clean_cpu::command_with_storage(binary, inv, store)
                .arg("--journal=/data/orders.db")
                .output()
                .unwrap();
            assert_eq!(out.status.code(), Some(1), "{out:?}");
            assert!(out.stdout.is_empty());
        };
        denied(&next, &upgraded);
        peer.run(&next, &upgraded, store, Some(point), "after upgrade commit");
        if point == "before upgrade commit" {
            denied(&next, &upgraded);
            peer.run(&next, &upgraded, store, None, "after upgrade commit");
        }
        denied(&app, &inventory);
        peer.run(&next, &upgraded, store, None, COMPLETE);
        assert_eq!(peer.deliveries, reference.deliveries);
        assert_eq!(peer.receipts, reference.receipts);
    }
    assert_eq!(
        boundaries
            .iter()
            .filter(|point| point.contains(" activity "))
            .count(),
        18
    );
    for point in &boundaries {
        let store = tempfile::tempdir().unwrap();
        let mut peer = Provider::default();
        peer.run(&app, &inventory, store.path(), None, "provisioned");
        peer.run(&app, &inventory, store.path(), Some(point), COMPLETE);
        peer.run(&app, &inventory, store.path(), None, COMPLETE);
        assert_eq!(peer.receipts, reference.receipts, "{point}");
        assert_eq!(peer.dispatch_steps(), reference.dispatch_steps(), "{point}");
        let deliveries = peer.deliveries.clone();
        assert_eq!(
            peer.run(&app, &inventory, store.path(), None, COMPLETE),
            [COMPLETE]
        );
        assert_eq!(peer.deliveries, deliveries);
    }
    // Confirm absence after a committed attempt that had not yet dispatched.
    // Kill on either side of reconciliation and on either side of attempt 2.
    for point in [
        "before activity charge reconcile/2",
        "after activity charge reconcile/2",
        "before activity charge begin/2",
        "after activity charge begin/2",
    ] {
        let store = tempfile::tempdir().unwrap();
        let mut peer = Provider::default();
        peer.run(&app, &inventory, store.path(), None, "provisioned");
        peer.run(
            &app,
            &inventory,
            store.path(),
            Some("after activity charge begin/1"),
            COMPLETE,
        );
        peer.run(&app, &inventory, store.path(), Some(point), COMPLETE);
        peer.run(&app, &inventory, store.path(), None, COMPLETE);
        assert_eq!(peer.receipts, reference.receipts, "{point}");
        assert_eq!(peer.dispatch_steps(), reference.dispatch_steps(), "{point}");
        assert!(peer.deliveries.contains(&(
            "charge".into(),
            if point == "after activity charge begin/2" {
                3
            } else {
                2
            }
        )));
    }
    // The provider applies the charge, but the first reply only reports a
    // timeout. Its lookup remains unavailable across two worker lifetimes.
    for (point, revision) in [
        ("before activity charge reply/1", 2),
        ("after activity charge reply/1", 3),
    ] {
        let store = tempfile::tempdir().unwrap();
        let mut peer = Provider {
            lookup_unavailable: true,
            lose_charge_reply: true,
            ..Provider::default()
        };
        peer.run(&app, &inventory, store.path(), None, "provisioned");
        peer.run(
            &app,
            &inventory,
            store.path(),
            Some(point),
            "unresolved charge",
        );
        let history = peer.run(&app, &inventory, store.path(), None, "unresolved charge");
        assert!(history.contains(&format!("after activity charge reconcile/{revision}")));
        peer.lookup_unavailable = false;
        peer.run(&app, &inventory, store.path(), None, COMPLETE);
        assert_eq!(peer.deliveries, reference.deliveries);
        assert_eq!(peer.receipts, reference.receipts);
    }
    for point in [
        "before activity charge reconcile/3",
        "after activity charge reconcile/3",
        "before activity charge reconcile/5",
        "after activity charge reconcile/5",
        &format!("lookup charge {}", reference.keys["charge"]),
    ] {
        let store = tempfile::tempdir().unwrap();
        let mut peer = Provider {
            lookup_unavailable: true,
            lose_charge_reply: true,
            ..Provider::default()
        };
        peer.run(&app, &inventory, store.path(), None, "provisioned");
        let cut = point.ends_with("/3").then_some(point);
        peer.run(&app, &inventory, store.path(), cut, "unresolved charge");
        for _ in 0..if cut.is_some() { 2 } else { 1 } {
            peer.run(&app, &inventory, store.path(), None, "unresolved charge");
            assert_eq!(peer.dispatch_steps(), ["reserve", "charge"]);
        }
        peer.lookup_unavailable = false;
        if cut.is_none() {
            peer.run(&app, &inventory, store.path(), Some(point), COMPLETE);
        }
        peer.run(&app, &inventory, store.path(), None, COMPLETE);
        assert_eq!(peer.receipts, reference.receipts, "{point}");
        assert_eq!(peer.deliveries, reference.deliveries, "{point}");
    }

    // A provider that deduplicates the original key can safely receive a
    // second delivery even when it cannot answer a lookup. The independent
    // ledger observes two calls and exactly one charge.
    for point in [
        "before activity charge reply/2",
        "after activity charge reply/2",
    ] {
        let store = tempfile::tempdir().unwrap();
        let mut peer = Provider {
            lookup_unavailable: true,
            lose_charge_reply: true,
            advance_retry_clock: true,
            ..Provider::default()
        };
        peer.run(&app, &inventory, store.path(), None, "provisioned");
        peer.run(&app, &inventory, store.path(), Some(point), COMPLETE);
        peer.lookup_unavailable = false;
        peer.run(&app, &inventory, store.path(), None, COMPLETE);
        assert_eq!(
            peer.dispatch_steps(),
            ["reserve", "charge", "charge", "ship"]
        );
        assert_eq!(peer.receipts, reference.receipts, "{point}");
    }

    for point in [
        "before activity refund intent",
        "after activity refund intent",
        "before activity refund begin/1",
        "after activity refund begin/1",
        "before activity refund reply/1",
        "after activity refund reply/1",
        "before activity refund operator",
        "after activity refund operator",
    ] {
        let store = tempfile::tempdir().unwrap();
        let mut peer = Provider {
            reject_shipping_and_refund: true,
            ..Provider::default()
        };
        peer.run(&app, &inventory, store.path(), None, "provisioned");
        if !point.ends_with(" operator") {
            peer.run(&app, &inventory, store.path(), Some(point), "failed refund");
        }
        peer.run(&app, &inventory, store.path(), None, "failed refund");
        let before = peer.deliveries.clone();
        // A rejected refund does not automatically send again.
        peer.run(&app, &inventory, store.path(), None, "failed refund");
        assert_eq!(peer.deliveries, before);
        assert_eq!(
            peer.receipts,
            reference
                .receipts
                .iter()
                .filter(|(key, _)| *key != &reference.keys["ship"])
                .map(|(key, receipt)| (key.clone(), receipt.clone()))
                .collect()
        );
        peer.allow_operator = true;
        if point.ends_with(" operator") {
            peer.run(&app, &inventory, store.path(), Some(point), COMPENSATED);
        }
        peer.run(&app, &inventory, store.path(), None, COMPENSATED);
        assert_eq!(peer.receipts[&peer.keys["refund"]], "receipt-manual-refund");
        assert_eq!(peer.deliveries, before);
        assert_eq!(
            peer.run(&app, &inventory, store.path(), None, COMPENSATED),
            [COMPENSATED]
        );
    }

    // Restart and reprovision both refuse a missing member of a previously
    // provisioned deployment, including when the frame store is the one lost.
    for missing in ["orders.db", "orders.activities.db", "orders.waits"] {
        let store = tempfile::tempdir().unwrap();
        let mut peer = Provider::default();
        peer.run(&app, &inventory, store.path(), None, "provisioned");
        peer.run(&app, &inventory, store.path(), None, COMPLETE);
        let missing = store.path().join(missing);
        fs::remove_file(&missing).unwrap();
        for flags in [&[][..], &["--provision"][..]] {
            let output = clean_cpu::command_with_storage(&app, &inventory, store.path())
                .arg("--journal=/data/orders.db")
                .args(flags)
                .output()
                .unwrap();
            assert_eq!(output.status.code(), Some(1));
            assert!(output.stdout.is_empty());
            assert!(!missing.exists());
        }
    }
}
