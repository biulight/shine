//! Pure top-level App JSON ownership rules shared by assessment, execution and recovery.
//! File observations, approval, journals and receipt commits remain with their callers.
use crate::install::{hash_content, json};
use anyhow::{Context, Result, bail};
use jsonc_parser::{JsonValue as TokenValue, Map};
use serde_json::{Map as JsonMap, Value as JsonValue};
use std::borrow::Cow;

type Object<'a> = Map<Cow<'a, str>, TokenValue<'a>>;

const DESTINATION: &str = "json-merge: destination must be a JSON object";
const SOURCE: &str = "json-merge: source must be a JSON object";
const COMPARISON: &str = "json-merge: comparison must be a JSON object";

pub(crate) fn managed_json_hash(source: &[u8], managed_keys: &[String]) -> Result<u64> {
    let managed = managed_json_payload(source, managed_keys)?;
    Ok(hash_content(&serialize_json_object(managed)?))
}

pub(crate) fn merge_managed_json_bytes(
    current: Option<&[u8]>,
    source: &[u8],
    managed_keys: &[String],
) -> Result<Vec<u8>> {
    let managed = managed_json_payload(source, managed_keys)?;
    let mut root = current
        .map(|bytes| exact_object(bytes, DESTINATION))
        .transpose()?
        .unwrap_or_default();
    for (key, value) in managed {
        root.insert(key, value);
    }
    serialize_json_object(root)
}

/// Bytes written at each location by a static JSON relocation. None leaves that path alone.
pub struct AppJsonRelocationContent {
    pub previous: Option<Vec<u8>>,
    pub desired: Option<Vec<u8>>,
}

impl AppJsonRelocationContent {
    pub(crate) fn from_keys(
        current: Option<&[u8]>,
        source: &[u8],
        previous_keys: &[String],
        desired_keys: &[String],
    ) -> Result<Self> {
        let previous = current
            .map(|bytes| remove_managed_json_bytes(bytes, previous_keys))
            .transpose()?;
        let desired = (!desired_keys.is_empty())
            .then(|| merge_managed_json_bytes(None, source, desired_keys))
            .transpose()?;
        Ok(Self { previous, desired })
    }
}

pub(crate) fn remove_managed_json_bytes(
    current: &[u8],
    managed_keys: &[String],
) -> Result<Vec<u8>> {
    let mut root = exact_object(current, DESTINATION)?;
    for key in managed_keys {
        root.remove(key.as_str());
    }
    serialize_json_object(root)
}

pub(crate) fn restore_managed_json_bytes(
    current: &[u8],
    original: &[u8],
    managed_keys: &[String],
) -> Result<Vec<u8>> {
    let mut root = exact_object(current, DESTINATION)?;
    let mut original = exact_object(original, "json-merge: rollback must be a JSON object")?;
    for key in managed_keys {
        if let Some((name, value)) = original.remove_entry(key.as_str()) {
            root.insert(name, value);
        } else {
            root.remove(key.as_str());
        }
    }
    serialize_json_object(root)
}

pub(crate) fn managed_json_keys_match(
    left: &[u8],
    right: &[u8],
    managed_keys: &[String],
) -> Result<bool> {
    let left = subset(left, managed_keys, DESTINATION)?;
    let right = subset(right, managed_keys, COMPARISON)?;
    Ok(serialize_json_object(left)? == serialize_json_object(right)?)
}

pub(crate) fn managed_json_keys_absent(bytes: &[u8], managed_keys: &[String]) -> Result<bool> {
    let root = parse_json_object(bytes, DESTINATION)?;
    Ok(managed_keys.iter().all(|key| !root.contains_key(key)))
}

fn managed_json_payload<'a>(source: &'a [u8], managed_keys: &[String]) -> Result<Object<'a>> {
    let managed = subset(source, managed_keys, SOURCE)?;
    for key in managed_keys {
        if !managed.contains_key(key.as_str()) {
            bail!("json-merge: source missing managed key `{key}`");
        }
    }
    Ok(managed)
}

/// A restored subset can be empty, partial, or contain explicit nulls.
pub(super) fn restored_json_hash(bytes: &[u8], managed_keys: &[String]) -> Result<u64> {
    Ok(hash_content(&serialize_json_object(subset(
        bytes,
        managed_keys,
        DESTINATION,
    )?)?))
}

pub(crate) fn installed_json_hash(bytes: &[u8], managed_keys: &[String]) -> Result<Option<u64>> {
    let managed = subset(bytes, managed_keys, DESTINATION)?;
    if managed.is_empty() && !managed_keys.is_empty() {
        Ok(None)
    } else {
        Ok(Some(hash_content(&serialize_json_object(managed)?)))
    }
}

fn subset<'a>(
    bytes: &'a [u8],
    managed_keys: &[String],
    context: &'static str,
) -> Result<Object<'a>> {
    let mut root = exact_object(bytes, context)?;
    Ok(managed_keys
        .iter()
        .filter_map(|key| root.remove_entry(key.as_str()))
        .collect())
}

fn exact_object<'a>(bytes: &'a [u8], context: &'static str) -> Result<Object<'a>> {
    // Keep strict syntax, depth and range checks. Only the token tree supplies
    // values for writing, hashing or comparing managed content.
    parse_json_object(bytes, context)?;
    let Some(TokenValue::Object(root)) =
        jsonc_parser::parse_to_value(std::str::from_utf8(bytes)?, &Default::default())
            .context(context)?
    else {
        bail!("{context}");
    };
    Ok(root.take_inner())
}

fn serialize_json_object(object: Object<'_>) -> Result<Vec<u8>> {
    json::pretty(TokenValue::Object(object.into()), json::Syntax::Json)
        .context("json-merge: serialization failed")
}

/// Strict serde validation and key inspection only. Numeric values here may be rounded.
pub(crate) fn parse_json_object(
    bytes: &[u8],
    context: &'static str,
) -> Result<JsonMap<String, JsonValue>> {
    let value: JsonValue = serde_json::from_slice(bytes).context(context)?;
    let JsonValue::Object(object) = value else {
        bail!("{context}");
    };
    Ok(object)
}

#[cfg(test)]
mod tests;
