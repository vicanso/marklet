//! Token-aware TypeScript type eraser for the embedded QuickJS sandbox runtime.
//!
//! Converts standard TypeScript tool modules (`export default async function(input, ctx)`)
//! into strict-mode ES2023 JavaScript while preserving line numbers and rejecting external
//! `import` statements that belong in `runtime: host`.

mod lexer;
mod scanners;
#[cfg(test)]
mod tests;

use std::ops::Range;

use lexer::{tokenize, Tok, TokKind};
use scanners::{
    find_matching_angle, find_matching_paren, is_arrow_or_method_params, is_dot_rhs, is_expr_end,
    is_obj_key, is_statement_start, scan_declare_end, scan_export_brace_stmt,
    scan_inline_type_expr, scan_interface_end, scan_statement_end, scan_type_alias_end,
    strip_param_list_inner, strip_var_decl_types, try_strip_return_type,
};

/// Strip TypeScript annotations and rewrite module exports for in-process QuickJS execution.
pub fn strip_typescript_for_sandbox(source: &str) -> Result<String, String> {
    let toks = tokenize(source)?;
    let mut erasures: Vec<Range<usize>> = Vec::new();
    let mut replacements: Vec<(Range<usize>, String)> = Vec::new();

    process_tokens(source, &toks, &mut erasures, &mut replacements)?;

    Ok(apply_edits(source, &erasures, &replacements))
}

fn apply_edits(source: &str, erasures: &[Range<usize>], replacements: &[(Range<usize>, String)]) -> String {
    let mut bytes = source.as_bytes().to_vec();

    // First blank erased byte spans, preserving newlines so line numbers remain stable.
    for r in erasures {
        let start = r.start.min(bytes.len());
        let end = r.end.min(bytes.len());
        for b in &mut bytes[start..end] {
            if *b != b'\n' && *b != b'\r' {
                *b = b' ';
            }
        }
    }

    // Apply exact string replacements in reverse offset order.
    let mut sorted = replacements.to_vec();
    sorted.sort_by(|a, b| b.0.start.cmp(&a.0.start));
    for (r, text) in sorted {
        let start = r.start.min(bytes.len());
        let end = r.end.min(bytes.len());
        bytes.splice(start..end, text.into_bytes());
    }

    String::from_utf8_lossy(&bytes).into_owned()
}

fn process_tokens(
    src: &str,
    toks: &[Tok],
    erasures: &mut Vec<Range<usize>>,
    replacements: &mut Vec<(Range<usize>, String)>,
) -> Result<(), String> {
    let len = toks.len();
    let mut i = 0usize;
    let mut brace_depth = 0usize;
    let mut template_brace_stack: Vec<usize> = Vec::new();

    while i < len {
        let tok = toks[i];

        match tok.kind {
            TokKind::LBrace => {
                brace_depth += 1;
                i += 1;
                continue;
            }
            TokKind::TemplateHead => {
                template_brace_stack.push(brace_depth);
                brace_depth += 1;
                i += 1;
                continue;
            }
            TokKind::TemplateMiddle => {
                i += 1;
                continue;
            }
            TokKind::TemplateTail | TokKind::RBrace => {
                brace_depth = brace_depth.saturating_sub(1);
                if matches!(template_brace_stack.last(), Some(&d) if d == brace_depth) {
                    template_brace_stack.pop();
                }
                i += 1;
                continue;
            }
            _ => {}
        }

        let stmt_start = is_statement_start(src, toks, i);
        let word = if tok.kind == TokKind::Ident {
            tok.text(src)
        } else {
            ""
        };

        // 1. Handle `import` / `export`
        if tok.kind == TokKind::Ident && word == "import" {
            if stmt_start && i + 1 < len && toks[i + 1].kind == TokKind::Ident && toks[i + 1].text(src) == "type" {
                let end_idx = scan_statement_end(src, toks, i);
                erasures.push(tok.start..toks[end_idx].end);
                i = end_idx + 1;
                continue;
            }
            if (i + 1 < len && toks[i + 1].kind == TokKind::LParen) || stmt_start {
                return Err(
                    "Sandbox TypeScript tools cannot import external modules; remove non-type imports or switch tool `runtime` to `host`."
                        .to_string(),
                );
            }
        }

        if tok.kind == TokKind::Ident && word == "export" && stmt_start && brace_depth == 0 {
            if i + 1 < len && toks[i + 1].kind == TokKind::Ident {
                let next_w = toks[i + 1].text(src);
                if next_w == "default" {
                    replacements.push((
                        tok.start..toks[i + 1].end,
                        "var __marklet_default__ =".to_string(),
                    ));
                    i += 2;
                    continue;
                }
                if next_w == "type" {
                    let end_idx = if i + 2 < len && toks[i + 2].kind == TokKind::LBrace {
                        scan_export_brace_stmt(toks, i + 2)
                    } else {
                        scan_type_alias_end(toks, src, i + 1)
                    };
                    erasures.push(tok.start..toks[end_idx].end);
                    i = end_idx + 1;
                    continue;
                }
                if next_w == "interface" {
                    if let Some(end_idx) = scan_interface_end(toks, i + 1) {
                        erasures.push(tok.start..toks[end_idx].end);
                        i = end_idx + 1;
                        continue;
                    }
                }
                // `export function` / `export async` / `export const` / `export let` / `export class`
                erasures.push(tok.start..tok.end);
                i += 1;
                continue;
            }
            if i + 1 < len && toks[i + 1].kind == TokKind::LBrace {
                let end_idx = scan_export_brace_stmt(toks, i + 1);
                // Check for `export { fn as default }`
                let mut default_ident: Option<String> = None;
                for k in (i + 2)..end_idx {
                    if toks[k].kind == TokKind::Ident
                        && toks[k].text(src) == "default"
                        && k >= i + 4
                        && toks[k - 1].kind == TokKind::Ident
                        && toks[k - 1].text(src) == "as"
                        && toks[k - 2].kind == TokKind::Ident
                    {
                        default_ident = Some(toks[k - 2].text(src).to_string());
                    }
                }
                if let Some(ident) = default_ident {
                    replacements.push((
                        tok.start..toks[end_idx].end,
                        format!("var __marklet_default__ = {ident};"),
                    ));
                } else {
                    erasures.push(tok.start..toks[end_idx].end);
                }
                i = end_idx + 1;
                continue;
            }
        }

        // 2. Strip `interface Name ... { ... }` and `declare ...`
        if stmt_start && tok.kind == TokKind::Ident && word == "interface" {
            if let Some(end_idx) = scan_interface_end(toks, i) {
                erasures.push(tok.start..toks[end_idx].end);
                i = end_idx + 1;
                continue;
            }
        }

        if stmt_start && tok.kind == TokKind::Ident && word == "type" && i + 2 < len {
            let next_is_ident = toks[i + 1].kind == TokKind::Ident;
            let follows = matches!(toks[i + 2].kind, TokKind::Equal | TokKind::LAngle);
            if next_is_ident && follows {
                let end_idx = scan_type_alias_end(toks, src, i);
                erasures.push(tok.start..toks[end_idx].end);
                i = end_idx + 1;
                continue;
            }
        }

        if stmt_start && tok.kind == TokKind::Ident && word == "declare" {
            let end_idx = scan_declare_end(toks, src, i);
            erasures.push(tok.start..toks[end_idx].end);
            i = end_idx + 1;
            continue;
        }

        // 3. Variable declaration types: `const x: T = ...` / `let { a }: { a: string } = ...`
        if tok.kind == TokKind::Ident && matches!(word, "const" | "let" | "var") && !is_dot_rhs(toks, i) {
            i = strip_var_decl_types(src, toks, i, erasures);
            continue;
        }

        // 4. Function keyword: strip generics `<T>` + param list + return type
        if tok.kind == TokKind::Ident && word == "function" && !is_dot_rhs(toks, i) {
            let mut cursor = i + 1;
            if cursor < len && toks[cursor].kind == TokKind::Ident {
                cursor += 1;
            }
            if cursor < len && toks[cursor].kind == TokKind::LAngle {
                if let Some(gt_idx) = find_matching_angle(toks, cursor) {
                    erasures.push(toks[cursor].start..toks[gt_idx].end);
                    cursor = gt_idx + 1;
                }
            }
            if cursor < len && toks[cursor].kind == TokKind::LParen {
                if let Some(rp_idx) = find_matching_paren(toks, cursor) {
                    strip_param_list_inner(toks, cursor, rp_idx, erasures);
                    if let Some(after_ret) = try_strip_return_type(toks, src, rp_idx, true, erasures) {
                        i = after_ret;
                        continue;
                    }
                }
            }
            i += 1;
            continue;
        }

        // 5. Generic type arguments on calls (`new Set<string>()`, `fn<T>(x)`) or arrow generics (`const f = <T,>(x: T) => x`)
        if tok.kind == TokKind::LAngle {
            let adj_ident = if i > 0 {
                let prev = toks[i - 1];
                matches!(prev.kind, TokKind::Ident | TokKind::RBracket)
                    && prev.end == tok.start
                    && !matches!(prev.text(src), "return" | "typeof" | "await" | "in" | "of")
            } else {
                false
            };
            let after_expr_start = i == 0
                || matches!(
                    toks[i - 1].kind,
                    TokKind::Equal | TokKind::LParen | TokKind::LBracket | TokKind::Comma | TokKind::Colon | TokKind::FatArrow
                )
                || (toks[i - 1].kind == TokKind::Ident
                    && matches!(toks[i - 1].text(src), "return" | "default"));
            if adj_ident || after_expr_start {
                if let Some(gt_idx) = find_matching_angle(toks, i) {
                    if gt_idx + 1 < len && toks[gt_idx + 1].kind == TokKind::LParen {
                        let lp = gt_idx + 1;
                        let is_arrow_fn = find_matching_paren(toks, lp)
                            .map(|rp| is_arrow_or_method_params(toks, src, lp, rp))
                            .unwrap_or(false);
                        if adj_ident || is_arrow_fn {
                            erasures.push(tok.start..toks[gt_idx].end);
                            if let Some(rp) = find_matching_paren(toks, lp) {
                                if is_arrow_fn {
                                    strip_param_list_inner(toks, lp, rp, erasures);
                                    let _ = try_strip_return_type(toks, src, rp, false, erasures);
                                }
                            }
                            i = gt_idx + 1;
                            continue;
                        }
                    }
                }
            }
        }

        // 6. Arrow function or method `(params): RetType =>` / `(params): RetType {` / `(a: T) =>`
        if tok.kind == TokKind::LParen {
            if let Some(rp_idx) = find_matching_paren(toks, i) {
                if is_arrow_or_method_params(toks, src, i, rp_idx) {
                    strip_param_list_inner(toks, i, rp_idx, erasures);
                    let _ = try_strip_return_type(toks, src, rp_idx, false, erasures);
                }
            }
            i += 1;
            continue;
        }

        // 7. Postfix `as Type` / `satisfies Type`
        if tok.kind == TokKind::Ident
            && matches!(word, "as" | "satisfies")
            && !is_dot_rhs(toks, i)
            && !is_obj_key(toks, i)
            && i > 0
            && !tok.newline_before
            && is_expr_end(toks[i - 1], src)
        {
            if let Some(type_end_idx) = scan_inline_type_expr(toks, src, i + 1) {
                erasures.push(tok.start..toks[type_end_idx].end);
                i = type_end_idx + 1;
                continue;
            }
        }

        // 8. Postfix non-null assertion `expr!` (e.g. `match!.groups`, `arr[0]!`, `(x)!`)
        if tok.kind == TokKind::Bang
            && !tok.newline_before
            && i > 0
            && is_expr_end(toks[i - 1], src)
            && (i + 1 == len || matches!(
                toks[i + 1].kind,
                TokKind::Dot
                    | TokKind::LBracket
                    | TokKind::LParen
                    | TokKind::Comma
                    | TokKind::Semi
                    | TokKind::RParen
                    | TokKind::RBracket
                    | TokKind::RBrace
                    | TokKind::Punct
                    | TokKind::Colon
            ))
        {
            erasures.push(tok.start..tok.end);
            i += 1;
            continue;
        }

        i += 1;
    }

    Ok(())
}
