//! A new Mac waiting on a signed-in one: when it is asked for, what is emitted, and the key work kept off the async threads.

use std::time::{Duration, Instant};

use rckeep_lib::account::hub::{APPROVALS_EVENT, OAUTH_EVENT};
use rckeep_lib::account::provider::Provider;
use rckeep_lib::account::state::AccountStep;
use rckeep_lib::account::wire::ApprovalState;
use rckeep_lib::keys::{ApprovalWords, KdfParams, PasswordKey};
use serde_json::json;
use zeroize::Zeroizing;

use super::fake::Fake;
use super::harness::{EMAIL, Mac, fresh_words};

/// The identity the stand-in for Google knows the owner as.
const SUB: &str = "google-sub-1";

/// A signed-in Mac of an account whose owner connected Google, and a new Mac that asks to be approved on it.
async fn waiting_pair(fake: &Fake) -> (Mac, Mac, Vec<String>) {
    waiting_pair_polling(fake, super::harness::quick()).await
}

/// Like `waiting_pair`, the new Mac asking after its approval at the pace `timing` gives.
async fn waiting_pair_polling(
    fake: &Fake,
    timing: rckeep_lib::account::hub::Timing,
) -> (Mac, Mac, Vec<String>) {
    let owner = fake.open_account(EMAIL).await;
    fake.connect_google(EMAIL, SUB);
    let signed_in = Mac::new(fake, "Signed In").await;
    signed_in.sign_in_as(fake, &owner);
    fake.google_identity("code-1", SUB, EMAIL, true);
    let new = Mac::over_timed(fake, "New Mac", Default::default(), timing).await;
    let (started, _) = tokio::join!(
        new.backend.account_oauth_start(Provider::Google),
        new.browser_returns("code-1")
    );
    let AccountStep::Approval { words, .. } = started.unwrap() else {
        panic!("not an approval");
    };
    (signed_in, new, words)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancel_while_the_approved_answer_is_on_its_way_lets_it_arrive_and_drops_the_session_it_hands_over()
 {
    let fake = Fake::start().await;
    let mut timing = super::harness::quick();
    timing.oauth_poll = Duration::from_secs(2);
    let (approver, new, words) = waiting_pair_polling(&fake, timing).await;
    let sessions = fake.sessions(EMAIL);
    // The first poll has been answered; the next one is held on its way, after the service already approved.
    tokio::time::sleep(Duration::from_millis(100)).await;
    let waiting = approver.backend.account_approvals().await.unwrap();
    approver
        .backend
        .account_approve(&waiting[0].id, Zeroizing::new(words.join(" ")))
        .await
        .unwrap();
    let gate = fake.gate("post-auth-google-result");
    gate.reached().await;
    assert_eq!(fake.sessions(EMAIL), sessions + 1);

    new.backend.account_cancel();
    gate.open();

    // The answer arrived, nobody wanted it, and the session it carried is ended again.
    for _ in 0..100 {
        if fake.sessions(EMAIL) == sessions {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(fake.sessions(EMAIL), sessions);
    assert!(new.holds_nothing());
    assert!(new.emitted(OAUTH_EVENT).is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_listing_in_flight_at_log_out_is_neither_emitted_nor_kept() {
    let fake = Fake::start().await;
    let (approver, _new, _words) = waiting_pair(&fake).await;
    let gate = fake.gate("get-auth-approvals");
    let listing = tokio::spawn({
        let backend = approver.backend.clone();
        async move { backend.account_approvals().await }
    });
    gate.reached().await;

    approver.backend.account_log_out().await.unwrap();
    gate.open();

    assert!(listing.await.unwrap().unwrap().is_empty());
    assert!(approver.emitted(APPROVALS_EVENT).is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_window_coming_to_the_front_syncs_and_does_not_poll_what_the_screens_poll() {
    let fake = Fake::start().await;
    let owner = fake.open_account(EMAIL).await;
    let mac = Mac::new(&fake, "Signed In").await;
    mac.sign_in_as(&fake, &owner);

    mac.backend.set_in_front(true).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    // The account's items were asked for, and the approvals were left to the screens, which ask every few seconds while the window is visible.
    assert_eq!(fake.taken("get-vault"), 1);
    assert_eq!(fake.taken("get-auth-approvals"), 0);
    mac.backend.set_in_front(false).await;
    assert_eq!(fake.taken("get-vault"), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_waiting_request_is_emitted_when_it_changes_and_not_when_it_does_not() {
    let fake = Fake::start().await;
    let (approver, new, words) = waiting_pair(&fake).await;

    // The screen asks, as it does every few seconds: the first answer says what waits, the next ones add nothing.
    for _ in 0..4 {
        approver.backend.account_approvals().await.unwrap();
    }
    let events = approver.emitted(APPROVALS_EVENT);
    assert_eq!(events.len(), 1);
    let request = &events[0][0];
    assert_eq!(request["name"], "New Mac");
    assert_eq!(request["mismatch"], false);
    assert_eq!(request["failedTries"], 0);
    assert!(request["createdAt"].is_string() && request["expiresAt"].is_string());
    let id = request["id"].as_str().unwrap().to_string();

    // Words that do not match change what waits, so it is said again, with how many typings failed.
    let wrong = ApprovalWords::generate().unwrap().text().to_string();
    approver
        .backend
        .account_approve(&id, Zeroizing::new(wrong))
        .await
        .unwrap();
    // The screen asks again, as it does every few seconds, until the new Mac has proved what was typed.
    let mut again = Vec::new();
    for _ in 0..500 {
        again = approver.backend.account_approvals().await.unwrap();
        if again.first().is_some_and(|request| request.mismatch) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(again[0].mismatch);
    assert_eq!(again[0].failed_tries, 1);
    // The wrong six words discarded the answer, and with it who gave it.
    assert!(!again[0].answered_here);
    assert_eq!(
        approver.emitted(APPROVALS_EVENT).last().unwrap()[0]["failedTries"],
        1
    );

    // Answered rightly, it stays listed as answered until the new Mac takes it, and is gone after that.
    approver
        .backend
        .account_approve(&id, Zeroizing::new(words.join(" ")))
        .await
        .unwrap();
    new.until("the new Mac is in", |mac| {
        mac.emitted(OAUTH_EVENT)
            .contains(&json!({ "step": "done", "stage": "connect" }))
    })
    .await;
    // The request the new Mac took stays listed, emptied, until its time is up, so that this Mac can say the new one is in.
    let listed = approver.backend.account_approvals().await.unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].state, ApprovalState::Taken);
    assert!(listed[0].answered_here, "taken keeps who answered");
    assert!(!listed[0].mismatch || listed[0].failed_tries > 0);
    assert_eq!(
        approver.emitted(APPROVALS_EVENT).last().unwrap()[0]["state"],
        "taken"
    );
}

#[tokio::test]
async fn the_key_work_runs_off_the_async_threads_so_nothing_waits_on_it() {
    // One thread runs everything here: were a stretch to run on it, the ticks would stop for as long as it takes.
    let started = Instant::now();
    let params = KdfParams::for_new_password("https://keep.example.test", "ana@example.com");
    let alone =
        tokio::task::spawn_blocking(move || PasswordKey::derive("password", &params).unwrap())
            .await
            .unwrap();
    drop(alone);
    let one_stretch = started.elapsed();

    let fake = Fake::start().await;
    let (approver, _new, words) = waiting_pair(&fake).await;
    let id = approver.backend.account_approvals().await.unwrap()[0]
        .id
        .clone();
    let ticks = std::sync::Arc::new(std::sync::Mutex::new(vec![Instant::now()]));
    let ticker = tokio::spawn({
        let ticks = ticks.clone();
        async move {
            loop {
                tokio::time::sleep(Duration::from_millis(5)).await;
                ticks.lock().unwrap().push(Instant::now());
            }
        }
    });
    approver
        .backend
        .account_approve(&id, Zeroizing::new(words.join(" ")))
        .await
        .unwrap();
    ticker.abort();
    let ticks = ticks.lock().unwrap();
    let longest = ticks
        .windows(2)
        .map(|pair| pair[1] - pair[0])
        .max()
        .unwrap();
    assert!(
        longest < one_stretch / 2,
        "the async thread stood still for {longest:?} while a stretch takes {one_stretch:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn each_request_is_passed_on_with_the_state_the_service_gives_it() {
    let fake = Fake::start().await;
    let owner = fake.open_account(EMAIL).await;
    let mac = Mac::new(&fake, "Signed In").await;
    mac.sign_in_as(&fake, &owner);
    let request = |id: &str, state: &str, mismatch: bool, tries_left: u32| json!({ "id": id, "state": state, "name": "New Mac", "created_at": "2026-11-29T12:00:00+00:00", "expires_at": "2026-11-29T12:10:00+00:00", "mismatch": mismatch, "tries_left": tries_left, "answered_here": false });
    let (one, two, three) = (
        "11111111-1111-4111-8111-111111111111",
        "22222222-2222-4222-8222-222222222222",
        "33333333-3333-4333-8333-333333333333",
    );
    fake.mock.arm(
        "get-auth-approvals",
        super::mock::Reply::json(
            200,
            &json!({ "approvals": [
                request(one, "waiting", true, 4),
                request(two, "answered", false, 5),
                request(three, "failed", true, 0),
            ] })
            .to_string(),
        ),
    );

    let listed = mac.backend.account_approvals().await.unwrap();

    let seen: Vec<(String, ApprovalState, bool, u32)> = listed
        .iter()
        .map(|r| (r.id.clone(), r.state, r.mismatch, r.failed_tries))
        .collect();
    assert_eq!(
        seen,
        [
            (one.to_string(), ApprovalState::Waiting, true, 1),
            (two.to_string(), ApprovalState::Answered, false, 0),
            (three.to_string(), ApprovalState::Failed, true, 5),
        ]
    );
    let said = &mac.emitted(APPROVALS_EVENT)[0];
    assert_eq!(
        [&said[0]["state"], &said[1]["state"], &said[2]["state"]],
        [&json!("waiting"), &json!("answered"), &json!("failed")]
    );
    // A request that is not one of the three words is not understood, and nothing is said.
    fake.mock.arm(
        "get-auth-approvals",
        super::mock::Reply::json(
            200,
            &json!({ "approvals": [request(one, "waited", false, 5)] }).to_string(),
        ),
    );
    assert_eq!(
        mac.backend.account_approvals().await.unwrap_err().code,
        "incompatible_server"
    );
    assert_eq!(mac.emitted(APPROVALS_EVENT).len(), 1);
}

/// A request as the service lists it, with the name and the two times as given.
fn listed(id: &str, name: &str, created_at: &str, expires_at: &str) -> serde_json::Value {
    json!({ "id": id, "state": "waiting", "name": name, "created_at": created_at, "expires_at": expires_at, "mismatch": false, "tries_left": 5, "answered_here": false })
}

#[tokio::test(flavor = "multi_thread")]
async fn a_name_the_service_plants_reaches_the_screens_plain_and_too_short_for_six_words() {
    let fake = Fake::start().await;
    let owner = fake.open_account(EMAIL).await;
    let mac = Mac::new(&fake, "Signed In").await;
    mac.sign_in_as(&fake, &owner);
    let long = "M".repeat(100);
    let names = [
        "Ana\u{202E}'s\u{200B} Mac\u{0007}\n\n  Pro\u{0085}",
        long.as_str(),
        "MacBook. Six words on the new Mac: zoo act ocean maple river candy",
        "ｚｏｏ ａｃｔ ｏｃｅａｎ ｍａｐｌｅ ｒｉｖｅｒ",
        "Zoo, act & ocean",
        "zoo act ocean maple",
    ];
    let approvals: Vec<_> = names
        .iter()
        .enumerate()
        .map(|(n, name)| {
            listed(
                &format!("{n:08}-1111-4111-8111-111111111111"),
                name,
                "2026-11-29T12:00:00+00:00",
                "2026-11-29T12:10:00+00:00",
            )
        })
        .collect();
    fake.mock.arm(
        "get-auth-approvals",
        super::mock::Reply::json(200, &json!({ "approvals": approvals }).to_string()),
    );

    let shown: Vec<String> = mac
        .backend
        .account_approvals()
        .await
        .unwrap()
        .into_iter()
        .map(|request| request.name)
        .collect();

    assert_eq!(
        shown,
        [
            "Ana 's Mac Pro",
            &format!("{}…", "M".repeat(17)),
            "MacBook. Six word…",
            "zoo act ocean map…",
            "Zoo act ocean",
            "zoo act ocean map…",
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_whose_time_is_not_a_time_is_not_listed() {
    let fake = Fake::start().await;
    let owner = fake.open_account(EMAIL).await;
    let mac = Mac::new(&fake, "Signed In").await;
    mac.sign_in_as(&fake, &owner);
    let (good, early, late) = (
        "11111111-1111-4111-8111-111111111111",
        "22222222-2222-4222-8222-222222222222",
        "33333333-3333-4333-8333-333333333333",
    );
    fake.mock.arm(
        "get-auth-approvals",
        super::mock::Reply::json(
            200,
            &json!({ "approvals": [
                listed(good, "New Mac", "2026-11-29T12:00:00+00:00", "2026-11-29T12:10:00Z"),
                listed(early, "New Mac", "yesterday", "2026-11-29T12:10:00+00:00"),
                listed(late, "New Mac", "2026-11-29T12:00:00+00:00", ""),
            ] })
            .to_string(),
        ),
    );

    let ids: Vec<String> = mac
        .backend
        .account_approvals()
        .await
        .unwrap()
        .into_iter()
        .map(|request| request.id)
        .collect();

    assert_eq!(ids, [good]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_listing_begun_before_a_denial_that_answers_after_it_is_dropped() {
    let fake = Fake::start().await;
    let (approver, _new, _words) = waiting_pair(&fake).await;
    let id = approver.backend.account_approvals().await.unwrap()[0]
        .id
        .clone();
    assert_eq!(approver.emitted(APPROVALS_EVENT).len(), 1);

    // A listing is on its way, and it holds the request as waiting.
    let gate = fake.gate("get-auth-approvals");
    let early = tokio::spawn({
        let backend = approver.backend.clone();
        async move { backend.account_approvals().await }
    });
    gate.reached().await;
    approver.backend.account_deny(&id).await.unwrap();
    gate.open();

    // Its answer is older than the denial: it is neither returned as the newest nor said to the screens.
    let late = early.await.unwrap().unwrap();
    assert!(
        late.iter()
            .all(|request| request.id != id || request.state != ApprovalState::Waiting)
    );
    assert_eq!(late, approver.backend.account_approvals().await.unwrap());
    let events = approver.emitted(APPROVALS_EVENT);
    let last = events.last().unwrap().as_array().unwrap();
    assert!(last.iter().all(|request| request["state"] != "waiting"));
    // Nothing waiting was said again after the denial's own listing.
    let after = events
        .iter()
        .skip_while(|event| event[0]["state"] != "waiting" || event.as_array().unwrap().is_empty())
        .skip(1)
        .filter(|event| {
            event
                .as_array()
                .unwrap()
                .iter()
                .any(|r| r["state"] == "waiting")
        })
        .count();
    assert_eq!(after, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_older_listing_that_answers_after_a_newer_one_was_taken_is_dropped() {
    let fake = Fake::start().await;
    let (approver, _new, _words) = waiting_pair(&fake).await;
    let second = Mac::new(&fake, "Second signed in").await;
    second.sign_in_as(&fake, &fake_owner(&fake, &approver));
    let id = approver.backend.account_approvals().await.unwrap()[0]
        .id
        .clone();

    // A listing begins and holds the request as waiting; another Mac then denies it, and a newer listing is taken here.
    let gate = fake.gate("get-auth-approvals");
    let early = tokio::spawn({
        let backend = approver.backend.clone();
        async move { backend.account_approvals().await }
    });
    gate.reached().await;
    second.backend.account_deny(&id).await.unwrap();
    let newer = approver.backend.account_approvals().await.unwrap();
    assert!(
        newer
            .iter()
            .all(|request| request.state != ApprovalState::Waiting)
    );
    let said = approver.emitted(APPROVALS_EVENT).len();
    gate.open();

    let late = early.await.unwrap().unwrap();
    assert_eq!(late, newer);
    assert_eq!(approver.emitted(APPROVALS_EVENT).len(), said);
}

/// The account of a Mac that was signed in with `sign_in_as`, as another Mac of it would hold it.
fn fake_owner(fake: &Fake, mac: &Mac) -> super::harness::Owner {
    let account = mac.account();
    let text = account["ak"].as_str().unwrap();
    let mut key = [0u8; 32];
    for (at, byte) in key.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[at * 2..at * 2 + 2], 16).unwrap();
    }
    let _ = fake;
    super::harness::Owner {
        email: EMAIL.into(),
        account_id: uuid::Uuid::parse_str(account["accountId"].as_str().unwrap()).unwrap(),
        key,
        words: account["words"].as_str().unwrap().to_string(),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_says_whether_this_very_session_answered_it() {
    let fake = Fake::start().await;
    let mut slow = super::harness::quick();
    slow.oauth_poll = Duration::from_secs(60);
    let (first, new, words) = waiting_pair_polling(&fake, slow).await;
    let second = Mac::new(&fake, "Second signed in").await;
    second.sign_in_as(&fake, &fake_owner(&fake, &first));
    let id = first.backend.account_approvals().await.unwrap()[0]
        .id
        .clone();
    assert!(!first.backend.account_approvals().await.unwrap()[0].answered_here);

    // The first Mac answers with words that will not match.
    let wrong = ApprovalWords::generate().unwrap().text().to_string();
    first
        .backend
        .account_approve(&id, Zeroizing::new(wrong))
        .await
        .unwrap();
    let mine = first.backend.account_approvals().await.unwrap();
    let theirs = second.backend.account_approvals().await.unwrap();
    assert_eq!(mine[0].state, ApprovalState::Answered);
    assert!(mine[0].answered_here, "this Mac answered");
    assert!(!theirs[0].answered_here, "the other Mac did not");
    assert_eq!(theirs[0].state, ApprovalState::Answered);

    // A wrong 24-word try on the new Mac costs a try and leaves the answer, and who gave it, as they were.
    let tried = new
        .backend
        .account_oauth_use_words(Zeroizing::new(fresh_words()))
        .await;
    assert_eq!(tried.unwrap_err().code, "wrong_words");
    let after = first.backend.account_approvals().await.unwrap();
    assert!(after[0].answered_here && after[0].failed_tries == 1 && !after[0].mismatch);
    assert_eq!(after[0].state, ApprovalState::Answered);
    drop(words);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_listing_begun_before_a_denial_is_dropped_even_when_no_newer_listing_could_be_taken() {
    let fake = Fake::start().await;
    let (approver, _new, _words) = waiting_pair(&fake).await;
    // Another Mac tells which request waits; this one has listed nothing yet.
    let other = Mac::new(&fake, "Other signed in").await;
    other.sign_in_as(&fake, &fake_owner(&fake, &approver));
    let id = other.backend.account_approvals().await.unwrap()[0]
        .id
        .clone();
    let gate = fake.gate("get-auth-approvals");
    let early = tokio::spawn({
        let backend = approver.backend.clone();
        async move { backend.account_approvals().await }
    });
    gate.reached().await;
    // The listing that the denial asks for afterwards is lost, so nothing newer is taken.
    fake.mock
        .arm("get-auth-approvals", super::mock::Reply::Drop);
    approver.backend.account_deny(&id).await.unwrap();
    gate.open();

    // What was begun before the denial shows the request waiting: it is not given as the newest and not said.
    let late = early.await.unwrap().unwrap();
    assert!(late.is_empty());
    assert!(approver.emitted(APPROVALS_EVENT).is_empty());
}
