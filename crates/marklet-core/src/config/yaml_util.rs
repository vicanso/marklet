use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::{Map as JsonMap, Number as JsonNumber, Value as JsonValue};
use serde_yaml::Value as YamlValue;

fn yaml_key_to_string(key: YamlValue) -> String {
    match key {
        YamlValue::Null => "null".to_string(),
        YamlValue::Bool(b) => b.to_string(),
        YamlValue::Number(n) => n.to_string(),
        YamlValue::String(s) => s,
        YamlValue::Tagged(tagged) => yaml_key_to_string(tagged.value),
        other => serde_json::to_string(&yaml_value_to_json(other)).unwrap_or_default(),
    }
}

fn yaml_number_to_json(n: serde_yaml::Number) -> JsonValue {
    if let Some(i) = n.as_i64() {
        return JsonValue::Number(JsonNumber::from(i));
    }
    if let Some(u) = n.as_u64() {
        return JsonValue::Number(JsonNumber::from(u));
    }
    if let Some(f) = n.as_f64()
        && let Some(num) = JsonNumber::from_f64(f)
    {
        return JsonValue::Number(num);
    }
    JsonValue::Null
}

/// Converts a `serde_yaml::Value` into `serde_json::Value`, preserving mapping order and stringifying scalar keys.
pub(crate) fn yaml_value_to_json(v: YamlValue) -> JsonValue {
    match v {
        YamlValue::Null => JsonValue::Null,
        YamlValue::Bool(b) => JsonValue::Bool(b),
        YamlValue::Number(n) => yaml_number_to_json(n),
        YamlValue::String(s) => JsonValue::String(s),
        YamlValue::Sequence(seq) => JsonValue::Array(seq.into_iter().map(yaml_value_to_json).collect()),
        YamlValue::Mapping(map) => {
            let mut obj = JsonMap::with_capacity(map.len());
            for (k, val) in map {
                obj.insert(yaml_key_to_string(k), yaml_value_to_json(val));
            }
            JsonValue::Object(obj)
        }
        YamlValue::Tagged(tagged) => yaml_value_to_json(tagged.value),
    }
}

/// Parses raw YAML once into `serde_json::Value` so `serde_yaml` only monomorphizes `YamlValue`.
#[inline(never)]
pub fn parse_yaml_to_json(raw: &str) -> Result<JsonValue, serde_yaml::Error> {
    serde_yaml::from_str::<YamlValue>(raw).map(yaml_value_to_json)
}

/// Serializes a `serde_json::Value` once to YAML so `serde_yaml` only monomorphizes `JsonValue`.
#[inline(never)]
pub fn to_yaml_string_from_json(value: &JsonValue) -> Result<String, String> {
    serde_yaml::to_string(value).map_err(|e| e.to_string())
}

/// Deserializes `T` from YAML via `serde_json::Value` to avoid per-type `serde_yaml` monomorphization.
pub fn from_yaml_str<T: DeserializeOwned>(raw: &str) -> Result<T, String> {
    let val = parse_yaml_to_json(raw).map_err(|e| e.to_string())?;
    serde_json::from_value(val).map_err(|e| e.to_string())
}

/// Deserializes `T` from YAML via `serde_json::Value`, preserving YAML syntax `(line, col)` on parse errors.
pub fn from_yaml_str_with_location<T: DeserializeOwned>(
    raw: &str,
) -> Result<T, (Option<(u32, u32)>, String)> {
    let val = parse_yaml_to_json(raw).map_err(|err| {
        let loc = err
            .location()
            .map(|l| (l.line() as u32, l.column().saturating_sub(1) as u32));
        (loc, err.to_string())
    })?;
    serde_json::from_value(val).map_err(|e| (None, e.to_string()))
}

/// Serializes `T` to YAML via `serde_json::Value` to avoid per-type `serde_yaml` monomorphization.
pub fn to_yaml_string<T: Serialize>(value: &T) -> Result<String, String> {
    let json_val = serde_json::to_value(value).map_err(|e| e.to_string())?;
    to_yaml_string_from_json(&json_val)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use serde::{Deserialize, Serialize};

    use super::{from_yaml_str, from_yaml_str_with_location, parse_yaml_to_json, to_yaml_string};

    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct Sample {
        name: String,
        #[serde(default)]
        cases: BTreeMap<String, String>,
    }

    #[test]
    fn scalar_keys_and_key_order_are_preserved() {
        let yaml = "name: test\ncases:\n  200: ok\n  true: yes\n";
        let parsed: Sample = from_yaml_str(yaml).unwrap();
        assert_eq!(parsed.cases.get("200").map(String::as_str), Some("ok"));
        assert_eq!(parsed.cases.get("true").map(String::as_str), Some("yes"));

        let val = parse_yaml_to_json("z: 1\na: 2\nm: 3\n").unwrap();
        let keys: Vec<&str> = val.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(keys, vec!["z", "a", "m"]);

        let round = to_yaml_string(&parsed).unwrap();
        let reparsed: Sample = from_yaml_str(&round).unwrap();
        assert_eq!(reparsed, parsed);
    }

    #[test]
    fn empty_yaml_and_syntax_error_location() {
        let val = parse_yaml_to_json("").unwrap();
        assert!(val.is_null());

        let err = from_yaml_str_with_location::<Sample>("name: ok\ncases: [\n").unwrap_err();
        assert!(err.0.is_some(), "expected line/column on syntax error: {err:?}");
    }
}
