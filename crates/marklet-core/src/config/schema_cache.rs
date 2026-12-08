use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use serde_json::Value;

const SCHEMA_VALIDATOR_CACHE_CAP: usize = 128;

fn schema_validator_cache() -> &'static Mutex<HashMap<String, Arc<jsonschema::Validator>>> {
    static CACHE: OnceLock<Mutex<HashMap<String, Arc<jsonschema::Validator>>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Returns a cached compiled JSON Schema validator for `schema_json` / `schema`.
/// Only valid schemas are cached; compilation errors are returned without caching.
pub fn cached_validator_from_str(
    schema_json: &str,
    schema: &Value,
) -> Result<Arc<jsonschema::Validator>, String> {
    if let Ok(guard) = schema_validator_cache().lock()
        && let Some(hit) = guard.get(schema_json)
    {
        return Ok(Arc::clone(hit));
    }

    let compiled = jsonschema::validator_for(schema).map_err(|e| e.to_string())?;
    let arc = Arc::new(compiled);

    if let Ok(mut guard) = schema_validator_cache().lock() {
        if guard.len() >= SCHEMA_VALIDATOR_CACHE_CAP && !guard.contains_key(schema_json) {
            guard.clear();
        }
        guard.insert(schema_json.to_string(), Arc::clone(&arc));
    }

    Ok(arc)
}

/// Returns a cached compiled JSON Schema validator keyed by canonical JSON serialization of `schema`.
pub fn cached_validator(schema: &Value) -> Result<Arc<jsonschema::Validator>, String> {
    let key = serde_json::to_string(schema).unwrap_or_default();
    if key.is_empty() {
        return jsonschema::validator_for(schema)
            .map(Arc::new)
            .map_err(|e| e.to_string());
    }
    cached_validator_from_str(&key, schema)
}
