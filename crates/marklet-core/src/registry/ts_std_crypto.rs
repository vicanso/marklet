use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use hmac::{Hmac, KeyInit, Mac};
use md5::Md5;
use rquickjs::{
    Ctx, Function, Result as QjsResult, String as QjsString, TypedArray, Value as QjsValue,
};
use serde_json::{json, Value};
use sha1::Sha1;
use sha2::{Digest, Sha256, Sha512};

use crate::config::template::render_string;

fn ok_json(val: Value) -> String {
    json!({ "ok": true, "data": val }).to_string()
}

fn err_json(msg: &str) -> String {
    let cleaned = msg.strip_prefix("ERR:").unwrap_or(msg);
    json!({ "ok": false, "error": cleaned }).to_string()
}

fn encode_bytes(bytes: &[u8], encoding: &str) -> Result<String, String> {
    match encoding.trim().to_ascii_lowercase().as_str() {
        "" | "hex" => {
            use std::fmt::Write;
            let mut out = String::with_capacity(bytes.len() * 2);
            for b in bytes {
                let _ = write!(out, "{b:02x}");
            }
            Ok(out)
        }
        "base64" => Ok(STANDARD.encode(bytes)),
        other => Err(format!(
            "ERR:unsupported encoding '{other}'; expected 'hex' or 'base64'"
        )),
    }
}

pub(super) fn register_crypto_text_schema_natives<'js>(ctx: &Ctx<'js>) -> QjsResult<()> {
    let g = ctx.globals();

    g.set(
        "__marklet_std_crypto_hash",
        Function::new(
            ctx.clone(),
            |algo: String, data: TypedArray<'_, u8>, encoding: Option<String>| -> String {
                let raw = unsafe { data.as_bytes() }.unwrap_or(&[]);
                let digest_bytes: Vec<u8> = match algo.as_str() {
                    "md5" => Md5::digest(raw).to_vec(),
                    "sha1" => Sha1::digest(raw).to_vec(),
                    "sha256" => Sha256::digest(raw).to_vec(),
                    "sha512" => Sha512::digest(raw).to_vec(),
                    other => return format!("ERR:unsupported hash algorithm '{other}'"),
                };
                match encode_bytes(&digest_bytes, encoding.as_deref().unwrap_or("hex")) {
                    Ok(s) => format!("OK:{s}"),
                    Err(e) => e,
                }
            },
        )?,
    )?;

    g.set(
        "__marklet_std_crypto_hmac",
        Function::new(
            ctx.clone(),
            |algo: String,
             key: TypedArray<'_, u8>,
             data: TypedArray<'_, u8>,
             encoding: Option<String>|
             -> String {
                let key_bytes = unsafe { key.as_bytes() }.unwrap_or(&[]);
                let data_bytes = unsafe { data.as_bytes() }.unwrap_or(&[]);
                let mac_bytes: Result<Vec<u8>, String> = match algo.trim().to_ascii_lowercase().as_str() {
                    "sha1" => match <Hmac<Sha1> as KeyInit>::new_from_slice(key_bytes) {
                        Ok(mut mac) => {
                            Mac::update(&mut mac, data_bytes);
                            Ok(Mac::finalize(mac).into_bytes().to_vec())
                        }
                        Err(e) => Err(format!("ERR:hmac key error: {e}")),
                    },
                    "sha256" => match <Hmac<Sha256> as KeyInit>::new_from_slice(key_bytes) {
                        Ok(mut mac) => {
                            Mac::update(&mut mac, data_bytes);
                            Ok(Mac::finalize(mac).into_bytes().to_vec())
                        }
                        Err(e) => Err(format!("ERR:hmac key error: {e}")),
                    },
                    "sha512" => match <Hmac<Sha512> as KeyInit>::new_from_slice(key_bytes) {
                        Ok(mut mac) => {
                            Mac::update(&mut mac, data_bytes);
                            Ok(Mac::finalize(mac).into_bytes().to_vec())
                        }
                        Err(e) => Err(format!("ERR:hmac key error: {e}")),
                    },
                    other => Err(format!(
                        "ERR:unsupported hmac algorithm '{other}'; expected sha1, sha256, or sha512"
                    )),
                };
                match mac_bytes.and_then(|b| encode_bytes(&b, encoding.as_deref().unwrap_or("hex"))) {
                    Ok(s) => format!("OK:{s}"),
                    Err(e) => e,
                }
            },
        )?,
    )?;

    g.set(
        "__marklet_std_crypto_b64_encode",
        Function::new(ctx.clone(), |data: TypedArray<'_, u8>| -> String {
            let raw = unsafe { data.as_bytes() }.unwrap_or(&[]);
            STANDARD.encode(raw)
        })?,
    )?;

    g.set(
        "__marklet_std_crypto_b64_decode",
        Function::new(ctx.clone(), |ctx: Ctx<'js>, b64: String| -> QjsResult<QjsValue<'js>> {
            match STANDARD.decode(b64.trim().as_bytes()) {
                Ok(bytes) => Ok(TypedArray::new(ctx, bytes)?.into_value()),
                Err(e) => {
                    let msg = format!("Invalid base64 input: {e}");
                    let js_msg = QjsString::from_str(ctx.clone(), &msg)?;
                    Err(ctx.throw(js_msg.into_value()))
                }
            }
        })?,
    )?;

    g.set(
        "__marklet_std_text_render",
        Function::new(ctx.clone(), |template: String, data_json: String| -> String {
            if template.contains("{{>") {
                return err_json(
                    "template_partial_not_supported: prompt partials ({{> ...}}) are not supported in std/text.render",
                );
            }
            let data: Value = match serde_json::from_str(&data_json) {
                Ok(v) => v,
                Err(e) => return err_json(&format!("invalid render data JSON: {e}")),
            };
            let extra_scope = data.as_object().cloned().unwrap_or_default();
            let rctx = crate::config::template::RunContext {
                input: data,
                extra_scope,
                ..Default::default()
            };
            match render_string(&template, &rctx) {
                Ok(s) => ok_json(Value::String(s)),
                Err(e) => err_json(&e.to_string()),
            }
        })?,
    )?;

    g.set(
        "__marklet_std_schema_validate",
        Function::new(ctx.clone(), |schema_json: String, value_json: String| -> String {
            let schema: Value = match serde_json::from_str(&schema_json) {
                Ok(v) => v,
                Err(e) => return err_json(&format!("invalid JSON schema: {e}")),
            };
            let value: Value = match serde_json::from_str(&value_json) {
                Ok(v) => v,
                Err(e) => return err_json(&format!("invalid JSON value: {e}")),
            };
            let validator = match crate::config::schema_cache::cached_validator_from_str(&schema_json, &schema) {
                Ok(v) => v,
                Err(e) => return err_json(&format!("invalid schema: {e}")),
            };
            let errors: Vec<Value> = validator
                .iter_errors(&value)
                .map(|err| {
                    let path_str = err.instance_path().to_string();
                    let path = if path_str.is_empty() {
                        "/".to_string()
                    } else {
                        path_str
                    };
                    json!({
                        "path": path,
                        "message": err.to_string(),
                    })
                })
                .collect();
            ok_json(json!({
                "valid": errors.is_empty(),
                "errors": errors,
            }))
        })?,
    )?;

    Ok(())
}
