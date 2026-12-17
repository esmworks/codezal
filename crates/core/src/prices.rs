//! What models cost, to tell what a session has cost, how much context each takes, to compact in time, and what
//! each reads besides text, to send it only what it reads.
//!
//! Prices come with codezal ([`EMBEDDED`], made from models.dev's list when the release was cut), so a session's
//! cost is known without asking anything over the network. `codezal prices update` fetches the list anew into
//! `<home>/prices.json`, which is read in its place when it is there; a price in `config.json` (`prices`) beats
//! both, for a model no list has or one sold at another rate. Prices are US dollars per million tokens.
//!
//! What is left out: prices that depend on something other than the size of the request (audio, reasoning
//! billed apart from output, batch rates), and what a provider's own web search costs.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::catalog::KNOWN;

/// The list `codezal prices update` reads by default.
pub const SOURCE: &str = "https://models.dev/api.json";

/// The prices codezal was released with, made by `codezal prices update --out crates/core/src/prices.json`.
pub const EMBEDDED: &str = include_str!("prices.json");

pub const FILE: &str = "prices.json";

/// What a model's tokens cost, per million.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct Rates {
    pub input: f64,
    pub output: f64,
    /// Input read from the provider's cache; the input price when missing.
    #[serde(default, alias = "cacheRead", skip_serializing_if = "Option::is_none")]
    pub cache_read: Option<f64>,
    /// Input written to the provider's cache; the input price when missing.
    #[serde(default, alias = "cacheWrite", skip_serializing_if = "Option::is_none")]
    pub cache_write: Option<f64>,
}

/// A model's price: its rates, and other rates for requests above a size.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Price {
    #[serde(flatten)]
    pub rates: Rates,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tiers: Vec<Tier>,
}

/// Rates for requests of more than `above` input tokens.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Tier {
    pub above: u64,
    #[serde(flatten)]
    pub rates: Rates,
}

/// The tokens of one model call, as providers report them: `input` counts the cached ones too.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Tokens {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    /// The writes were asked kept for an hour, which costs twice the input price rather than a quarter more.
    pub hour: bool,
}

impl Price {
    /// What `t` cost, in dollars.
    pub fn cost(&self, t: Tokens) -> f64 {
        let rates = self
            .tiers
            .iter()
            .filter(|tier| t.input > tier.above)
            .max_by_key(|tier| tier.above)
            .map_or(&self.rates, |tier| &tier.rates);
        let fresh = t.input.saturating_sub(t.cache_read + t.cache_write);
        let per = |n: u64, rate: f64| n as f64 * rate / 1e6;
        per(fresh, rates.input)
            + per(t.cache_read, rates.cache_read.unwrap_or(rates.input))
            + per(
                t.cache_write,
                if t.hour {
                    rates.input * 2.0
                } else {
                    rates.cache_write.unwrap_or(rates.input)
                },
            )
            + per(t.output, rates.output)
    }
}

/// A list of prices as codezal keeps it: by provider, then by model.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PriceFile {
    /// Where the list came from.
    #[serde(default)]
    pub source: String,
    /// The day it was fetched.
    #[serde(default)]
    pub fetched: String,
    #[serde(default)]
    pub providers: BTreeMap<String, BTreeMap<String, Price>>,
    /// Context windows in tokens, by provider, then by model.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub windows: BTreeMap<String, BTreeMap<String, u64>>,
    /// What each model reads (`text`, `image`, `pdf`, …), as models.dev lists it, by provider, then by model.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub inputs: BTreeMap<String, BTreeMap<String, Vec<String>>>,
}

impl PriceFile {
    /// The prices of `providers`, each an id with the address codezal sends requests to, in models.dev's list,
    /// which is a map of providers, each with its `api` address and a map of `models` that may have a `cost`.
    /// A provider is found there by its address before its id: one company's plans can share an id-like name and
    /// differ in price, as a subscription's endpoint does from the metered one.
    pub fn from_models_dev(
        api: &Value,
        providers: &[(&str, &str)],
        source: &str,
        fetched: &str,
    ) -> PriceFile {
        let same = |a: &str, b: &str| a.trim_end_matches('/') == b.trim_end_matches('/');
        let mut out = BTreeMap::new();
        let mut windows = BTreeMap::new();
        let mut inputs = BTreeMap::new();
        for &(id, base_url) in providers {
            let entry = api
                .as_object()
                .into_iter()
                .flatten()
                .map(|(_, p)| p)
                .find(|p| {
                    p.get("api")
                        .and_then(Value::as_str)
                        .is_some_and(|a| same(a, base_url))
                })
                .or_else(|| api.get(id));
            let Some(models) = entry
                .and_then(|p| p.get("models"))
                .and_then(Value::as_object)
            else {
                continue;
            };
            let prices: BTreeMap<String, Price> = models
                .iter()
                .filter_map(|(model, m)| Some((model.clone(), models_dev_price(m.get("cost")?)?)))
                .collect();
            if !prices.is_empty() {
                out.insert(id.to_string(), prices);
            }
            let sizes: BTreeMap<String, u64> = models
                .iter()
                .filter_map(|(model, m)| {
                    Some((model.clone(), m.pointer("/limit/context")?.as_u64()?))
                })
                .filter(|&(_, n)| n > 0)
                .collect();
            if !sizes.is_empty() {
                windows.insert(id.to_string(), sizes);
            }
            let reads: BTreeMap<String, Vec<String>> = models
                .iter()
                .filter_map(|(model, m)| {
                    let kinds = m.pointer("/modalities/input")?.as_array()?;
                    let kinds = kinds
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect();
                    Some((model.clone(), kinds))
                })
                .collect();
            if !reads.is_empty() {
                inputs.insert(id.to_string(), reads);
            }
        }
        PriceFile {
            source: source.into(),
            fetched: fetched.into(),
            providers: out,
            windows,
            inputs,
        }
    }

    fn count(&self) -> usize {
        self.providers.values().map(BTreeMap::len).sum()
    }
}

/// One model's `cost` in models.dev's list. Tiers by the size of the request are kept; others are not, as
/// nothing here says which would apply.
fn models_dev_price(cost: &Value) -> Option<Price> {
    let rates = |v: &Value| -> Option<Rates> {
        Some(Rates {
            input: v.get("input")?.as_f64()?,
            output: v.get("output")?.as_f64()?,
            cache_read: v.get("cache_read").and_then(Value::as_f64),
            cache_write: v.get("cache_write").and_then(Value::as_f64),
        })
    };
    let mut tiers: Vec<Tier> = cost
        .get("tiers")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|t| t.pointer("/tier/type").and_then(Value::as_str) == Some("context"))
        .filter_map(|t| {
            Some(Tier {
                above: t.pointer("/tier/size")?.as_u64()?,
                rates: rates(t)?,
            })
        })
        .collect();
    // The older way of writing the one tier most models have.
    if tiers.is_empty() {
        if let Some(r) = cost.get("context_over_200k").and_then(rates) {
            tiers.push(Tier {
                above: 200_000,
                rates: r,
            });
        }
    }
    tiers.sort_by_key(|t| t.above);
    Some(Price {
        rates: rates(cost)?,
        tiers,
    })
}

/// The prices in use: the config's, then the fetched list's, then the ones codezal came with.
#[derive(Debug, Clone, Default)]
pub struct Prices {
    /// By `provider::model` or a bare model id, from `config.json`.
    overrides: BTreeMap<String, Price>,
    /// Newest first.
    lists: Vec<PriceFile>,
}

impl Prices {
    pub fn new(overrides: BTreeMap<String, Price>, lists: Vec<PriceFile>) -> Prices {
        Prices { overrides, lists }
    }

    /// The prices for the engine: `overrides` from the config, `<home>/prices.json` when it can be read, and the
    /// embedded list.
    pub fn load(home: &Path, overrides: BTreeMap<String, Price>) -> Prices {
        let mut lists = Vec::new();
        let path = home.join(FILE);
        match std::fs::read_to_string(&path) {
            Ok(text) => match serde_json::from_str::<PriceFile>(&text) {
                Ok(f) => lists.push(f),
                Err(e) => tracing::warn!(
                    "{}: {e}; using the prices codezal came with",
                    path.display()
                ),
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => tracing::warn!("{}: {e}", path.display()),
        }
        match embedded() {
            Ok(f) => lists.push(f),
            Err(e) => tracing::error!("the price list codezal came with does not parse: {e}"),
        }
        Prices { overrides, lists }
    }

    /// The price of `model` at provider `provider`. A model of a provider no list has (a proxy, a gateway of
    /// one's own) takes the price the providers codezal knows list it at, in the order they are known.
    pub fn find(&self, provider: Option<&str>, model: &str) -> Option<&Price> {
        if let Some(p) = provider {
            if let Some(price) = self.overrides.get(&crate::qualify(p, model)) {
                return Some(price);
            }
        }
        if let Some(price) = self.overrides.get(model) {
            return Some(price);
        }
        if let Some(p) = provider {
            if let Some(price) = self
                .lists
                .iter()
                .find_map(|l| l.providers.get(p)?.get(model))
            {
                return Some(price);
            }
        }
        self.lists
            .iter()
            .find_map(|l| KNOWN.iter().find_map(|k| l.providers.get(k.id)?.get(model)))
    }

    /// The context window of `model` at provider `provider`, when a list has it; found as [`Prices::find`] finds
    /// a price.
    pub fn window(&self, provider: Option<&str>, model: &str) -> Option<u64> {
        if let Some(p) = provider {
            if let Some(&n) = self.lists.iter().find_map(|l| l.windows.get(p)?.get(model)) {
                return Some(n);
            }
        }
        self.lists
            .iter()
            .find_map(|l| KNOWN.iter().find_map(|k| l.windows.get(k.id)?.get(model)))
            .copied()
    }

    /// Whether `model` at provider `provider` reads PDFs, when a list says what it reads; found as
    /// [`Prices::find`] finds a price.
    pub fn reads_pdf(&self, provider: Option<&str>, model: &str) -> Option<bool> {
        let kinds = provider
            .and_then(|p| self.lists.iter().find_map(|l| l.inputs.get(p)?.get(model)))
            .or_else(|| {
                self.lists
                    .iter()
                    .find_map(|l| KNOWN.iter().find_map(|k| l.inputs.get(k.id)?.get(model)))
            })?;
        Some(kinds.iter().any(|k| k == "pdf"))
    }

    /// What a call of `model` at `provider` cost, when its price is known.
    pub fn cost(&self, provider: Option<&str>, model: &str, t: Tokens) -> Option<f64> {
        Some(self.find(provider, model)?.cost(t))
    }
}

/// The list codezal came with.
pub fn embedded() -> Result<PriceFile, serde_json::Error> {
    serde_json::from_str(EMBEDDED)
}

/// What `codezal prices update` did.
pub struct Updated {
    pub path: PathBuf,
    pub models: usize,
}

/// Fetches models.dev's list (or reads it from a file) from `from`, keeps the providers codezal knows, and
/// writes it to `out`.
pub async fn update(from: &str, out: &Path) -> Result<Updated> {
    let text = if Path::new(from).is_file() {
        std::fs::read_to_string(from).with_context(|| format!("reading {from}"))?
    } else {
        let resp = codezal_providers::http_client()
            .get(from)
            .send()
            .await
            .with_context(|| format!("fetching {from}"))?;
        if !resp.status().is_success() {
            bail!("fetching {from}: {}", resp.status());
        }
        resp.text()
            .await
            .with_context(|| format!("reading {from}"))?
    };
    let api: Value = serde_json::from_str(&text).with_context(|| format!("reading {from}"))?;
    let providers: Vec<(&str, &str)> = KNOWN.iter().map(|k| (k.id, k.base_url)).collect();
    let fetched = chrono::Utc::now().format("%Y-%m-%d").to_string();
    let file = PriceFile::from_models_dev(&api, &providers, from, &fetched);
    if file.count() == 0 {
        bail!("{from} has no prices for the providers codezal knows");
    }
    if let Some(dir) = out.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = out.with_extension(format!("json.{}.tmp", std::process::id()));
    std::fs::write(&tmp, format!("{:#}\n", serde_json::to_value(&file)?))
        .with_context(|| format!("writing {}", tmp.display()))?;
    std::fs::rename(&tmp, out).with_context(|| format!("writing {}", out.display()))?;
    Ok(Updated {
        path: out.to_path_buf(),
        models: file.count(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn price(input: f64, output: f64, cr: Option<f64>, cw: Option<f64>) -> Price {
        Price {
            rates: Rates {
                input,
                output,
                cache_read: cr,
                cache_write: cw,
            },
            tiers: vec![],
        }
    }

    #[test]
    fn a_call_costs_its_fresh_cached_and_written_input_and_its_output() {
        let p = price(2.0, 10.0, Some(0.1), Some(2.5));
        // 1M input of which 600k read from the cache and 100k written to it, and 100k out.
        let t = Tokens {
            input: 1_000_000,
            output: 100_000,
            cache_read: 600_000,
            cache_write: 100_000,
            hour: false,
        };
        let want = 0.3 * 2.0 + 0.6 * 0.1 + 0.1 * 2.5 + 0.1 * 10.0;
        assert!((p.cost(t) - want).abs() < 1e-9, "{}", p.cost(t));
        // Written for an hour: twice the input price.
        let hour = Tokens { hour: true, ..t };
        let want = 0.3 * 2.0 + 0.6 * 0.1 + 0.1 * 4.0 + 0.1 * 10.0;
        assert!((p.cost(hour) - want).abs() < 1e-9, "{}", p.cost(hour));
        // Cache prices missing: the input price.
        let plain = price(2.0, 10.0, None, None);
        assert!((plain.cost(t) - (0.9 * 2.0 + 0.1 * 2.0 + 1.0)).abs() < 1e-9);
    }

    #[test]
    fn a_large_request_is_charged_at_its_tier() {
        let api = json!({"anthropic": {"models": {
            "small": {"cost": {"input": 0.1, "output": 0.5, "cache_read": 0.01,
                "tiers": [{"input": 0.5, "output": 2.5, "tier": {"type": "context", "size": 100000}}]}},
            "old": {"cost": {"input": 1, "output": 2, "context_over_200k": {"input": 2, "output": 4}}},
            "free": {"name": "no cost given"}
        }}, "elsewhere": {"models": {"x": {"cost": {"input": 1, "output": 1}}}}});
        let f = PriceFile::from_models_dev(
            &api,
            &[("anthropic", "https://a"), ("missing", "https://m")],
            "test",
            "2026-12-04",
        );
        assert_eq!(f.providers.len(), 1);
        let models = &f.providers["anthropic"];
        assert_eq!(models.len(), 2, "{models:?}");
        let small = &models["small"];
        let at = |input| {
            small.cost(Tokens {
                input,
                output: 1_000_000,
                ..Default::default()
            })
        };
        assert!((at(100_000) - (0.01 + 0.5)).abs() < 1e-9, "{}", at(100_000));
        assert!((at(100_001) - (100_001.0 * 0.5 / 1e6 + 2.5)).abs() < 1e-9);
        assert_eq!(models["old"].tiers[0].above, 200_000);
    }

    #[test]
    fn a_provider_is_found_by_its_address_before_its_id() {
        let api = json!({
            "plan": {"api": "https://x.example/coding/v4/", "models": {"m": {"cost": {"input": 0, "output": 0}}}},
            "x": {"api": "https://x.example/v4", "models": {"m": {"cost": {"input": 1, "output": 3}}}}
        });
        let f = PriceFile::from_models_dev(
            &api,
            &[
                ("x", "https://x.example/coding/v4"),
                ("other", "https://x.example/v4"),
            ],
            "test",
            "2026-12-04",
        );
        assert_eq!(f.providers["x"]["m"].rates.output, 0.0);
        assert_eq!(f.providers["other"]["m"].rates.output, 3.0);
    }

    #[test]
    fn context_windows_are_read_for_every_model_and_found_like_prices() {
        let api = json!({"anthropic": {"api": "https://a.example", "models": {
            "priced": {"cost": {"input": 1, "output": 2}, "limit": {"context": 1000000, "output": 64000}},
            "free": {"limit": {"context": 128000}},
            "unknown": {"cost": {"input": 1, "output": 2}, "limit": {"context": 0}}
        }}});
        let f = PriceFile::from_models_dev(
            &api,
            &[("anthropic", "https://a.example")],
            "test",
            "2026-12-05",
        );
        assert_eq!(
            f.windows["anthropic"],
            BTreeMap::from([("free".into(), 128_000), ("priced".into(), 1_000_000)])
        );
        let older = PriceFile {
            windows: BTreeMap::from([(
                "openrouter".into(),
                BTreeMap::from([("free".into(), 64_000), ("only-here".into(), 32_000)]),
            )]),
            ..Default::default()
        };
        let p = Prices::new(BTreeMap::new(), vec![f, older]);
        assert_eq!(p.window(Some("anthropic"), "priced"), Some(1_000_000));
        assert_eq!(p.window(Some("openrouter"), "free"), Some(64_000));
        assert_eq!(p.window(Some("openrouter"), "only-here"), Some(32_000));
        // A provider no list has takes the window a known provider lists the model with.
        assert_eq!(p.window(Some("my-proxy"), "free"), Some(128_000));
        assert_eq!(p.window(None, "priced"), Some(1_000_000));
        assert_eq!(p.window(Some("anthropic"), "unknown"), None);
    }

    #[test]
    fn what_a_model_reads_is_kept_and_found_like_prices() {
        let api = json!({"opencode-go": {"api": "https://go.example/v1", "models": {
            "reads-pdf": {"modalities": {"input": ["text", "image", "pdf"], "output": ["text"]}},
            "text-only": {"modalities": {"input": ["text"], "output": ["text"]}},
            "unlisted": {"limit": {"context": 1000}}
        }}});
        let f = PriceFile::from_models_dev(
            &api,
            &[("opencode-go", "https://go.example/v1")],
            "test",
            "2026-12-09",
        );
        assert_eq!(f.inputs["opencode-go"].len(), 2);
        // A list fetched before inputs were kept has none; the next list is asked.
        let p = Prices::new(BTreeMap::new(), vec![PriceFile::default(), f]);
        assert_eq!(p.reads_pdf(Some("opencode-go"), "reads-pdf"), Some(true));
        assert_eq!(p.reads_pdf(Some("opencode-go"), "text-only"), Some(false));
        assert_eq!(p.reads_pdf(Some("opencode-go"), "unlisted"), None);
        // A provider no list has takes what a known provider lists the model with.
        assert_eq!(p.reads_pdf(Some("my-proxy"), "reads-pdf"), Some(true));
    }

    #[test]
    fn the_config_beats_the_lists_and_an_unknown_provider_takes_a_known_ones_price() {
        let mut list = PriceFile::default();
        list.providers.insert(
            "anthropic".into(),
            BTreeMap::from([("m".into(), price(1.0, 1.0, None, None))]),
        );
        list.providers.insert(
            "openrouter".into(),
            BTreeMap::from([("m".into(), price(9.0, 9.0, None, None))]),
        );
        let older = PriceFile {
            providers: BTreeMap::from([(
                "anthropic".into(),
                BTreeMap::from([
                    ("m".into(), price(5.0, 5.0, None, None)),
                    ("gone".into(), price(3.0, 3.0, None, None)),
                ]),
            )]),
            ..Default::default()
        };
        let overrides = BTreeMap::from([
            ("proxy::m".into(), price(7.0, 7.0, None, None)),
            ("custom".into(), price(4.0, 4.0, None, None)),
        ]);
        let p = Prices::new(overrides, vec![list, older]);
        let input = |provider, model| p.find(provider, model).map(|p| p.rates.input);
        assert_eq!(input(Some("proxy"), "m"), Some(7.0));
        assert_eq!(input(Some("openrouter"), "m"), Some(9.0));
        // The newer list wins; a model only the older one has is still found.
        assert_eq!(input(Some("anthropic"), "m"), Some(1.0));
        assert_eq!(input(Some("anthropic"), "gone"), Some(3.0));
        // A provider no list has: the first known provider listing the model.
        assert_eq!(input(Some("fake"), "m"), Some(1.0));
        assert_eq!(input(Some("fake"), "custom"), Some(4.0));
        assert_eq!(input(Some("fake"), "unknown"), None);
    }

    #[test]
    fn the_embedded_list_reads_and_prices_the_default_models() {
        let p = Prices::new(BTreeMap::new(), vec![embedded().unwrap()]);
        for k in KNOWN {
            if let Some(m) = k.default_model.filter(|m| !m.contains('/')) {
                assert!(
                    p.find(Some(k.id), m).is_some(),
                    "{}::{m} has no price",
                    k.id
                );
            }
        }
    }

    #[tokio::test]
    async fn an_update_keeps_the_known_providers_and_writes_the_file() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("api.json");
        std::fs::write(
            &src,
            json!({"anthropic": {"models": {"m": {"cost": {"input": 1, "output": 2}}}},
                   "stranger": {"models": {"m": {"cost": {"input": 1, "output": 2}}}}})
            .to_string(),
        )
        .unwrap();
        let out = tmp.path().join("home").join(FILE);
        let u = update(src.to_str().unwrap(), &out).await.unwrap();
        assert_eq!(u.models, 1);
        let p = Prices::load(&tmp.path().join("home"), BTreeMap::new());
        assert_eq!(p.find(Some("anthropic"), "m").unwrap().rates.output, 2.0);
        // A list with none of them is refused and leaves the file as it was.
        std::fs::write(&src, "{}").unwrap();
        assert!(update(src.to_str().unwrap(), &out).await.is_err());
        assert!(out.exists());
    }
}
