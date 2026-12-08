//! The list of this launch's transfers: the stamps on every progress, what is kept, and the percent beside the icon.

use std::sync::{Arc, Mutex};

use rckeep_lib::transfer_list::TransferList;
use rckeep_lib::transfers::{Step, TransferKind, TransferProgress};

const GB: u64 = 1_000_000_000;

/// A progress of an upload in `step`, its bar at `percent`, of an item of `size` bytes.
fn event(id: &str, step: Step, percent: u8, size: u64) -> TransferProgress {
    TransferProgress {
        id: id.into(),
        kind: TransferKind::Upload,
        name: "x".into(),
        step,
        bytes: 0,
        total_bytes: 0,
        percent,
        measured: true,
        cancelling: false,
        size,
        eta_seconds: None,
        error: None,
        saved_to: None,
        seq: 0,
        finished_at: None,
    }
}

/// Runs `events` through a list and returns it with the titles it showed, in order.
fn observed(events: &[TransferProgress]) -> (TransferList, Vec<Option<String>>) {
    let titles: Arc<Mutex<Vec<Option<String>>>> = Arc::default();
    let sink = titles.clone();
    let list = TransferList::new(move |title| sink.lock().unwrap().push(title));
    for progress in events {
        list.observe(&mut progress.clone());
    }
    let shown = titles.lock().unwrap().clone();
    (list, shown)
}

/// The last title the list showed after `events`.
fn title_after(events: &[TransferProgress]) -> Option<String> {
    observed(events).1.pop().flatten()
}

#[test]
fn every_progress_is_stamped_with_a_rising_seq_and_an_end_with_one_time() {
    let list = TransferList::new(|_| {});
    let mut first = event("a", Step::Uploading, 1, 10);
    let mut second = event("b", Step::Queued, 0, 0);
    let mut done = event("a", Step::Done, 10, 10);
    let mut done_again = event("a", Step::Done, 10, 10);
    for progress in [&mut first, &mut second, &mut done] {
        list.observe(progress);
    }
    assert_eq!((first.seq, second.seq, done.seq), (1, 2, 3));
    assert_eq!((first.finished_at, second.finished_at), (None, None));
    let stamped = done.finished_at.expect("an ended transfer is stamped");
    assert!(stamped > 1_700_000_000, "seconds since the Unix epoch");

    list.observe(&mut done_again);
    assert_eq!(done_again.seq, 4);
    assert_eq!(
        done_again.finished_at,
        Some(stamped),
        "the first stamp stays"
    );
}

#[test]
fn the_snapshot_holds_running_and_finished_transfers_in_the_order_they_appeared() {
    let (list, _) = observed(&[
        event("a", Step::Uploading, 5, 10),
        event("b", Step::Queued, 0, 0),
        event("c", Step::Failed, 0, 10),
        event("a", Step::Uploading, 7, 10),
    ]);
    let snapshot = list.snapshot();
    let seen: Vec<(&str, Step, u64)> = snapshot
        .iter()
        .map(|progress| (progress.id.as_str(), progress.step, progress.seq))
        .collect();
    assert_eq!(
        seen,
        [
            ("a", Step::Uploading, 4),
            ("b", Step::Queued, 2),
            ("c", Step::Failed, 3)
        ],
        "the last progress of each, first appearance first"
    );
}

#[test]
fn clearing_removes_the_finished_ones_and_names_the_seq_they_are_at_or_below() {
    let (list, _) = observed(&[
        event("a", Step::Uploading, 5, 10),
        event("b", Step::Done, 10, 10),
        event("c", Step::Cancelled, 0, 10),
    ]);
    assert_eq!(list.clear_finished(), 3);
    let kept: Vec<String> = list.snapshot().into_iter().map(|p| p.id).collect();
    assert_eq!(kept, ["a"]);
}

#[test]
fn only_the_twenty_most_recently_finished_are_kept() {
    let list = TransferList::new(|_| {});
    list.observe(&mut event("running", Step::Uploading, 1, 10));
    for number in 0..25 {
        list.observe(&mut event(&format!("t{number}"), Step::Done, 10, 10));
    }
    let ids: Vec<String> = list.snapshot().into_iter().map(|p| p.id).collect();
    assert_eq!(ids.len(), 21);
    assert_eq!(ids[0], "running", "an unfinished one is never dropped");
    assert_eq!(ids[1], "t5");
    assert_eq!(ids[20], "t24");
}

#[test]
fn the_title_weighs_the_bar_of_every_running_transfer_by_its_size() {
    let title = title_after(&[
        event("up", Step::Uploading, 50, 40 * GB),
        event("down", Step::Downloading, 25, 10 * GB),
    ]);
    assert_eq!(title.as_deref(), Some("45%"));
}

#[test]
fn a_waiting_transfer_adds_nothing() {
    let title = title_after(&[
        event("up", Step::Uploading, 50, 40 * GB),
        event("waiting", Step::Queued, 0, 0),
    ]);
    assert_eq!(title.as_deref(), Some("50%"));
}

#[test]
fn an_upload_being_prepared_shows_its_bar_and_not_nothing() {
    // Half of the file read, which is half of the first of its four passes.
    let title = title_after(&[event("up", Step::Preparing, 12, 40 * GB)]);
    assert_eq!(title.as_deref(), Some("12%"));
}

#[test]
fn the_title_is_floored_and_an_empty_item_still_counts() {
    assert_eq!(
        title_after(&[
            event("a", Step::Uploading, 33, 1),
            event("b", Step::Uploading, 34, 2)
        ])
        .as_deref(),
        Some("33%")
    );
    assert_eq!(
        title_after(&[event("a", Step::Verifying, 80, 0)]).as_deref(),
        Some("80%")
    );
}

#[test]
fn the_title_changes_only_when_it_differs_and_clears_when_the_last_one_ends() {
    let (_, shown) = observed(&[
        event("a", Step::Queued, 0, 0),
        event("a", Step::Uploading, 25, 100),
        event("a", Step::Uploading, 25, 100),
        event("b", Step::Queued, 0, 0),
        event("a", Step::Verifying, 99, 100),
        event("a", Step::Done, 100, 100),
        event("b", Step::Verifying, 60, 50),
        event("b", Step::Failed, 60, 50),
        event("b", Step::Failed, 60, 50),
    ]);
    let shown: Vec<Option<&str>> = shown.iter().map(|title| title.as_deref()).collect();
    assert_eq!(
        shown,
        [Some("25%"), Some("99%"), None, Some("60%"), None],
        "a title is shown only when it changes, and cleared once nothing is running"
    );
}
