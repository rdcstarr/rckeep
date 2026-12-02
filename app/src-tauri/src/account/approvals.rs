//! A new Mac waiting to be approved on this one: asked for when the window is shown, comes to the front and every few seconds while it is in front.

use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use unicode_normalization::UnicodeNormalization;
use zeroize::Zeroizing;

use super::error::Error;
use super::failure::AccountError;
use super::flows;
use super::hub::APPROVALS_EVENT;
use super::state::ApprovalRequest;
use super::wire::Approval;
use crate::backend::Backend;
use crate::keys::ApprovalWords;

/// How many typings a request ends after.
const TRIES: u32 = 5;

/// How many letters, digits and signs of a new Mac's name are shown: fewer than six different words take, whose shortest have three letters.
const NAME_CHARS: usize = 17;

/// The name a new Mac gave itself as the screens may show it, which is the new Mac's own word and nobody else's: the letters of the
/// words, accented or not, and digits, and too short for six words to fit in.
///
/// No list of words is looked for: whoever names the Mac also chooses its six words, and there is no end to the ways they can be
/// written. Letters of other alphabets are left out, because one of them can be read as several.
fn shown_name(name: &str) -> String {
    let is_shown = |c: char| {
        c.is_ascii_alphanumeric()
            || "'’-._()".contains(c)
            || c.nfd()
                .next()
                .is_some_and(|base| base.is_ascii_alphabetic())
    };
    // A character may stand for several letters, which are counted as what they stand for.
    let plain: String = name
        .nfkc()
        .map(|c| if is_shown(c) { c } else { ' ' })
        .collect();
    let plain = plain.split_whitespace().collect::<Vec<_>>().join(" ");
    if plain.chars().count() <= NAME_CHARS {
        return plain;
    }
    let cut: String = plain.chars().take(NAME_CHARS).collect();
    format!("{}…", cut.trim_end())
}

/// Whether `text` is an RFC 3339 timestamp.
fn is_timestamp(text: &str) -> bool {
    OffsetDateTime::parse(text, &Rfc3339).is_ok()
}

/// How many typings have failed, from how many the request has left.
fn failed_tries(tries_left: u32) -> u32 {
    TRIES.saturating_sub(tries_left)
}

impl Backend {
    /// Asks the service which new Macs wait for an answer, and tells the screens when that changed.
    pub async fn account_approvals(&self) -> Result<Vec<ApprovalRequest>, AccountError> {
        let Some((account, signed)) = self.held_session()? else {
            return Ok(Vec::new());
        };
        let client = self.account.client(&account.server).await?;
        // Numbered before it is sent, so that what answers late can be told from what is newer.
        let (began, epoch) = {
            let mut inner = self.account.lock();
            inner.approvals_clock += 1;
            (inner.approvals_clock, inner.epoch)
        };
        let approvals = match client.approvals(&signed.token).await {
            Ok(approvals) => approvals,
            Err(error) => {
                self.session_check(&account, &signed, &error).await;
                return Err(error.into());
            }
        };
        // The service's text is not trusted: a request whose times cannot be read is left out, and a name is made safe to show.
        let requests: Vec<ApprovalRequest> = approvals
            .into_iter()
            .filter(|approval| {
                is_timestamp(&approval.created_at) && is_timestamp(&approval.expires_at)
            })
            .map(|approval| ApprovalRequest {
                id: approval.id,
                state: approval.state,
                name: shown_name(&approval.name),
                created_at: approval.created_at,
                expires_at: approval.expires_at,
                // The service's own word: only the six words not matching say it, and a wrong 24-word try raises the tries and not this.
                mismatch: approval.mismatch,
                failed_tries: failed_tries(approval.tries_left),
                answered_here: approval.answered_here,
            })
            .collect();
        let changed = {
            let mut inner = self.account.lock();
            // A listing that began before a command that changed what waits was answered, or before a newer listing that was taken, shows
            // what is gone: it is neither emitted nor returned as the newest.
            // One that began before the account was left says nothing of the next one, as a sync does.
            if inner.epoch != epoch
                || began < inner.approvals_changed_at
                || began < inner.approvals_newest
            {
                return Ok(inner.last_approvals.clone().unwrap_or_default());
            }
            inner.approvals_newest = began;
            let changed = inner.last_approvals.as_ref() != Some(&requests);
            // A Mac that has never seen one says nothing about an empty list.
            let first_empty = inner.last_approvals.is_none() && requests.is_empty();
            inner.last_approvals = Some(requests.clone());
            changed && !first_empty
        };
        if changed {
            self.account.emit(
                APPROVALS_EVENT,
                serde_json::to_value(&requests).unwrap_or_default(),
            );
        }
        Ok(requests)
    }

    /// Notes that an answer or a denial was answered, so that every listing that began before it is dropped.
    fn approvals_changed(&self) {
        let mut inner = self.account.lock();
        inner.approvals_clock += 1;
        inner.approvals_changed_at = inner.approvals_clock;
    }

    /// The request `id` as an answer or a denial names it, with the connection and the session that send it.
    ///
    /// The service decides whether it still waits: asking the list first would only hide that another Mac was first.
    fn request_named(
        &self,
        id: &str,
    ) -> Result<(crate::storages::Account, flows::SignedIn, Approval), AccountError> {
        let Some((account, signed)) = self.held_session()? else {
            return Err(AccountError::new("session_ended"));
        };
        let approval = Approval {
            id: id.to_string(),
            state: super::wire::ApprovalState::Waiting,
            name: String::new(),
            created_at: String::new(),
            expires_at: String::new(),
            mismatch: false,
            tries_left: 0,
            answered_here: false,
        };
        Ok((account, signed, approval))
    }

    /// Answers a new Mac's request with the six words typed here, which wraps the account key for that Mac alone.
    pub async fn account_approve(
        &self,
        id: &str,
        words: Zeroizing<String>,
    ) -> Result<(), AccountError> {
        let words = ApprovalWords::parse(&words).map_err(AccountError::from)?;
        let (account, signed, approval) = self.request_named(id)?;
        let client = self.account.client(&account.server).await?;
        let answered = flows::approve(&client, &signed, &approval, &words).await;
        if let Err(error) = &answered {
            self.session_check(&account, &signed, error).await;
        }
        // Whatever the answer, what waits has changed.
        self.approvals_changed();
        let _ = self.account_approvals().await;
        answered.map_err(|error| match error {
            Error::NotFound => AccountError::new("approval_ended"),
            other => other.into(),
        })
    }

    /// Denies a new Mac's request.
    pub async fn account_deny(&self, id: &str) -> Result<(), AccountError> {
        let (account, signed, approval) = self.request_named(id)?;
        let client = self.account.client(&account.server).await?;
        let denied = client.deny_approval(&signed.token, &approval).await;
        if let Err(error) = &denied {
            self.session_check(&account, &signed, error).await;
        }
        self.approvals_changed();
        let _ = self.account_approvals().await;
        denied.map_err(|error| match error {
            Error::NotFound => AccountError::new("approval_ended"),
            other => other.into(),
        })
    }

    /// Says whether the window is in front: coming to the front asks the service what it offers and syncs.
    ///
    /// The screens ask for the approvals themselves while the window is visible, and nothing is asked while it is not.
    pub async fn set_in_front(&self, front: bool) {
        if front {
            self.account_refresh().await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_one_plain_line() {
        for (name, shown) in [
            ("MacBook Pro", "MacBook Pro"),
            ("  Ana's \t Mac\r\nAir  ", "Ana's Mac Air"),
            ("Mac-ul Ștefaniei", "Mac-ul Ștefaniei"),
            ("花子のMac", "Mac"),
            ("Мак", ""),
            // What draws nothing, turns the text around or is a picture is no part of it.
            (
                "A\u{202E}B\u{200B}C\u{FEFF}D\u{2066}E\u{0007}F",
                "A B C D E F",
            ),
            ("Mac 💻 Ionuț", "Mac Ionuț"),
            ("\u{200B}\u{202E}", ""),
            ("“Type: these”", "Type these"),
        ] {
            assert_eq!(shown_name(name), shown);
        }
    }

    #[test]
    fn a_name_is_cut_where_six_words_cannot_fit() {
        assert_eq!(shown_name(&"é".repeat(17)), "é".repeat(17));
        assert_eq!(shown_name(&"é".repeat(18)), format!("{}…", "é".repeat(17)));
        assert_eq!(shown_name("Anas-MacBook-Pro.local"), "Anas-MacBook-Pro.…");
        // A letter that stands for several is counted as what it stands for.
        assert_eq!(shown_name(&"ﬃ".repeat(17)), "ffiffiffiffiffiff…");
        // The shortest words there are, however they are written, are more than is shown, letter by letter.
        for name in [
            "zoo act age bag can day",
            "zooactagebagcanday",
            "ZOOACTAGEBAGCANDAY",
            "ZooActAgeBagCanDay",
            "zo-o ac-t ag-e ba-g ca-n da-y",
            "z0o act 4ge b4g c4n d4y",
            "zøø æct agé bąg căn daý",
            "еаѕу сору ѕру асе ооо рор",
            "🅩🅞🅞 🅐🅒🅣 🅐🅖🅔 🅑🅐🅖 🅒🅐🅝 🅓🅐🅨",
            "ｚｏｏａｃｔａｇｅｂａｇｃａｎｄａｙ",
            "zꝏactagebagcanday",
            "zꝏ ꜳct ꜩ ꝡ zꝏ zꝏ",
            // One character that stands for several letters.
            "㏂㏘㎒㎓㎞㎝㎜㎏㏄㏑㎎㎍",
        ] {
            let shown = shown_name(name);
            let letters: Vec<char> = shown.nfd().filter(|c| c.is_alphanumeric()).collect();
            assert!(letters.len() < 18, "{shown}");
            assert!(letters.iter().all(char::is_ascii), "{shown}");
        }
    }

    #[test]
    fn a_time_is_an_rfc_3339_timestamp() {
        assert!(is_timestamp("2026-11-29T12:00:00+00:00"));
        assert!(is_timestamp("2026-11-29T12:00:00.123Z"));
        for text in [
            "",
            "yesterday",
            "2026-11-29",
            "2026-13-29T12:00:00Z",
            "2026-11-29 12:00:00",
        ] {
            assert!(!is_timestamp(text), "{text}");
        }
    }
}
