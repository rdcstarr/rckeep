//! The two legal pages of rckeep.com that the app links, each opened from its name alone so that the window never names an address.

use serde::Deserialize;

use crate::backend::Backend;

/// Where the legal pages are.
const BASE: &str = "https://rckeep.com";

/// One of the two legal pages the app links.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LegalPage {
    /// The Terms of Use.
    Terms,
    /// The Privacy Policy.
    Privacy,
}

impl LegalPage {
    /// The fixed address of the page.
    pub fn address(self) -> String {
        match self {
            Self::Terms => format!("{BASE}/terms"),
            Self::Privacy => format!("{BASE}/privacy"),
        }
    }
}

impl Backend {
    /// Opens a legal page in the browser the account has, and nothing else.
    pub fn open_legal_page(&self, page: LegalPage) -> Result<(), String> {
        (self.account.browser)(&page.address()).map_err(|error| error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_page_has_its_exact_address() {
        assert_eq!(LegalPage::Terms.address(), "https://rckeep.com/terms");
        assert_eq!(LegalPage::Privacy.address(), "https://rckeep.com/privacy");
    }

    #[test]
    fn a_page_is_named_in_lowercase() {
        let terms: LegalPage = serde_json::from_str("\"terms\"").unwrap();
        let privacy: LegalPage = serde_json::from_str("\"privacy\"").unwrap();
        assert_eq!((terms, privacy), (LegalPage::Terms, LegalPage::Privacy));
        assert!(serde_json::from_str::<LegalPage>("\"https://example.test\"").is_err());
    }
}
