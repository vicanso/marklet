use std::time::{Duration, Instant};

use rquickjs::{Context, Runtime};
use serde_json::{Map, Value};

use crate::config::template::RunContext;

const EXPR_TIMEOUT_MS: u64 = 1_000;
const EXPR_MEMORY_LIMIT_BYTES: usize = 16 * 1024 * 1024;

fn format_qjs_exception<'js>(qctx: &rquickjs::Ctx<'js>, err: rquickjs::Error) -> String {
    if let rquickjs::Error::Exception = err {
        let exc = qctx.catch();
        if let Some(obj) = exc.as_object() {
            let name = obj
                .get::<_, String>("name")
                .unwrap_or_else(|_| "Error".to_string());
            let msg = obj.get::<_, String>("message").unwrap_or_default();
            if !msg.is_empty() {
                return format!("{name}: {msg}");
            }
        }
        return format!("{exc:?}");
    }
    err.to_string()
}

/// Validates that `expr` compiles as a strict JavaScript expression expecting `arg_names`.
pub fn check_js_expression_syntax(expr: &str, arg_names: &[&str]) -> Result<(), String> {
    let trimmed = expr.trim();
    if trimmed.is_empty() {
        return Err("JS expression cannot be empty".to_string());
    }
    let rt = Runtime::new().map_err(|e| format!("failed to init QuickJS VM: {e}"))?;
    rt.set_memory_limit(EXPR_MEMORY_LIMIT_BYTES);
    let ctx = Context::full(&rt).map_err(|e| format!("failed to create QuickJS context: {e}"))?;
    let args_json = serde_json::to_string(arg_names).map_err(|e| e.to_string())?;

    ctx.with(|qctx| {
        let g = qctx.globals();
        g.set("__expr", trimmed)
            .map_err(|e| format_qjs_exception(&qctx, e))?;
        g.set("__args_json", args_json)
            .map_err(|e| format_qjs_exception(&qctx, e))?;
        let mut opts = rquickjs::context::EvalOptions::default();
        opts.filename = Some("workflow:check_expr.js".to_string());
        opts.strict = true;
        let script = r#"(function() {
"use strict";
const __args = JSON.parse(__args_json);
new Function(...__args, "\"use strict\"; return (\n" + __expr + "\n);");
return true;
})()"#;
        let _: bool = qctx
            .eval_with_options(script, opts)
            .map_err(|e| format_qjs_exception(&qctx, e))?;
        Ok(())
    })
}

/// Evaluates a strict JavaScript expression inside an isolated QuickJS VM with `bindings`.
pub fn eval_workflow_js_expression(
    expr: &str,
    bindings: &[(&str, Value)],
) -> Result<Value, String> {
    let trimmed = expr.trim();
    if trimmed.is_empty() {
        return Err("JS expression cannot be empty".to_string());
    }
    let rt = Runtime::new().map_err(|e| format!("js_expr_error: init QuickJS failed: {e}"))?;
    rt.set_memory_limit(EXPR_MEMORY_LIMIT_BYTES);
    let deadline = Instant::now() + Duration::from_millis(EXPR_TIMEOUT_MS);
    rt.set_interrupt_handler(Some(Box::new(move || Instant::now() >= deadline)));

    let ctx = Context::full(&rt)
        .map_err(|e| format!("js_expr_error: QuickJS context failed: {e}"))?;

    let mut names = Vec::with_capacity(bindings.len());
    let mut map = Map::with_capacity(bindings.len());
    for (k, v) in bindings {
        names.push(*k);
        map.insert((*k).to_string(), v.clone());
    }
    let names_json = serde_json::to_string(&names).map_err(|e| e.to_string())?;
    let bindings_json = serde_json::to_string(&Value::Object(map)).map_err(|e| e.to_string())?;

    ctx.with(|qctx| {
        let g = qctx.globals();
        g.set("__expr", trimmed)
            .map_err(|e| format!("js_expr_error: {}", format_qjs_exception(&qctx, e)))?;
        g.set("__names_json", names_json)
            .map_err(|e| format!("js_expr_error: {}", format_qjs_exception(&qctx, e)))?;
        g.set("__bindings_json", bindings_json)
            .map_err(|e| format!("js_expr_error: {}", format_qjs_exception(&qctx, e)))?;

        let mut opts = rquickjs::context::EvalOptions::default();
        opts.filename = Some("workflow:eval_expr.js".to_string());
        opts.strict = true;
        let script = r#"(function() {
"use strict";
const __names = JSON.parse(__names_json);
const __bindings = JSON.parse(__bindings_json);
const __values = __names.map((k) => __bindings[k]);
const __fn = new Function(
  ...__names,
  "\"use strict\"; const __v = (\n" + __expr + "\n);\nif (typeof __v === \"number\" && !Number.isFinite(__v)) { throw new Error(\"expression evaluated to non-finite number\"); }\nreturn __v === undefined ? \"null\" : JSON.stringify(__v);"
);
return __fn(...__values);
})()"#;
        let out_str: String = qctx.eval_with_options(script, opts).map_err(|e| {
            if Instant::now() >= deadline {
                format!("js_expr_timeout: evaluation exceeded {EXPR_TIMEOUT_MS}ms")
            } else {
                format!("js_expr_error: {}", format_qjs_exception(&qctx, e))
            }
        })?;
        serde_json::from_str::<Value>(&out_str)
            .map_err(|e| format!("js_expr_error: result is not valid JSON: {e}"))
    })
}

/// Builds a JSON view of executed step outputs (`output`, `raw`, `meta`, `error`) for JS expressions.
pub fn build_js_steps_object(ctx: &RunContext) -> Value {
    let mut map = Map::new();
    for (step_id, step_out) in &ctx.steps {
        let output_val = step_out
            .parsed
            .clone()
            .or_else(|| serde_json::from_str::<Value>(&step_out.raw).ok())
            .unwrap_or_else(|| Value::String(step_out.raw.clone()));
        let meta_val = ctx.step_meta.get(step_id).cloned().unwrap_or(Value::Null);
        let err_val = ctx
            .step_errors
            .get(step_id)
            .filter(|s| !s.is_empty())
            .map(|s| Value::String(s.clone()))
            .unwrap_or(Value::Null);
        let mut entry = Map::new();
        entry.insert("output".to_string(), output_val);
        entry.insert("raw".to_string(), Value::String(step_out.raw.clone()));
        entry.insert("meta".to_string(), meta_val);
        entry.insert("error".to_string(), err_val);
        map.insert(step_id.clone(), Value::Object(entry));
    }
    Value::Object(map)
}
