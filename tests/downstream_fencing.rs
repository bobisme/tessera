#![cfg(feature = "durable-sqlite")]

#[path = "support/fenced_provider.rs"]
mod fenced_provider;
use fenced_provider::{Outcome::*, Payments};

#[test]
fn replacement_fences_stale_requests_and_recovers_an_unacknowledged_charge() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("provider.sqlite");
    let mut old = Payments::open(&path).unwrap();
    assert_eq!(old.charge("a", 1, "bill", 25).unwrap(), Fenced);
    assert!(old.install("a", 1).unwrap());
    assert_eq!(old.charge("a", 1, "bill", 25).unwrap(), Charged(1));
    // The old worker loses its connection before journaling the receipt.
    let mut replacement = Payments::open(&path).unwrap();
    assert!(replacement.install("a", 2).unwrap());
    assert!(replacement.install("a", 2).unwrap());
    assert!(!old.install("a", 1).unwrap());
    assert_eq!(old.charge("a", 1, "extra", 10).unwrap(), Fenced);
    assert_eq!(old.charge("a", 3, "extra", 10).unwrap(), Fenced);
    assert_eq!(
        replacement.charge("a", 2, "bill", 25).unwrap(),
        Duplicate(1)
    );
    assert_eq!(replacement.charge("a", 2, "bill", 20).unwrap(), Conflict);
    drop((old, replacement));
    let mut reopened = Payments::open(&path).unwrap();
    assert_eq!(reopened.charge("a", 1, "bill", 25).unwrap(), Fenced);
    assert_eq!(reopened.charge("a", 2, "bill", 25).unwrap(), Duplicate(1));
    assert_eq!(reopened.total().unwrap(), 25);
    assert!(reopened.install("b", 1).unwrap());
    assert_eq!(reopened.charge("b", 1, "bill", 25).unwrap(), Charged(2));
    assert_eq!(reopened.total().unwrap(), 50);
}
