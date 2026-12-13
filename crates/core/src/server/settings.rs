//! The settings a client may pick for Codezal: `_codezal/settings` and `_codezal/settings/set`
//! ([`crate::config::picked`]).

use codezal_protocol::RpcError;
use serde::Deserialize;
use serde_json::Value;

use super::parse;
use crate::config::picked;
use crate::Engine;

#[derive(Deserialize)]
struct SetParams {
    key: String,
    #[serde(default)]
    value: Value,
}

/// `_codezal/settings`: each setting with whether the config file fixes it.
pub(super) fn get(engine: &Engine) -> Result<Value, RpcError> {
    Ok(engine.picked_settings())
}

/// `_codezal/settings/set`: `{key, value}` picks a value, null forgets the pick; one the config file names stays.
pub(super) fn set(engine: &Engine, params: Value) -> Result<Value, RpcError> {
    let p: SetParams = parse(params)?;
    if engine.config.in_file.names(&p.key) {
        return Err(RpcError::invalid_params(format!(
            "`{}` is set in config.json, which wins; change it there",
            p.key
        )));
    }
    picked::save(engine.home(), &p.key, p.value).map_err(RpcError::invalid_params)?;
    Ok(engine.picked_settings())
}
