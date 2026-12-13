//! Keys taken out of error text. A provider's error body can echo the request back, its headers or its address
//! included (a key in `?key=`, an `Authorization` header quoted in a message), and an error's text goes to the
//! person's screen, the log and the session's notes. The key a request was sent with is masked wherever it shows;
//! other strings are masked when they have the documented prefix of a known kind of key or token. There is no guess
//! by length alone, so a commit hash or a file name stays readable.
//!
//! The shapes are simple (a prefix, then characters of a set), so they are matched here by hand rather than with
//! a regular expression engine, which the desktop app, built on this crate, would otherwise have to carry.

/// What a masked key is replaced with.
pub const MASK: &str = "•••";

/// The shortest header value treated as a secret when it shows in an error: shorter values (`2023-06-01`, a
/// session id's few characters) are not keys and are too common to replace.
const SHORTEST_KNOWN: usize = 12;

/// A kind of key: its prefix, the characters after it, and how many of them it has at least.
struct Shape {
    prefix: &'static str,
    body: fn(char) -> bool,
    least: usize,
    /// Exactly `least` characters, then no more of the set (an AWS key id has a fixed length).
    exact: bool,
}

fn alnum(c: char) -> bool {
    c.is_ascii_alphanumeric()
}
fn alnum_dash(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '-'
}
fn alnum_under(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}
fn alnum_dot(c: char) -> bool {
    alnum_dash(c) || c == '.'
}
fn upper_digit(c: char) -> bool {
    c.is_ascii_uppercase() || c.is_ascii_digit()
}

const SHAPES: &[Shape] = &[
    // OpenAI, Anthropic (`sk-ant-`), OpenRouter (`sk-or-`), DeepSeek and others of that form.
    Shape {
        prefix: "sk-",
        body: alnum_dash,
        least: 8,
        exact: false,
    },
    // A JSON web token: three parts with dots between them (checked after the match).
    Shape {
        prefix: "eyJ",
        body: alnum_dot,
        least: 20,
        exact: false,
    },
    // Google: an API key, an OAuth access token.
    Shape {
        prefix: "AIza",
        body: alnum_dash,
        least: 35,
        exact: false,
    },
    Shape {
        prefix: "ya29.",
        body: alnum_dot,
        least: 10,
        exact: false,
    },
    // GitHub: classic and fine-grained tokens.
    Shape {
        prefix: "ghp_",
        body: alnum,
        least: 20,
        exact: false,
    },
    Shape {
        prefix: "gho_",
        body: alnum,
        least: 20,
        exact: false,
    },
    Shape {
        prefix: "ghu_",
        body: alnum,
        least: 20,
        exact: false,
    },
    Shape {
        prefix: "ghs_",
        body: alnum,
        least: 20,
        exact: false,
    },
    Shape {
        prefix: "ghr_",
        body: alnum,
        least: 20,
        exact: false,
    },
    Shape {
        prefix: "github_pat_",
        body: alnum_under,
        least: 20,
        exact: false,
    },
    // Groq, xAI.
    Shape {
        prefix: "gsk_",
        body: alnum,
        least: 20,
        exact: false,
    },
    Shape {
        prefix: "xai-",
        body: alnum_dash,
        least: 20,
        exact: false,
    },
    // AWS access key ids, lasting and temporary.
    Shape {
        prefix: "AKIA",
        body: upper_digit,
        least: 16,
        exact: true,
    },
    Shape {
        prefix: "ASIA",
        body: upper_digit,
        least: 16,
        exact: true,
    },
];

/// Names a key goes by in an address's query, after `?` or `&` and before `=`.
const QUERY_NAMES: &[&str] = &[
    "key",
    "api_key",
    "api-key",
    "apikey",
    "access_token",
    "access-token",
    "token",
];

/// `text` with every value of `known` (the secrets a request carried) and every string shaped like a key masked.
pub fn mask(text: &str, known: &[&str]) -> String {
    let mut out = text.to_string();
    for k in known {
        // A header value such as `Bearer sk-…` is masked whole and, as the key alone, after its scheme.
        for value in [*k, k.rsplit(' ').next().unwrap_or(k)] {
            if value.len() >= SHORTEST_KNOWN && out.contains(value) {
                out = out.replace(value, MASK);
            }
        }
    }
    shapes(&out)
}

/// The length in bytes of the run of `body` characters at the start of `s`.
fn run(s: &str, body: fn(char) -> bool) -> (usize, usize) {
    let mut bytes = 0;
    let mut chars = 0;
    for c in s.chars() {
        if !body(c) {
            break;
        }
        bytes += c.len_utf8();
        chars += 1;
    }
    (bytes, chars)
}

/// What a key starting at the front of `rest` spans, in bytes, with what stays visible before it; `before` is the
/// character ahead of it, if any.
fn key_at(rest: &str, before: Option<char>) -> Option<(usize, usize)> {
    let starts_word = before.is_none_or(|c| !(c.is_ascii_alphanumeric() || c == '_'));
    if starts_word {
        for s in SHAPES {
            let Some(after) = rest.strip_prefix(s.prefix) else {
                continue;
            };
            let (bytes, chars) = run(after, s.body);
            let long_enough = if s.exact {
                chars == s.least
            } else {
                chars >= s.least
            };
            if !long_enough || (s.prefix == "eyJ" && after[..bytes].matches('.').count() < 2) {
                continue;
            }
            return Some((0, s.prefix.len() + bytes));
        }
        // `Bearer <token>`, in any case.
        if rest.len() > 7 && rest.is_char_boundary(6) && rest[..6].eq_ignore_ascii_case("bearer") {
            let gap = rest[6..].len() - rest[6..].trim_start().len();
            if gap > 0 {
                let token = &rest[6 + gap..];
                let (bytes, chars) = run(token, |c| {
                    c.is_ascii_alphanumeric() || "._~+/=-".contains(c)
                });
                if chars >= 8 {
                    return Some((0, 6 + gap + bytes));
                }
            }
        }
    }
    // `?key=…` or `&access_token=…`: the name stays, to tell where the key was.
    if let Some(query) = rest.strip_prefix(['?', '&']) {
        for name in QUERY_NAMES {
            let Some(head) = query.get(..name.len()) else {
                continue;
            };
            if head.eq_ignore_ascii_case(name) && query[name.len()..].starts_with('=') {
                let shown = 1 + name.len() + 1;
                let (bytes, _) = run(&rest[shown..], |c| {
                    c != '&' && !c.is_whitespace() && c != ')'
                });
                if bytes > 0 {
                    return Some((shown, shown + bytes));
                }
            }
        }
    }
    None
}

/// `text` with each string shaped like a key replaced by [`MASK`].
fn shapes(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut before = None;
    let mut i = 0;
    while let Some(rest) = text.get(i..).filter(|r| !r.is_empty()) {
        if let Some((shown, end)) = key_at(rest, before) {
            out.push_str(&rest[..shown]);
            out.push_str(MASK);
            i += end;
            before = Some('•');
            continue;
        }
        let Some(c) = rest.chars().next() else { break };
        out.push(c);
        before = Some(c);
        i += c.len_utf8();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_key_a_request_carried_is_masked_however_it_looks() {
        let key = "plain-gateway-key-0123456789";
        let text = format!("invalid credentials: {key} (header Bearer {key})");
        let out = mask(&text, &[&format!("Bearer {key}"), "2023-06-01"]);
        assert!(!out.contains(key), "{out}");
        assert_eq!(out, "invalid credentials: ••• (header •••)");
    }

    #[test]
    fn known_kinds_of_keys_are_masked() {
        for secret in [
            "sk-ant-api03-abcdefghijklmnop",
            "sk-or-v1-0123456789abcdef",
            "AIzaSyA1234567890abcdefghijklmnopqrstuv",
            "ghp_0123456789abcdefghijABCDEFGHIJ",
            "github_pat_0123456789abcdefghij_xyz",
            "gsk_0123456789abcdefghijKLMN",
            "xai-0123456789abcdefghijKLMN",
            "AKIAIOSFODNN7EXAMPLE",
            "ya29.a0AfH6SMBxyz0123",
            "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIn0.c2lnbmF0dXJl",
        ] {
            let out = mask(&format!("rejected: {secret} today"), &[]);
            assert_eq!(out, "rejected: ••• today", "{secret}");
        }
    }

    #[test]
    fn a_key_in_an_address_keeps_its_name() {
        let out = mask(
            "error sending request for url (https://h/v1/models?alt=sse&key=abc123&x=1)",
            &[],
        );
        assert_eq!(
            out,
            "error sending request for url (https://h/v1/models?alt=sse&key=•••&x=1)"
        );
    }

    #[test]
    fn ordinary_text_stays_as_it_is() {
        let text = "model gpt-4o not found; commit 3f9a1c2d4e5b6a7c8d9e0f1a2b3c4d5e6f7a8b9c, file task-list.md, disk-encryption-keys";
        assert_eq!(mask(text, &["short"]), text);
    }
}
