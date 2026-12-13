//! A provider's several keys: requests go with the first that is not resting, and a key that reaches its limit, or
//! is refused, rests for a while as the next one takes over. Several accounts' keys let work go on when one runs out.
//!
//! Requests stay on one key until it is stopped: a provider's prompt cache is kept per key, and moving on loses it.
//! Rests are kept for the whole process, since the config, and with it [`ProviderConfig`], is built anew on changes;
//! they are known by the provider and a hash of the key, never the key itself. A request that succeeds lifts its
//! key's rest, so the first key is used again as soon as it works.

use std::collections::{BTreeMap, HashMap};
use std::hash::{Hash, Hasher};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::{ProviderConfig, ProviderError};

/// How long a key rests after a rate limit that names no wait: such limits pass within a minute or so.
const SHORT_REST: Duration = Duration::from_secs(60);
/// How long a key rests when its quota or credit is spent, or the provider refused it.
const LONG_REST: Duration = Duration::from_secs(60 * 60);

/// Words of an error saying a key's quota or credit is spent rather than that it went too fast.
const SPENT: [&str; 7] = [
    "insufficient_quota",
    "quota",
    "credit",
    "balance",
    "billing",
    "budget",
    "usage limit",
];
/// Words naming a short window, which a limit with "quota" in it may still be ("… per minute").
const SHORT_WINDOW: [&str; 5] = ["per second", "per minute", "per min", " rpm", " tpm"];

type Resting = HashMap<u64, Instant>;

fn resting() -> &'static Mutex<Resting> {
    static RESTING: OnceLock<Mutex<Resting>> = OnceLock::new();
    RESTING.get_or_init(Default::default)
}

/// The header sets of `cfg`'s keys, in the order they are tried.
pub(crate) fn sets(cfg: &ProviderConfig) -> Vec<&BTreeMap<String, String>> {
    std::iter::once(&cfg.headers).chain(&cfg.spares).collect()
}

/// The key to start with: the first not resting, else the one whose rest ends first.
pub(crate) fn first(id: &str, sets: &[&BTreeMap<String, String>]) -> usize {
    let now = Instant::now();
    let Ok(r) = resting().lock() else { return 0 };
    let until = |h: &BTreeMap<String, String>| r.get(&known(id, h)).copied().filter(|u| *u > now);
    let all = || sets.iter().enumerate();
    all()
        .find(|(_, h)| until(h).is_none())
        .or_else(|| all().min_by_key(|(_, h)| until(h)))
        .map_or(0, |(i, _)| i)
}

/// The next key after `at` that is not resting, if any.
pub(crate) fn next(id: &str, sets: &[&BTreeMap<String, String>], at: usize) -> Option<usize> {
    let now = Instant::now();
    let r = resting().lock().ok()?;
    let after = sets.iter().enumerate().skip(at + 1);
    let before = sets.iter().enumerate().take(at);
    after
        .chain(before)
        .find(|(_, h)| r.get(&known(id, h)).is_none_or(|u| *u <= now))
        .map(|(i, _)| i)
}

/// How long the key that got `err` should rest, if the error is about the key: a limit, a spent quota, a refusal.
/// `retry_after` is the wait the provider named.
pub(crate) fn rest_for(err: &ProviderError, retry_after: Option<Duration>) -> Option<Duration> {
    match err {
        ProviderError::Auth { .. } => Some(LONG_REST),
        ProviderError::Http { status: 402, .. } => Some(LONG_REST),
        ProviderError::Http {
            status: 429,
            message,
        } => Some(retry_after.unwrap_or_else(|| {
            let m = message.to_lowercase();
            if SPENT.iter().any(|w| m.contains(w)) && !SHORT_WINDOW.iter().any(|w| m.contains(w)) {
                LONG_REST
            } else {
                SHORT_REST
            }
        })),
        _ => None,
    }
}

/// Lets the key of `headers` rest for `long`.
pub(crate) fn rest(id: &str, headers: &BTreeMap<String, String>, long: Duration) {
    if let Ok(mut r) = resting().lock() {
        let until = Instant::now() + long;
        let e = r.entry(known(id, headers)).or_insert(until);
        *e = (*e).max(until);
    }
}

/// The key of `headers` worked: it rests no more.
pub(crate) fn worked(id: &str, headers: &BTreeMap<String, String>) {
    if let Ok(mut r) = resting().lock() {
        if !r.is_empty() {
            r.remove(&known(id, headers));
        }
    }
}

/// The last four characters of the key in `headers`, to tell keys apart in a message without showing them.
pub(crate) fn hint(headers: &BTreeMap<String, String>) -> String {
    let key = crate::secrets(headers).into_iter().next().unwrap_or("");
    let tail: Vec<char> = key.chars().rev().take(4).collect();
    if key.chars().count() > 8 {
        format!("…{}", tail.into_iter().rev().collect::<String>())
    } else {
        "…".into()
    }
}

/// How a key is known in the rests: its provider and a hash of the headers that carry it.
fn known(id: &str, headers: &BTreeMap<String, String>) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    id.hash(&mut h);
    for v in crate::secrets(headers) {
        v.hash(&mut h);
    }
    h.finish()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::ApiType;

    fn http(status: u16, message: &str) -> ProviderError {
        ProviderError::Http {
            status,
            message: message.into(),
        }
    }

    #[test]
    fn a_spent_quota_rests_longer_than_a_rate_limit() {
        assert_eq!(
            rest_for(&http(429, "Rate limit reached"), None),
            Some(SHORT_REST)
        );
        assert_eq!(
            rest_for(
                &http(429, "You exceeded your current quota (insufficient_quota)"),
                None
            ),
            Some(LONG_REST)
        );
        assert_eq!(
            rest_for(
                &http(429, "Quota exceeded for quota metric 'tokens per minute'"),
                None
            ),
            Some(SHORT_REST)
        );
        let named = Some(Duration::from_secs(7));
        assert_eq!(rest_for(&http(429, "quota"), named), named);
        assert_eq!(rest_for(&http(402, "no credit"), None), Some(LONG_REST));
        assert_eq!(rest_for(&http(500, "overloaded"), None), None);
        assert_eq!(rest_for(&ProviderError::Network("x".into()), None), None);
    }

    #[test]
    fn a_resting_key_is_skipped_until_it_works_again() {
        let cfg = ProviderConfig::with_keys(
            "keys-test",
            ApiType::Chat,
            "http://x",
            &["sk-first-0000000001".into(), "sk-second-000000002".into()],
        );
        let sets = sets(&cfg);
        let [one, two] = sets[..] else { panic!() };
        assert_eq!(first("keys-test", &sets), 0);
        rest("keys-test", one, Duration::from_secs(60));
        assert_eq!(first("keys-test", &sets), 1);
        assert_eq!(next("keys-test", &sets, 1), None);
        // Another provider with the same key is its own.
        assert_eq!(first("keys-other", &sets), 0);
        worked("keys-test", one);
        assert_eq!(first("keys-test", &sets), 0);
        assert_eq!(next("keys-test", &sets, 0), Some(1));
        assert_eq!(hint(two), "…0002");
    }
}
