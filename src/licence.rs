//! The licence on this computer, without the network: what every app agrees on.
//!
//! A Pro plan is bought on mayorana.ch and comes with a licence number
//! (`ABCDE-FGHJK-LMNPQ-RSTUV`, emailed when it is bought). Each app asks api0
//! about it at start and then once a day:
//!
//! ```text
//! GET https://gateway.api0.ai/v1/licence
//! Authorization: Bearer <licence>
//! X-Client-App: <product>
//! ```
//!
//! and keeps the last answer on disk, so an app started offline reads the last
//! one: Pro lasts [`GRACE`] after the last check that got through. api0 signs
//! its answer, and a saved answer whose signature doesn't check counts as none
//! ([`seal`]: what is signed, and until when an unsigned one counts). The number
//! itself goes in the file every Mayorana app shares ([`load_shared`]), so it
//! is typed once per computer.
//!
//! Here: the number's format, api0's answer, what a saved answer amounts to at
//! a given time, and the shared file. The requests, and the app's own copy of
//! the last answer, are in [`online`] and re-exported here: they go through
//! the app's HTTP client and use the [`crate::App`] it named at start-up.
//! What depends on the app takes its `product`: the id api0 knows it by, which
//! is not always its name (PolishCast is `small-video`).

mod online;
pub mod seal;

pub use online::{
    activate, buy_url, check, current, deactivate, portal_url, refresh, request_free_credits,
    saved, status_now, title_badge,
};

use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::time::Duration;

/// Where every app asks about a licence.
pub const GATEWAY: &str = "https://gateway.api0.ai";

/// How often the licence is checked while an app is open.
pub const CHECK_EVERY: Duration = Duration::from_secs(24 * 3600);

/// How long Pro lasts without a check getting through (offline, api0 down).
pub const GRACE: Duration = Duration::from_secs(7 * 24 * 3600);

const ALPHABET: &str = "ABCDEFGHJKLMNPQRSTUVWXYZ23456789";

/// A licence number as typed — any case, spaces or dashes — in the form api0
/// stores it, or `None` if it can't be one.
pub fn normalise(typed: &str) -> Option<String> {
    let chars: String = typed
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .map(|c| c.to_ascii_uppercase())
        .collect();
    if chars.len() != 20 || !chars.chars().all(|c| ALPHABET.contains(c)) {
        return None;
    }
    Some(
        chars
            .as_bytes()
            .chunks(5)
            .map(|c| std::str::from_utf8(c).unwrap_or_default())
            .collect::<Vec<_>>()
            .join("-"),
    )
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Plan {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Credits {
    #[serde(default)]
    pub granted: i64,
    #[serde(default)]
    pub used: i64,
    #[serde(default)]
    pub left: i64,
}

/// api0's answer about a licence (`GET /v1/licence`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Answer {
    #[serde(default)]
    pub licence: String,
    #[serde(default)]
    pub email: String,
    #[serde(default)]
    pub plan: Plan,
    /// The apps the plan makes Pro, by product id; "*" is every app.
    #[serde(default)]
    pub products: Vec<String>,
    /// Paid up. False once the subscription lapses or is cancelled.
    #[serde(default)]
    pub active: bool,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub cancel_at_period_end: bool,
    /// When the current month ends (RFC 3339).
    #[serde(default)]
    pub period_end: String,
    /// Whether a new period brings new credits. False for a licence granted by
    /// hand: its credits are for the whole period, and it ends with it. `None`
    /// in answers from before api0 said.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refills: Option<bool>,
    #[serde(default)]
    pub credits: Credits,
    #[serde(default)]
    pub checked_at: String,
    /// When api0 gave the answer (seconds since 1970, api0's clock): what Pro
    /// is counted from offline, as it is signed and this computer's `checked`
    /// isn't.
    #[serde(default)]
    pub issued_at: u64,
    /// The answer as the exact JSON text api0 signed. The fields above are
    /// read from it once [`seal`] has checked `signature`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub signed: String,
    /// api0's Ed25519 signature over `signed`, in base64.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub signature: String,
}

impl Answer {
    /// The plan lists `product`, or every app.
    pub fn lists(&self, product: &str) -> bool {
        self.products.iter().any(|p| p == product || p == "*")
    }

    /// The plan is paid up and includes `product`.
    pub fn unlocks_for(&self, product: &str) -> bool {
        self.active && self.lists(product)
    }

    /// The day the current month ends, `YYYY-MM-DD`.
    pub fn period_end_day(&self) -> &str {
        self.period_end.get(..10).unwrap_or(&self.period_end)
    }

    /// The free allowance an app hands out: AI credits each month, no app made
    /// Pro.
    pub fn is_free(&self) -> bool {
        self.active && self.products.is_empty()
    }

    /// Whether it carries on into a new period, with new credits. Not once
    /// cancelled, nor when it was granted by hand.
    pub fn renews(&self) -> bool {
        !self.cancel_at_period_end && self.refills != Some(false)
    }

    /// "Renews on …", or "Ends on …" once cancelled or when granted by hand.
    pub fn renewal(&self) -> String {
        let verb = if !self.renews() { "Ends" } else { "Renews" };
        format!("{verb} on {}", self.period_end_day())
    }

    /// "42 AI credits left this month", or without the month on a licence
    /// granted by hand, whose credits don't come back.
    pub fn credits_left(&self) -> String {
        let when = if self.refills == Some(false) {
            ""
        } else {
            " this month"
        };
        format!("{} AI credits left{when}", self.credits.left)
    }
}

/// What is kept on disk: the licence number, and api0's last answer with when
/// it came (seconds since 1970, this computer's clock). `checked` is 0 until
/// api0 has been asked; with no `answer` after that, api0 didn't know it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Saved {
    pub licence: String,
    #[serde(default)]
    pub answer: Option<Answer>,
    #[serde(default)]
    pub checked: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    /// No licence on this computer.
    Free,
    /// The plan includes the app and is paid up, as of a check within [`GRACE`].
    Pro(Answer),
    /// Checked: the plan has lapsed, or doesn't include the app.
    NotPro(Answer),
    /// Pro at the last check, but no check has got through for [`GRACE`].
    Offline(Answer),
    /// A licence number api0 doesn't know, or one not checked yet.
    Unknown(String),
}

impl Status {
    /// What the window title adds after "<App> <version>": Pro, or a Pro that
    /// has lapsed (unpaid, or no check for the grace period).
    pub fn title_badge_for(&self, product: &str) -> &'static str {
        match self {
            Status::Pro(_) => " \u{b7} \u{2726} Pro",
            Status::Offline(_) => " \u{b7} Pro inactive",
            Status::NotPro(a) if !a.active && a.lists(product) => " \u{b7} Pro inactive",
            _ => "",
        }
    }

    /// Whether the plan makes the app Pro now.
    pub fn is_pro(&self) -> bool {
        matches!(self, Status::Pro(_))
    }

    /// api0's answer, when the licence is the free allowance of AI credits.
    pub fn free_credits(&self) -> Option<&Answer> {
        match self {
            Status::NotPro(a) if a.is_free() => Some(a),
            _ => None,
        }
    }

    /// The saved licence number, if any.
    pub fn licence(&self) -> Option<&str> {
        match self {
            Status::Free => None,
            Status::Pro(a) | Status::NotPro(a) | Status::Offline(a) => Some(&a.licence),
            Status::Unknown(l) => Some(l),
        }
    }
}

/// Why a request for free AI credits got no licence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FreeError {
    /// There are no free credits right now: the form is hidden.
    Unavailable,
    /// Anything else, to show as it is.
    Refused(String),
}

/// Whether `email` can be one, before asking api0.
pub fn plausible_email(email: &str) -> bool {
    let email = email.trim();
    match email.split_once('@') {
        Some((user, domain)) => {
            !user.is_empty()
                && domain.contains('.')
                && !domain.starts_with('.')
                && !domain.ends_with('.')
                && !email.contains(char::is_whitespace)
        }
        None => false,
    }
}

/// api0's reply to `POST /api/plans/free`, read: the message to show once the
/// licence number is on its way.
pub fn free_reply(status: u16, body: &str) -> Result<String, FreeError> {
    let message = serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .and_then(|v| v["message"].as_str().map(str::to_owned));
    match status {
        200..=299 => Ok(
            message.unwrap_or_else(|| "Your licence number is on its way to that email.".into())
        ),
        404 => Err(FreeError::Unavailable),
        409 => Err(FreeError::Refused(
            "This email already has a plan: paste its licence number instead.".into(),
        )),
        429 => Err(FreeError::Refused(
            "Too many requests: try again in a while.".into(),
        )),
        _ => Err(FreeError::Refused(message.unwrap_or_else(|| {
            format!("The free AI credits couldn't be requested (api0 answered {status}).")
        }))),
    }
}

/// What `saved` amounts to for `product` at `now` (seconds since 1970). An
/// answer whose signature doesn't check counts as none ([`seal`]).
pub fn status_at(saved: Option<&Saved>, now: u64, product: &str) -> Status {
    status_with(saved, now, product, seal::PUBLIC_KEY)
}

fn status_with(saved: Option<&Saved>, now: u64, product: &str, key: &str) -> Status {
    let Some(saved) = saved else {
        return Status::Free;
    };
    let Some((answer, checked)) = trusted(saved, now, key) else {
        return Status::Unknown(saved.licence.clone());
    };
    if !answer.unlocks_for(product) {
        Status::NotPro(answer)
    } else if now.saturating_sub(checked) > GRACE.as_secs() {
        Status::Offline(answer)
    } else {
        Status::Pro(answer)
    }
}

/// `saved`'s answer, if it can be trusted at `now`, and when the check that
/// gave it was: for a signed answer, never later than api0 says it gave it,
/// so editing `checked` doesn't make Pro last.
fn trusted(saved: &Saved, now: u64, key: &str) -> Option<(Answer, u64)> {
    let opened = seal::open(saved.answer.as_ref()?, &saved.licence, now, key)?;
    let checked = opened
        .issued_at
        .map_or(saved.checked, |at| at.min(saved.checked));
    Some((opened.answer, checked))
}

/// `saved` as read from disk, with only what can be trusted at `now`: the
/// answer as api0 signed it, or none, and then not checked yet, so the app
/// asks api0 again.
pub fn verified(saved: Saved, now: u64) -> Saved {
    verified_with(saved, now, seal::PUBLIC_KEY)
}

fn verified_with(mut saved: Saved, now: u64, key: &str) -> Saved {
    let Some(answer) = saved.answer.take() else {
        return saved;
    };
    match seal::open(&answer, &saved.licence, now, key) {
        Some(opened) => saved.answer = Some(opened.answer),
        None => saved.checked = 0,
    }
    saved
}

/// api0's reply to `GET /v1/licence` about `licence`, read at `now`: the
/// answer as api0 signed it, or why it can't be used.
fn read_answer(body: &str, licence: &str, now: u64, key: &str) -> Result<Answer, String> {
    let answer: Answer =
        serde_json::from_str(body).map_err(|_| "api0's answer couldn't be read".to_string())?;
    seal::open(&answer, licence, now, key)
        .map(|opened| opened.answer)
        .ok_or_else(|| "api0's answer wasn't signed by api0".to_string())
}

/// Whether the last check is old enough for another, at `now`.
pub fn check_due(saved: &Saved, now: u64) -> bool {
    trusted(saved, now, seal::PUBLIC_KEY).is_none()
        || now.saturating_sub(saved.checked) >= CHECK_EVERY.as_secs()
}

/// What the licence file every Mayorana app shares says. One plan unlocks
/// every app, so its number is typed once per computer: each app keeps only
/// its own last answer from api0 beside it.
#[derive(Clone, Debug, PartialEq)]
pub enum Shared {
    /// No app has written it yet.
    Missing,
    /// Removed from this computer, in any app: none of them is licensed.
    Removed,
    Licence(String),
}

/// `~/Library/Application Support/mayorana/licence` on a Mac,
/// `%APPDATA%\mayorana\licence` on Windows, `~/.config/mayorana/licence` on Linux.
pub fn shared_path() -> Option<PathBuf> {
    Some(dirs::config_dir()?.join("mayorana").join("licence"))
}

/// The shared file's text, read.
pub fn shared_from(text: &str) -> Shared {
    normalise(text).map_or(Shared::Removed, Shared::Licence)
}

/// What the shared file says now, unless IT set the number for the machine
/// (see [`crate::policy`]): that one wins.
pub fn load_shared() -> Shared {
    if let Some(licence) = &crate::policy::get().licence {
        return Shared::Licence(licence.clone());
    }
    let Some(path) = shared_path() else {
        return Shared::Missing;
    };
    match std::fs::read_to_string(path) {
        Ok(text) => shared_from(&text),
        Err(_) => Shared::Missing,
    }
}

/// Writes `text` as the shared licence: a number, or nothing once removed.
/// `product` names the temporary file, so two apps writing at once don't
/// share it.
pub fn save_shared(text: &str, product: &str) {
    let write = || -> std::io::Result<()> {
        let path = shared_path().ok_or_else(|| std::io::Error::other("no config folder"))?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let tmp = path.with_extension(format!("{product}.tmp"));
        std::fs::write(&tmp, text)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))?;
        }
        std::fs::rename(&tmp, &path)
    };
    let _ = write();
}

/// This app's saved licence, brought in line with the shared one: a number
/// typed in another app replaces this one (and its answer, to check again),
/// and one removed there is removed here. `true` when this app's number
/// should be shared, as it predates the shared file.
pub fn reconcile(shared: Shared, own: Option<Saved>) -> (Option<Saved>, bool) {
    match (shared, own) {
        (Shared::Licence(l), Some(own)) if own.licence == l => (Some(own), false),
        (Shared::Licence(licence), _) => (
            Some(Saved {
                licence,
                ..Saved::default()
            }),
            false,
        ),
        (Shared::Removed, _) => (None, false),
        (Shared::Missing, Some(own)) => (Some(own), true),
        (Shared::Missing, None) => (None, false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: u64 = 24 * 3600;
    const ME: &str = "publishkit";

    fn answer(products: &[&str], active: bool) -> Answer {
        Answer {
            licence: "ABCDE-FGHJK-LMNPQ-RSTUV".into(),
            email: "dev@example.ch".into(),
            plan: Plan {
                id: "pro".into(),
                name: "Pro".into(),
            },
            products: products.iter().map(|p| p.to_string()).collect(),
            active,
            status: "active".into(),
            period_end: "2026-11-21T10:00:00Z".into(),
            ..Answer::default()
        }
    }

    fn saved(answer: Answer, checked: u64) -> Saved {
        Saved {
            licence: answer.licence.clone(),
            answer: Some(answer),
            checked,
        }
    }

    #[test]
    fn licence_numbers_are_read_in_any_case_with_spaces_or_dashes() {
        let want = Some("ABCDE-FGHJK-LMNPQ-RSTUV".to_string());
        assert_eq!(normalise("ABCDE-FGHJK-LMNPQ-RSTUV"), want);
        assert_eq!(normalise(" abcde fghjk\nlmnpq-rstuv "), want);
        assert_eq!(normalise("ABCDEFGHJKLMNPQRSTUV"), want);
        // Too short, and letters that look like digits aren't in the alphabet.
        assert_eq!(normalise("ABCDE-FGHJK-LMNPQ"), None);
        assert_eq!(normalise("ABCDE-FGHJK-LMNPQ-RSTU0"), None);
        assert_eq!(normalise("ABCDE-FGHJK-LMNPQ-RSTUI"), None);
        assert_eq!(shared_from(""), Shared::Removed);
    }

    #[test]
    fn pro_needs_an_active_plan_that_lists_the_app_or_every_app() {
        assert!(answer(&[ME], true).unlocks_for(ME));
        assert!(answer(&["gitagent", "*"], true).unlocks_for(ME));
        assert!(!answer(&["gitagent", "jobscout"], true).unlocks_for(ME));
        assert!(!answer(&[ME], false).unlocks_for(ME));
        assert!(!answer(&[], true).unlocks_for(ME));

        let now = 1_000 * DAY;
        assert!(status_at(Some(&saved(answer(&["*"], true), now)), now, ME).is_pro());
        assert!(matches!(
            status_at(Some(&saved(answer(&[ME], false), now)), now, ME),
            Status::NotPro(_)
        ));
        assert!(matches!(
            status_at(Some(&saved(answer(&["gitagent"], true), now)), now, ME),
            Status::NotPro(_)
        ));
        assert_eq!(status_at(None, now, ME), Status::Free);
        let unchecked = Saved {
            licence: "ABCDE-FGHJK-LMNPQ-RSTUV".into(),
            ..Saved::default()
        };
        assert!(!status_at(Some(&unchecked), now, ME).is_pro());
    }

    #[test]
    fn the_title_says_pro_or_that_pro_has_lapsed() {
        let now = 1_000 * DAY;
        let pro = status_at(Some(&saved(answer(&[ME], true), now)), now, ME);
        assert_eq!(pro.title_badge_for(ME), " \u{b7} \u{2726} Pro");
        let unpaid = status_at(Some(&saved(answer(&[ME], false), now)), now, ME);
        assert_eq!(unpaid.title_badge_for(ME), " \u{b7} Pro inactive");
        let other_app = status_at(Some(&saved(answer(&["gitagent"], false), now)), now, ME);
        assert_eq!(other_app.title_badge_for(ME), "");
        assert_eq!(Status::Free.title_badge_for(ME), "");
    }

    #[test]
    fn a_free_licence_gives_ai_credits_but_not_pro() {
        let now = 1_000 * DAY;
        let mut free = answer(&[], true);
        free.credits.left = 50;
        let status = status_at(Some(&saved(free, now)), now, ME);
        assert!(!status.is_pro());
        assert!(matches!(status, Status::NotPro(_)));
        assert_eq!(status.free_credits().map(|a| a.credits.left), Some(50));
        // A paid plan, or a lapsed free one, isn't the free allowance.
        let paid = status_at(Some(&saved(answer(&[ME], true), now)), now, ME);
        assert!(paid.free_credits().is_none());
        assert!(status_at(Some(&saved(answer(&[], false), now)), now, ME)
            .free_credits()
            .is_none());
    }

    #[test]
    fn api0s_reply_to_a_free_credits_request_is_read() {
        assert_eq!(
            free_reply(
                200,
                r#"{"success":true,"emailed":true,"message":"On its way."}"#
            ),
            Ok("On its way.".into())
        );
        assert_eq!(
            free_reply(404, r#"{"message":"There are no free credits right now"}"#),
            Err(FreeError::Unavailable)
        );
        assert!(
            matches!(free_reply(409, "{}"), Err(FreeError::Refused(m)) if m.contains("already has a plan"))
        );
        assert_eq!(
            free_reply(400, r#"{"message":"Enter the email"}"#),
            Err(FreeError::Refused("Enter the email".into()))
        );
        assert!(plausible_email(" dev@example.ch "));
        assert!(!plausible_email("dev@example"));
        assert!(!plausible_email("example.ch"));
    }

    #[test]
    fn pro_lasts_seven_days_after_the_last_check_that_got_through() {
        let checked = 1_000 * DAY;
        let s = saved(answer(&[ME], true), checked);
        assert!(status_at(Some(&s), checked + 6 * DAY, ME).is_pro());
        assert!(status_at(Some(&s), checked + 7 * DAY, ME).is_pro());
        let late = status_at(Some(&s), checked + 7 * DAY + 1, ME);
        assert!(matches!(late, Status::Offline(_)));
        assert!(!late.is_pro());
        // A clock set back doesn't take Pro away.
        assert!(status_at(Some(&s), checked - DAY, ME).is_pro());
    }

    #[test]
    fn the_licence_is_checked_again_after_a_day() {
        let checked = 1_000 * DAY;
        let s = saved(answer(&[ME], true), checked);
        assert!(!check_due(&s, checked + DAY - 1));
        assert!(check_due(&s, checked + DAY));
        assert!(check_due(
            &Saved {
                licence: s.licence.clone(),
                ..Saved::default()
            },
            checked
        ));
    }

    #[test]
    fn api0s_answer_is_read() {
        let json = r#"{"object":"licence","licence":"ABCDE-FGHJK-LMNPQ-RSTUV","email":"dev@example.ch",
            "plan":{"id":"studio","name":"Studio"},"products":["publishkit","splitter"],"active":true,
            "status":"active","cancel_at_period_end":true,"period_end":"2026-11-21T10:00:00Z",
            "credits":{"granted":500,"used":120,"left":380},"checked_at":"2026-10-21T10:00:00Z"}"#;
        let a: Answer = serde_json::from_str(json).unwrap();
        assert!(a.unlocks_for(ME));
        assert_eq!(a.plan.name, "Studio");
        assert_eq!(a.credits.left, 380);
        assert_eq!(a.renewal(), "Ends on 2026-11-21");
    }

    #[test]
    fn a_licence_granted_by_hand_ends_and_does_not_renew() {
        let read = |refills: &str| -> Answer {
            serde_json::from_str(&format!(
                r#"{{"period_end":"2027-11-22T00:00:00Z"{refills}}}"#
            ))
            .unwrap()
        };
        let granted = read(r#","refills":false"#);
        assert!(!granted.renews());
        assert_eq!(granted.renewal(), "Ends on 2027-11-22");
        assert_eq!(granted.credits_left(), "0 AI credits left");
        assert_eq!(read("").credits_left(), "0 AI credits left this month");
        assert_eq!(read(r#","refills":true"#).renewal(), "Renews on 2027-11-22");
        // An answer from before api0 said reads as it did.
        assert_eq!(read("").renewal(), "Renews on 2027-11-22");
    }

    // ── The signature ────────────────────────────────────────────────────

    use seal::tests::{sealed, TEST_PUBLIC};
    use seal::UNSIGNED_UNTIL;

    /// After the rollout, when only a signed answer counts.
    const LATER: u64 = UNSIGNED_UNTIL + 100 * DAY;

    fn status(saved: &Saved, now: u64) -> Status {
        status_with(Some(saved), now, ME, TEST_PUBLIC)
    }

    /// api0's signed answer, given and saved at `at`.
    fn signed(products: &[&str], active: bool, at: u64) -> Saved {
        let mut a = answer(products, active);
        a.issued_at = at;
        saved(sealed(&a), at)
    }

    #[test]
    fn a_signed_answer_counts_and_is_read_from_what_was_signed() {
        let s = signed(&[ME], true, LATER);
        assert!(status(&s, LATER).is_pro());
        assert!(status(&s, LATER + 7 * DAY).is_pro());
        assert!(matches!(
            status(&s, LATER + 7 * DAY + 1),
            Status::Offline(_)
        ));
        // The plain fields beside `signed` are never what counts.
        let mut edited = signed(&["gitagent"], true, LATER);
        if let Some(a) = edited.answer.as_mut() {
            a.products = vec!["*".into()];
        }
        assert!(matches!(status(&edited, LATER), Status::NotPro(_)));
    }

    #[test]
    fn one_edited_byte_counts_as_no_answer() {
        let s = signed(&[ME], false, LATER);
        let a = s.answer.clone().unwrap();
        for i in 0..a.signed.len() {
            let mut bytes = a.signed.clone().into_bytes();
            bytes[i] = if bytes[i] == b'0' { b'1' } else { b'0' };
            let mut edited = s.clone();
            edited.answer.as_mut().unwrap().signed = String::from_utf8(bytes).unwrap();
            assert_eq!(
                status(&edited, LATER),
                Status::Unknown(s.licence.clone()),
                "byte {i}"
            );
        }
        // The signature edited, or made with another key: still none, even
        // before the cut-off, as it isn't unsigned.
        let mut bad = s.clone();
        bad.answer
            .as_mut()
            .unwrap()
            .signature
            .replace_range(0..1, "A");
        assert!(matches!(status(&bad, LATER), Status::Unknown(_)));
        let foreign = status_with(Some(&s), 1_000 * DAY, ME, &seal::tests::other_public());
        assert!(matches!(foreign, Status::Unknown(_)));
    }

    #[test]
    fn a_missing_signature_counts_only_until_the_cut_off() {
        let mut s = signed(&[ME], true, UNSIGNED_UNTIL - DAY);
        s.answer.as_mut().unwrap().signature.clear();
        assert!(status(&s, UNSIGNED_UNTIL - 1).is_pro());
        assert_eq!(
            status(&s, UNSIGNED_UNTIL),
            Status::Unknown(s.licence.clone())
        );
        // An answer saved before api0 signed them: the same rule.
        let old = saved(answer(&[ME], true), UNSIGNED_UNTIL - DAY);
        assert!(status(&old, UNSIGNED_UNTIL - 1).is_pro());
        assert!(!status(&old, UNSIGNED_UNTIL).is_pro());
        // No answer means another check is due straight away.
        assert!(!check_due(&old, UNSIGNED_UNTIL - 1));
        assert!(check_due(&old, UNSIGNED_UNTIL));
    }

    #[test]
    fn without_a_built_in_key_a_signed_answer_counts_as_unsigned() {
        let s = signed(&[ME], true, UNSIGNED_UNTIL - DAY);
        assert!(status_with(Some(&s), UNSIGNED_UNTIL - 1, ME, "").is_pro());
        assert!(!status_with(Some(&s), UNSIGNED_UNTIL, ME, "").is_pro());
    }

    #[test]
    fn editing_the_time_of_the_check_does_not_make_pro_last() {
        let mut s = signed(&[ME], true, LATER);
        s.checked = LATER + 30 * DAY;
        assert!(matches!(status(&s, LATER + 8 * DAY), Status::Offline(_)));
        // A computer whose clock is behind api0's counts from its own.
        let mut behind = signed(&[ME], true, LATER);
        behind.checked = LATER - DAY;
        assert!(status(&behind, LATER + 5 * DAY).is_pro());
    }

    #[test]
    fn a_signed_answer_about_another_licence_counts_as_none() {
        let mut s = signed(&[ME], true, LATER);
        s.licence = "BCDEF-GHJKL-MNPQR-STUVW".into();
        assert!(matches!(status(&s, LATER), Status::Unknown(_)));
    }

    #[test]
    fn a_saved_answer_is_checked_when_it_is_read_from_disk() {
        let s = signed(&["gitagent"], true, LATER);
        let mut edited = s.clone();
        edited.answer.as_mut().unwrap().products = vec!["*".into()];
        // Through the file and back: what is kept is what was signed.
        let read = |s: &Saved| {
            let text = serde_json::to_string(s).unwrap();
            verified_with(serde_json::from_str(&text).unwrap(), LATER, TEST_PUBLIC)
        };
        let kept = read(&edited);
        assert_eq!(
            kept.answer.as_ref().map(|a| a.products.clone()),
            Some(vec!["gitagent".to_string()])
        );
        assert_eq!(kept.checked, LATER);
        // A broken signature: no answer, and not checked, so api0 is asked again.
        edited.answer.as_mut().unwrap().signed.push(' ');
        let dropped = read(&edited);
        assert_eq!(dropped.answer, None);
        assert_eq!(dropped.checked, 0);
        assert!(check_due(&dropped, LATER));
        assert_eq!(status(&dropped, LATER), Status::Unknown(s.licence));
    }

    #[test]
    fn api0s_reply_counts_only_when_signed() {
        let licence = "ABCDE-FGHJK-LMNPQ-RSTUV";
        let mut a = answer(&[ME], true);
        a.issued_at = LATER;
        let reply = serde_json::to_string(&sealed(&a)).unwrap();
        let read = read_answer(&reply, licence, LATER, TEST_PUBLIC).unwrap();
        assert!(read.unlocks_for(ME));
        assert_eq!(read.issued_at, LATER);
        let tampered = reply.replacen("ABCDE", "ABCDF", 2);
        assert!(read_answer(&tampered, licence, LATER, TEST_PUBLIC).is_err());
        // The gateway before the signature: only until the cut-off.
        let unsigned = serde_json::to_string(&a).unwrap();
        assert!(read_answer(&unsigned, licence, UNSIGNED_UNTIL - 1, TEST_PUBLIC).is_ok());
        assert!(read_answer(&unsigned, licence, UNSIGNED_UNTIL, TEST_PUBLIC).is_err());
        assert!(read_answer("not json", licence, LATER, TEST_PUBLIC).is_err());
    }

    #[test]
    fn the_licence_typed_in_one_app_is_shared_with_every_other() {
        let now = 1_000 * DAY;
        let mine = saved(answer(&["*"], true), now);
        let other = "BCDEF-GHJKL-MNPQR-STUVW".to_string();
        // Already the same: this app's last answer stands.
        assert_eq!(
            reconcile(Shared::Licence(mine.licence.clone()), Some(mine.clone())),
            (Some(mine.clone()), false)
        );
        // Typed in another app: taken, and checked again.
        let (taken, share) = reconcile(Shared::Licence(other.clone()), Some(mine.clone()));
        assert!(!share);
        let taken = taken.unwrap();
        assert_eq!(taken.licence, other);
        assert!(taken.answer.is_none());
        assert!(check_due(&taken, now));
        assert_eq!(
            reconcile(Shared::Licence(other.clone()), None)
                .0
                .map(|s| s.licence),
            Some(other)
        );
        // Removed in another app: removed here too.
        assert_eq!(
            reconcile(Shared::Removed, Some(mine.clone())),
            (None, false)
        );
        // Saved before the shared file existed: shared with the others.
        assert_eq!(
            reconcile(Shared::Missing, Some(mine.clone())),
            (Some(mine), true)
        );
        assert_eq!(reconcile(Shared::Missing, None), (None, false));
    }
}
