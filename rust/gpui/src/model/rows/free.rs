//! Frees replaced rows on a background thread. A namespace switch or watch
//! rebuild drops the previous snapshot on the UI thread, and freeing every
//! string of 10k rows there stalls that frame for milliseconds.

use super::PreparedRows;
use kubecove_lib::models::ResourceSummary;
use std::sync::{
    OnceLock,
    mpsc::{Receiver, RecvTimeoutError, Sender},
};
use std::time::Duration;

/// How long no rows are replaced before the freed memory goes back to the system.
const QUIET_PERIOD: Duration = Duration::from_secs(2);

impl Drop for PreparedRows {
    fn drop(&mut self) {
        free_later(std::mem::take(&mut self.rows));
    }
}

/// Sends `rows` to the freeing thread. When that thread cannot start, or has
/// stopped, `rows` is freed here.
pub(crate) fn free_later(rows: Vec<ResourceSummary>) {
    if !rows.is_empty() {
        send_to_free(rows);
    }
}

/// Returns freed memory to the system after the next quiet period. A page read
/// frees its responses without replacing any rows, so nothing else would.
pub(crate) fn release_later() {
    send_to_free(Vec::new());
}

fn send_to_free(rows: Vec<ResourceSummary>) {
    static FREE: OnceLock<Option<Sender<Vec<ResourceSummary>>>> = OnceLock::new();

    let sender = FREE.get_or_init(|| {
        let (sender, receiver) = std::sync::mpsc::channel::<Vec<ResourceSummary>>();
        std::thread::Builder::new()
            .name("kubecove-rows-free".into())
            .spawn(move || free_all(&receiver))
            .ok()?;
        Some(sender)
    });
    if let Some(sender) = sender {
        // A failed send hands `rows` back inside the error, which drops here.
        let _ = sender.send(rows);
    }
}

/// Frees each snapshot as it arrives. glibc keeps the pages, so once the
/// replacements pause they are returned. The trim holds allocator locks for up
/// to 5 ms, so it never runs between two updates of a burst.
fn free_all(receiver: &Receiver<Vec<ResourceSummary>>) {
    while let Ok(rows) = receiver.recv() {
        drop(rows);

        match free_rest_of_burst(receiver) {
            RecvTimeoutError::Timeout => kubecove_lib::commands::release_freed_heap(),
            RecvTimeoutError::Disconnected => return,
        }
    }
}

/// Returns why no more snapshots arrived.
fn free_rest_of_burst(receiver: &Receiver<Vec<ResourceSummary>>) -> RecvTimeoutError {
    loop {
        match receiver.recv_timeout(QUIET_PERIOD) {
            Ok(rows) => drop(rows),
            Err(reason) => return reason,
        }
    }
}
