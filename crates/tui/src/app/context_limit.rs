//! `/context-limit`: the most context a conversation builds up before it is compacted, a setting codezal keeps
//! beside its config file, as the desktop app's settings pick it too.

use super::*;

const KEY: &str = "contextLimit";

/// What `/context-limit` was given: a number of tokens, written `200000`, `200k` or `1m`; `off`, `window` or
/// `default` for the model's own window; `None` when it is neither.
pub(super) fn parse(arg: &str) -> Option<Value> {
    let a = arg.trim().to_lowercase().replace(['_', ','], "");
    if matches!(a.as_str(), "off" | "window" | "default" | "none") {
        return Some(Value::Null);
    }
    let (digits, times) = match a.strip_suffix('k') {
        Some(d) => (d, 1_000.0),
        None => match a.strip_suffix('m') {
            Some(d) => (d, 1_000_000.0),
            None => (a.as_str(), 1.0),
        },
    };
    let n = digits.parse::<f64>().ok().filter(|n| *n > 0.0)?;
    Some(json!((n * times).round() as u64))
}

/// A number of tokens as `/context-limit` says it.
pub(super) fn tokens(n: u64) -> String {
    if n >= 1_000_000 && n.is_multiple_of(1_000_000) {
        format!("{}M", n / 1_000_000)
    } else if n.is_multiple_of(1_000) {
        format!("{}K", n / 1_000)
    } else {
        n.to_string()
    }
}

/// The setting as codezal's answer to `_codezal/settings` gives it, in words.
fn said(v: &Value) -> String {
    let row = &v[KEY];
    let limit = row["value"]
        .as_u64()
        .map_or_else(|| "the model's window".to_string(), tokens);
    if row["fixed"].as_bool().unwrap_or(false) {
        format!("context limit: {limit} (set in config.json, which wins; change it there)")
    } else {
        format!("context limit: {limit}")
    }
}

impl App {
    /// Shows the context limit, or with `arg`, picks it.
    pub(super) async fn context_limit(&mut self, arg: String) {
        let answer = if arg.is_empty() {
            self.client.request(method::SETTINGS, json!({})).await
        } else {
            let Some(value) = parse(&arg) else {
                self.error("usage: /context-limit <tokens, as 200k or 1m> or /context-limit off");
                return;
            };
            self.client
                .request(method::SETTINGS_SET, json!({"key": KEY, "value": value}))
                .await
        };
        match answer {
            Ok(v) => self.info(said(&v)),
            Err(e) => self.error(error_text(&e)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_limit_is_written_in_tokens_thousands_or_millions() {
        assert_eq!(parse("200000"), Some(json!(200_000)));
        assert_eq!(parse("200k"), Some(json!(200_000)));
        assert_eq!(parse("1.5M"), Some(json!(1_500_000)));
        assert_eq!(parse("200_000"), Some(json!(200_000)));
        assert_eq!(parse("off"), Some(Value::Null));
        assert_eq!(parse("lots"), None);
        assert_eq!(parse("-5k"), None);
        assert_eq!(tokens(200_000), "200K");
        assert_eq!(tokens(1_000_000), "1M");
        assert_eq!(
            said(&json!({KEY: {"value": null, "fixed": false}})),
            "context limit: the model's window"
        );
        assert!(said(&json!({KEY: {"value": 300000, "fixed": true}}))
            .contains("300K (set in config.json"));
    }
}
