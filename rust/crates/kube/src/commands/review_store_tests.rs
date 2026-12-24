use super::*;
use std::sync::{Arc, Barrier};

#[derive(Debug)]
struct Reviewed;

impl ReviewedOperation for Reviewed {
    const LABEL: &'static str = "test operation";
}

type Store = ReviewStore<Reviewed>;

#[test]
fn a_new_preview_supersedes_the_previous_review_even_if_it_finishes_first() {
    let store = Store::default();
    let first = store.begin().unwrap();
    let second = store.begin().unwrap();
    assert!(store.complete(&first, Reviewed).is_err());
    store.complete(&second, Reviewed).unwrap();
    assert!(store.consume(&first).is_err());
    assert!(!store.was_consumed(&second));
    assert!(store.consume(&second).is_ok());
    assert!(store.was_consumed(&second));
    assert!(!store.was_consumed(&first));
}

#[test]
fn a_review_is_isolated_to_its_store() {
    let owner = Store::default();
    let other = Store::default();
    let id = owner.begin().unwrap();
    owner.complete(&id, Reviewed).unwrap();
    assert!(other.consume(&id).is_err());
    assert!(owner.consume(&id).is_ok());
}

#[tokio::test(start_paused = true)]
async fn slow_preview_does_not_extend_the_review_window() {
    let store = Store::default();
    let id = store.begin().unwrap();
    tokio::time::advance(std::time::Duration::from_mins(5)).await;
    assert_eq!(
        store.complete(&id, Reviewed).unwrap_err().kind,
        AppErrorKind::ConfirmationRequired
    );
    assert!(store.consume(&id).is_err());
}

#[test]
fn closing_drops_ready_reviews_and_rejects_late_previews() {
    for ready in [true, false] {
        let store = Store::default();
        let id = store.begin().unwrap();
        if ready {
            store.complete(&id, Reviewed).unwrap();
        }
        store.close();
        assert!(store.complete(&id, Reviewed).is_err());
        assert!(store.consume(&id).is_err());
        assert!(store.begin().is_err());
    }
}

#[test]
fn concurrent_execution_consumes_a_review_exactly_once() {
    let store = Arc::new(Store::default());
    let id = store.begin().unwrap();
    store.complete(&id, Reviewed).unwrap();
    let barrier = Arc::new(Barrier::new(3));
    let handles = (0..2)
        .map(|_| {
            let store = Arc::clone(&store);
            let barrier = Arc::clone(&barrier);
            let id = id.clone();
            std::thread::spawn(move || {
                barrier.wait();
                store.consume(&id).is_ok()
            })
        })
        .collect::<Vec<_>>();
    barrier.wait();
    assert_eq!(
        handles
            .into_iter()
            .map(|handle| handle.join().unwrap())
            .filter(|executed| *executed)
            .count(),
        1
    );
}
