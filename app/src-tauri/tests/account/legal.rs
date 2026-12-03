//! The legal pages: each opens its fixed address in the browser, before sign-in, and nothing else.

use rckeep_lib::legal::LegalPage;

use super::fake::Fake;
use super::harness::Mac;

#[tokio::test(flavor = "multi_thread")]
async fn each_legal_page_hands_its_exact_address_to_the_browser_with_no_account() {
    let fake = Fake::start().await;
    let mac = Mac::new(&fake, "A").await;

    mac.backend.open_legal_page(LegalPage::Terms).unwrap();
    mac.backend.open_legal_page(LegalPage::Privacy).unwrap();

    assert_eq!(
        *mac.opened.lock().unwrap(),
        ["https://rckeep.com/terms", "https://rckeep.com/privacy"]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_browser_that_opens_nothing_makes_the_legal_page_fail_with_its_reason() {
    let fake = Fake::start().await;
    let mac = Mac::without_a_browser(&fake, "No Browser Mac").await;

    let result = mac.backend.open_legal_page(LegalPage::Terms);

    assert_eq!(result.unwrap_err(), "no browser");
}
