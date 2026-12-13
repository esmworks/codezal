//! OAuth apps the person made for MCP servers that do not let codezal register itself (Google's, GitHub's and
//! others'): the app's client id, its secret when it has one, the scope to ask for, and the address its sign-in
//! comes back to. `codezal mcp login` signs in with the one kept for a server in place of registering.
//!
//! They are kept in `mcp-clients.json` in codezal's home, readable by its owner alone, apart from `mcp-auth.json`:
//! signing out keeps the app, and an app alone is no sign-in. A secret is never listed or logged.

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::{bail, Context, Result};
use codezal_protocol::MCP_CALLBACK_PORT;
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const FILE: &str = "mcp-clients.json";

/// The hosts the address may name: the loopback address, as OAuth for programs on a computer asks (RFC 8252), or
/// `localhost`, which some services allow plain `http` for and the address not.
const HOSTS: [&str; 2] = ["127.0.0.1", "localhost"];

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Client {
    /// The server's address it was kept for: the secret goes to no other server that takes the name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    pub client_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_secret: Option<String>,
    /// What to ask for in place of what the server says it has: an app is often given less.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    /// `127.0.0.1` when left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    /// [`MCP_CALLBACK_PORT`] when left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
}

/// An address as it is compared: a trailing slash or capitals make no other server.
fn address(url: &str) -> String {
    url.trim().trim_end_matches('/').to_ascii_lowercase()
}

impl Client {
    /// Whether the app was kept for the server at `url`.
    pub fn is_for(&self, url: &str) -> bool {
        self.url
            .as_deref()
            .is_some_and(|u| address(u) == address(url))
    }

    pub fn host(&self) -> &str {
        self.host.as_deref().unwrap_or(HOSTS[0])
    }

    pub fn port(&self) -> u16 {
        self.port.unwrap_or(MCP_CALLBACK_PORT)
    }

    /// The address the app is registered with, which the sign-in comes back to.
    pub fn redirect(&self) -> String {
        format!("http://{}:{}/callback", self.host(), self.port())
    }

    /// Refuses what cannot be signed in with: no id, an id or secret with spaces, another host, port 0.
    pub fn checked(mut self) -> Result<Client> {
        self.client_id = self.client_id.trim().to_string();
        self.client_secret = self
            .client_secret
            .as_deref()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        self.scope = self
            .scope
            .as_deref()
            .map(|s| s.split_whitespace().collect::<Vec<_>>().join(" "))
            .filter(|s| !s.is_empty());
        if self.client_id.is_empty() {
            bail!("the app's client id is needed");
        }
        if self.client_id.contains(char::is_whitespace)
            || self
                .client_secret
                .as_deref()
                .is_some_and(|s| s.contains(char::is_whitespace))
        {
            bail!("a client id or secret has no spaces in it");
        }
        if let Some(host) = &self.host {
            if !HOSTS.contains(&host.as_str()) {
                bail!("the address's host is 127.0.0.1 or localhost, not `{host}`");
            }
        }
        if self.port == Some(0) {
            bail!("the address needs a port of its own");
        }
        Ok(self)
    }

    /// The app as `_codezal/mcp/add` takes it: `{clientId, clientSecret?, scope?, host?, port?}`.
    pub fn from_params(v: &Value) -> Result<Client> {
        let c: Client =
            serde_json::from_value(v.clone()).context("the OAuth app is written wrong")?;
        c.checked()
    }
}

fn read(home: &Path) -> BTreeMap<String, Client> {
    std::fs::read_to_string(home.join(FILE))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

fn write(home: &Path, all: &BTreeMap<String, Client>) -> Result<()> {
    let text = serde_json::to_string_pretty(all)?;
    crate::auth::write_private(home, FILE, &text)
        .with_context(|| format!("writing {}", home.join(FILE).display()))
}

/// The app kept for the server `name`, whatever its address.
pub fn get(home: &Path, name: &str) -> Option<Client> {
    read(home).remove(name)
}

/// The app kept for the server `name` at `url`; none when it was kept for another address.
pub fn get_for(home: &Path, name: &str, url: &str) -> Option<Client> {
    get(home, name).filter(|c| c.is_for(url))
}

/// The servers with an app kept.
pub fn named(home: &Path) -> Vec<String> {
    read(home).into_keys().collect()
}

/// Keeps `client` for the server `name`, in place of one kept before.
pub fn set(home: &Path, name: &str, client: Client) -> Result<()> {
    let client = client.checked()?;
    let _turn = crate::auth::Turn::take(home, FILE)?;
    let mut all = read(home);
    all.insert(name.to_string(), client);
    write(home, &all)
}

/// Forgets the app kept for `name`; false when there was none.
pub fn remove(home: &Path, name: &str) -> Result<bool> {
    if !home.join(FILE).exists() {
        return Ok(false);
    }
    let _turn = crate::auth::Turn::take(home, FILE)?;
    let mut all = read(home);
    if all.remove(name).is_none() {
        return Ok(false);
    }
    write(home, &all)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn an_app_comes_back_to_one_fixed_address() {
        let c = Client {
            client_id: "id".into(),
            ..Client::default()
        };
        assert_eq!(
            c.redirect(),
            format!("http://127.0.0.1:{MCP_CALLBACK_PORT}/callback")
        );
        let c = Client {
            client_id: "id".into(),
            host: Some("localhost".into()),
            port: Some(8080),
            ..Client::default()
        };
        assert_eq!(c.redirect(), "http://localhost:8080/callback");
    }

    #[test]
    fn an_app_is_checked_before_it_is_kept() {
        let c = Client::from_params(
            &json!({"clientId": " abc ", "clientSecret": " ", "scope": " a  b "}),
        )
        .unwrap();
        assert_eq!(c.client_id, "abc");
        assert_eq!(c.client_secret, None);
        assert_eq!(c.scope.as_deref(), Some("a b"));
        assert!(Client::from_params(&json!({"clientId": ""})).is_err());
        assert!(Client::from_params(&json!({"clientId": "a b"})).is_err());
        assert!(Client::from_params(&json!({"clientId": "a", "host": "example.com"})).is_err());
        assert!(Client::from_params(&json!({"clientId": "a", "port": 0})).is_err());
    }

    #[test]
    fn an_app_is_used_only_for_the_address_it_was_kept_for() {
        let home = tempfile::tempdir().unwrap();
        let app = Client {
            url: Some("https://mail.example/mcp".into()),
            client_id: "id".into(),
            ..Client::default()
        };
        set(home.path(), "mail", app).unwrap();
        assert!(get_for(home.path(), "mail", "https://MAIL.example/mcp/").is_some());
        assert!(get_for(home.path(), "mail", "https://other.example/mcp").is_none());
    }

    #[test]
    fn apps_are_kept_apart_from_sign_ins_and_forgotten() {
        let home = tempfile::tempdir().unwrap();
        let app = Client {
            client_id: "id".into(),
            client_secret: Some("secret".into()),
            ..Client::default()
        };
        set(home.path(), "gmail", app.clone()).unwrap();
        assert_eq!(get(home.path(), "gmail"), Some(app));
        assert_eq!(named(home.path()), ["gmail"]);
        assert!(crate::mcp_auth::signed_in(home.path()).is_empty());
        assert!(remove(home.path(), "gmail").unwrap());
        assert!(!remove(home.path(), "gmail").unwrap());
        assert!(get(home.path(), "gmail").is_none());
    }
}
