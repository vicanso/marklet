//! Token-aware TypeScript type eraser for the embedded QuickJS sandbox runtime.
//!
//! Converts standard TypeScript tool modules (`export default async function(input, ctx)`)
//! into strict-mode ES2023 JavaScript while preserving line numbers and rejecting external
//! `import` statements that belong in `runtime: host`.

use std::ops::Range;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TokKind {
    Ident,
    Number,
    String,
    TemplateFull,
    TemplateHead,
    TemplateMiddle,
    TemplateTail,
    Regex,
    LParen,
    RParen,
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    LAngle,
    RAngle,
    Colon,
    Question,
    Semi,
    Comma,
    Equal,
    FatArrow,
    Dot,
    Spread,
    Bang,
    Pipe,
    Amp,
    Punct,
}

#[derive(Debug, Clone, Copy)]
struct Tok {
    kind: TokKind,
    start: usize,
    end: usize,
    newline_before: bool,
}

impl Tok {
    fn text<'a>(&self, src: &'a str) -> &'a str {
        &src[self.start..self.end]
    }
}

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

fn is_dot_rhs(toks: &[Tok], idx: usize) -> bool {
    idx > 0 && toks[idx - 1].kind == TokKind::Dot
}

fn is_obj_key(toks: &[Tok], idx: usize) -> bool {
    idx + 1 < toks.len() && toks[idx + 1].kind == TokKind::Colon
}

fn is_expr_end(tok: Tok, src: &str) -> bool {
    match tok.kind {
        TokKind::Number
        | TokKind::String
        | TokKind::TemplateFull
        | TokKind::TemplateTail
        | TokKind::Regex
        | TokKind::RParen
        | TokKind::RBracket
        | TokKind::RBrace => true,
        TokKind::Ident => !matches!(
            tok.text(src),
            "return"
                | "throw"
                | "case"
                | "typeof"
                | "void"
                | "delete"
                | "await"
                | "yield"
                | "in"
                | "of"
                | "instanceof"
                | "else"
                | "new"
                | "const"
                | "let"
                | "var"
        ),
        _ => false,
    }
}

fn is_statement_start(src: &str, toks: &[Tok], i: usize) -> bool {
    if i == 0 {
        return true;
    }
    let prev = toks[i - 1];
    if matches!(
        prev.kind,
        TokKind::Semi | TokKind::LBrace | TokKind::RBrace
    ) {
        return true;
    }
    if toks[i].newline_before {
        // Avoid treating continuation after binary ops or `export` modifier on same decl
        if prev.kind == TokKind::Ident && prev.text(src) == "export" {
            return true;
        }
        return !matches!(
            prev.kind,
            TokKind::Dot
                | TokKind::Comma
                | TokKind::Colon
                | TokKind::Question
                | TokKind::Equal
                | TokKind::FatArrow
                | TokKind::LParen
                | TokKind::LBracket
                | TokKind::LAngle
                | TokKind::Pipe
                | TokKind::Amp
                | TokKind::Punct
        );
    }
    false
}

fn scan_statement_end(src: &str, toks: &[Tok], start: usize) -> usize {
    let mut paren = 0usize;
    let mut brace = 0usize;
    let mut bracket = 0usize;
    let mut i = start;
    while i < toks.len() {
        match toks[i].kind {
            TokKind::LParen => paren += 1,
            TokKind::RParen => paren = paren.saturating_sub(1),
            TokKind::LBrace => brace += 1,
            TokKind::RBrace => {
                if paren == 0 && brace == 0 && bracket == 0 {
                    return i.saturating_sub(1);
                }
                brace = brace.saturating_sub(1);
            }
            TokKind::LBracket => bracket += 1,
            TokKind::RBracket => bracket = bracket.saturating_sub(1),
            TokKind::Semi if paren == 0 && brace == 0 && bracket == 0 => return i,
            _ if paren == 0 && brace == 0 && bracket == 0 && i > start && toks[i].newline_before => {
                let prev_txt = toks[i - 1].text(src);
                let cur_txt = toks[i].text(src);
                if matches!(toks[i - 1].kind, TokKind::String) || prev_txt != "from" && cur_txt != "from" {
                    return i - 1;
                }
            }
            _ => {}
        }
        i += 1;
    }
    toks.len().saturating_sub(1)
}

fn scan_export_brace_stmt(toks: &[Tok], lbrace_idx: usize) -> usize {
    let mut i = find_matching_brace(toks, lbrace_idx).unwrap_or(lbrace_idx);
    if i + 2 < toks.len() && toks[i + 1].kind == TokKind::Ident {
        // Handle `export { ... } from "./mod";`
        if i + 2 < toks.len() && toks[i + 2].kind == TokKind::String {
            i += 2;
        }
    }
    if i + 1 < toks.len() && toks[i + 1].kind == TokKind::Semi {
        i += 1;
    }
    i
}

fn scan_interface_end(toks: &[Tok], start: usize) -> Option<usize> {
    let mut i = start + 1;
    while i < toks.len() {
        if toks[i].kind == TokKind::LBrace {
            let end_brace = find_matching_brace(toks, i)?;
            if end_brace + 1 < toks.len() && toks[end_brace + 1].kind == TokKind::Semi {
                return Some(end_brace + 1);
            }
            return Some(end_brace);
        }
        if toks[i].kind == TokKind::Semi {
            return None;
        }
        i += 1;
    }
    None
}

fn scan_type_alias_end(toks: &[Tok], src: &str, start: usize) -> usize {
    let mut i = start + 1;
    let mut seen_eq = false;
    let mut paren = 0usize;
    let mut brace = 0usize;
    let mut bracket = 0usize;
    let mut angle = 0usize;

    while i < toks.len() {
        let t = toks[i];
        if seen_eq && paren == 0 && brace == 0 && bracket == 0 && angle == 0 {
            if t.kind == TokKind::Semi {
                return i;
            }
            if t.newline_before {
                let prev = toks[i - 1];
                let prev_continues = matches!(
                    prev.kind,
                    TokKind::Equal
                        | TokKind::Pipe
                        | TokKind::Amp
                        | TokKind::Comma
                        | TokKind::FatArrow
                        | TokKind::LAngle
                        | TokKind::Dot
                        | TokKind::Question
                        | TokKind::Colon
                );
                let cur_continues = matches!(
                    t.kind,
                    TokKind::Pipe | TokKind::Amp | TokKind::Dot | TokKind::LBracket | TokKind::Question | TokKind::Colon
                ) || (t.kind == TokKind::Ident && matches!(t.text(src), "extends"));
                if !prev_continues && !cur_continues {
                    return i - 1;
                }
            }
        }

        match t.kind {
            TokKind::Equal if paren == 0 && brace == 0 && bracket == 0 && angle == 0 => seen_eq = true,
            TokKind::LParen => paren += 1,
            TokKind::RParen => paren = paren.saturating_sub(1),
            TokKind::LBrace => brace += 1,
            TokKind::RBrace => {
                if brace == 0 && paren == 0 && bracket == 0 {
                    return i.saturating_sub(1);
                }
                brace = brace.saturating_sub(1);
            }
            TokKind::LBracket => bracket += 1,
            TokKind::RBracket => bracket = bracket.saturating_sub(1),
            TokKind::LAngle => angle += 1,
            TokKind::RAngle => angle = angle.saturating_sub(1),
            _ => {}
        }
        i += 1;
    }
    toks.len().saturating_sub(1)
}

fn scan_declare_end(toks: &[Tok], src: &str, start: usize) -> usize {
    let mut i = start + 1;
    while i < toks.len() {
        match toks[i].kind {
            TokKind::LBrace => {
                if let Some(end_b) = find_matching_brace(toks, i) {
                    if end_b + 1 < toks.len() && toks[end_b + 1].kind == TokKind::Semi {
                        return end_b + 1;
                    }
                    return end_b;
                }
            }
            TokKind::Semi => return i,
            _ if i > start + 1 && toks[i].newline_before && is_statement_start(src, toks, i) => {
                return i - 1;
            }
            _ => {}
        }
        i += 1;
    }
    toks.len().saturating_sub(1)
}

fn strip_var_decl_types(
    src: &str,
    toks: &[Tok],
    kw_idx: usize,
    erasures: &mut Vec<Range<usize>>,
) -> usize {
    let mut i = kw_idx + 1;
    let len = toks.len();

    loop {
        if i >= len {
            break;
        }
        // Skip binding pattern (`ident` or `{ ... }` or `[ ... ]`)
        match toks[i].kind {
            TokKind::Ident => i += 1,
            TokKind::LBrace => {
                if let Some(rb) = find_matching_brace(toks, i) {
                    i = rb + 1;
                } else {
                    return kw_idx + 1;
                }
            }
            TokKind::LBracket => {
                if let Some(rb) = find_matching_bracket(toks, i) {
                    i = rb + 1;
                } else {
                    return kw_idx + 1;
                }
            }
            _ => return i,
        }

        // Definite assignment `let x!: string;`
        if i < len && toks[i].kind == TokKind::Bang {
            erasures.push(toks[i].start..toks[i].end);
            i += 1;
        }

        // Type annotation `: Type`
        if i < len && toks[i].kind == TokKind::Colon {
            let colon_start = toks[i].start;
            let mut cursor = i + 1;
            let mut p = 0usize;
            let mut b = 0usize;
            let mut k = 0usize;
            let mut a = 0usize;
            while cursor < len {
                let t = toks[cursor];
                if p == 0 && b == 0 && k == 0 && a == 0 {
                    if matches!(t.kind, TokKind::Equal | TokKind::Semi | TokKind::Comma) {
                        erasures.push(colon_start..toks[cursor - 1].end);
                        i = cursor;
                        break;
                    }
                    if t.kind == TokKind::Ident && matches!(t.text(src), "of" | "in") {
                        erasures.push(colon_start..toks[cursor - 1].end);
                        i = cursor;
                        break;
                    }
                    if t.newline_before
                        && !matches!(toks[cursor - 1].kind, TokKind::Pipe | TokKind::Amp | TokKind::Colon)
                        && !matches!(t.kind, TokKind::Pipe | TokKind::Amp)
                    {
                        erasures.push(colon_start..toks[cursor - 1].end);
                        i = cursor;
                        break;
                    }
                }
                match t.kind {
                    TokKind::LParen => p += 1,
                    TokKind::RParen => {
                        if p == 0 {
                            erasures.push(colon_start..toks[cursor - 1].end);
                            return cursor;
                        }
                        p -= 1;
                    }
                    TokKind::LBrace => b += 1,
                    TokKind::RBrace => b = b.saturating_sub(1),
                    TokKind::LBracket => k += 1,
                    TokKind::RBracket => k = k.saturating_sub(1),
                    TokKind::LAngle => a += 1,
                    TokKind::RAngle => a = a.saturating_sub(1),
                    _ => {}
                }
                cursor += 1;
            }
            if cursor >= len {
                erasures.push(colon_start..toks[len - 1].end);
                return len;
            }
        }

        // If followed by comma without initializer (`let a: string, b: number;`), loop to next binding.
        if i < len && toks[i].kind == TokKind::Comma {
            i += 1;
            continue;
        }
        return i;
    }

    kw_idx + 1
}

fn is_arrow_or_method_params(toks: &[Tok], src: &str, lp_idx: usize, rp_idx: usize) -> bool {
    let next = rp_idx + 1;
    if next >= toks.len() {
        return false;
    }
    if toks[next].kind == TokKind::FatArrow {
        return true;
    }
    if toks[next].kind == TokKind::Colon {
        if find_return_type_end(toks, next + 1, false).is_some() {
            return true;
        }
    }
    if lp_idx > 0
        && toks[lp_idx - 1].kind == TokKind::Ident
        && toks[next].kind == TokKind::LBrace
        && !matches!(
            toks[lp_idx - 1].text(src),
            "if" | "for" | "while" | "switch" | "catch" | "with"
        )
    {
        return true;
    }
    false
}

fn strip_param_list_inner(
    toks: &[Tok],
    lp_idx: usize,
    rp_idx: usize,
    erasures: &mut Vec<Range<usize>>,
) {
    let mut i = lp_idx + 1;
    let mut depth = 0usize;
    let mut in_default_expr = false;

    while i < rp_idx {
        let t = toks[i];
        match t.kind {
            TokKind::LParen | TokKind::LBrace | TokKind::LBracket => {
                depth += 1;
                i += 1;
                continue;
            }
            TokKind::RParen | TokKind::RBrace | TokKind::RBracket => {
                depth = depth.saturating_sub(1);
                i += 1;
                continue;
            }
            _ => {}
        }

        if depth == 0 {
            if t.kind == TokKind::Comma {
                in_default_expr = false;
                i += 1;
                continue;
            }
            if t.kind == TokKind::Equal {
                in_default_expr = true;
                i += 1;
                continue;
            }
            if !in_default_expr {
                // Parameter modifier keywords (`public`/`private`/`protected`/`readonly`) if class ctor used
                if t.kind == TokKind::Question {
                    erasures.push(t.start..t.end);
                    i += 1;
                    continue;
                }
                if t.kind == TokKind::Colon {
                    let colon_start = t.start;
                    let mut p = 0usize;
                    let mut b = 0usize;
                    let mut k = 0usize;
                    let mut a = 0usize;
                    let mut c = i + 1;
                    while c < rp_idx {
                        let ct = toks[c];
                        if p == 0
                            && b == 0
                            && k == 0
                            && a == 0
                            && matches!(ct.kind, TokKind::Comma | TokKind::Equal)
                        {
                            break;
                        }
                        match ct.kind {
                            TokKind::LParen => p += 1,
                            TokKind::RParen => p = p.saturating_sub(1),
                            TokKind::LBrace => b += 1,
                            TokKind::RBrace => b = b.saturating_sub(1),
                            TokKind::LBracket => k += 1,
                            TokKind::RBracket => k = k.saturating_sub(1),
                            TokKind::LAngle => a += 1,
                            TokKind::RAngle => a = a.saturating_sub(1),
                            _ => {}
                        }
                        c += 1;
                    }
                    erasures.push(colon_start..toks[c - 1].end);
                    i = c;
                    continue;
                }
            }
        }
        i += 1;
    }
}

/// Find the end of a return-type annotation starting right after `:`.
/// Returns `(last_type_tok_idx, body_tok_idx)` if confirmed as function/arrow return type.
fn find_return_type_end(toks: &[Tok], type_start: usize, allow_brace_only: bool) -> Option<(usize, usize)> {
    let mut p = 0usize;
    let mut b = 0usize;
    let mut k = 0usize;
    let mut a = 0usize;
    let mut i = type_start;

    while i < toks.len() {
        let t = toks[i];
        if p == 0 && b == 0 && k == 0 && a == 0 {
            if t.kind == TokKind::FatArrow && i > type_start {
                return Some((i - 1, i));
            }
            // `{` finishes a `function(): Foo {` or method(): Foo {` ONLY if preceded by type token (not start of object literal `: { a: 1 }`)
            if t.kind == TokKind::LBrace && i > type_start {
                // Distinguish `function f(): { a: number } { ... }` vs `function f(): Foo { ... }`:
                // If `{` looks like an object return type only when followed later by `=>` or `{`, otherwise `{` is function body.
                let next_brace_end = find_matching_brace(toks, i);
                if let Some(rb) = next_brace_end {
                    let after = rb + 1;
                    if after < toks.len()
                        && (matches!(toks[after].kind, TokKind::FatArrow | TokKind::Pipe | TokKind::Amp)
                            || (allow_brace_only && toks[after].kind == TokKind::LBrace))
                    {
                        i = rb + 1;
                        continue;
                    }
                }
                return Some((i - 1, i));
            }
            if matches!(
                t.kind,
                TokKind::Semi | TokKind::Comma | TokKind::RParen | TokKind::RBracket | TokKind::RBrace
            ) {
                return None;
            }
        }
        match t.kind {
            TokKind::LParen => p += 1,
            TokKind::RParen => {
                if p == 0 {
                    return None;
                }
                p -= 1;
            }
            TokKind::LBrace => b += 1,
            TokKind::RBrace => b = b.saturating_sub(1),
            TokKind::LBracket => k += 1,
            TokKind::RBracket => k = k.saturating_sub(1),
            TokKind::LAngle => a += 1,
            TokKind::RAngle => a = a.saturating_sub(1),
            _ => {}
        }
        i += 1;
    }
    None
}

fn try_strip_return_type(
    toks: &[Tok],
    _src: &str,
    rp_idx: usize,
    is_function_kw: bool,
    erasures: &mut Vec<Range<usize>>,
) -> Option<usize> {
    let colon_idx = rp_idx + 1;
    if colon_idx >= toks.len() || toks[colon_idx].kind != TokKind::Colon {
        return None;
    }
    let (end_type_idx, body_idx) = find_return_type_end(toks, colon_idx + 1, is_function_kw)?;
    if !is_function_kw
        && toks[body_idx].kind != TokKind::FatArrow
        && toks[body_idx].kind != TokKind::LBrace
    {
        return None;
    }
    erasures.push(toks[colon_idx].start..toks[end_type_idx].end);
    Some(body_idx)
}

/// Scan the type RHS of `expr as <Type>` or `expr satisfies <Type>`.
fn scan_inline_type_expr(toks: &[Tok], src: &str, start: usize) -> Option<usize> {
    if start >= toks.len() {
        return None;
    }
    let mut p = 0usize;
    let mut b = 0usize;
    let mut k = 0usize;
    let mut a = 0usize;
    let mut i = start;
    let mut last_valid: Option<usize> = None;

    while i < toks.len() {
        let t = toks[i];
        if p == 0 && b == 0 && k == 0 && a == 0 {
            if i > start && t.newline_before {
                let prev = toks[i - 1];
                if !matches!(prev.kind, TokKind::Pipe | TokKind::Amp | TokKind::Dot)
                    && !matches!(t.kind, TokKind::Pipe | TokKind::Amp | TokKind::Dot | TokKind::LBracket)
                {
                    return last_valid;
                }
            }
            match t.kind {
                TokKind::Ident => {
                    let w = t.text(src);
                    if matches!(w, "as" | "satisfies") {
                        // Chained `x as unknown as Foo` -> continue into second type
                        last_valid = Some(i);
                        i += 1;
                        continue;
                    }
                    if matches!(w, "in" | "of" | "instanceof") {
                        return last_valid;
                    }
                    last_valid = Some(i);
                }
                TokKind::String | TokKind::Number => {
                    last_valid = Some(i);
                }
                TokKind::Dot | TokKind::Pipe | TokKind::Amp => {
                    // Type combinators (`Foo.Bar`, `string | number`)
                }
                TokKind::LParen => {
                    let rp = find_matching_paren(toks, i)?;
                    last_valid = Some(rp);
                    i = rp + 1;
                    continue;
                }
                TokKind::LBrace => {
                    let rb = find_matching_brace(toks, i)?;
                    last_valid = Some(rb);
                    i = rb + 1;
                    continue;
                }
                TokKind::LBracket => {
                    // Notice `obj[key]` cannot immediately follow a type UNLESS it's array type `T[]` / tuple `[A, B]`!
                    let rb = find_matching_bracket(toks, i)?;
                    last_valid = Some(rb);
                    i = rb + 1;
                    continue;
                }
                TokKind::LAngle => {
                    let ra = find_matching_angle(toks, i)?;
                    last_valid = Some(ra);
                    i = ra + 1;
                    continue;
                }
                TokKind::FatArrow => {
                    // Function type `(a: string) => void`
                }
                _ => return last_valid,
            }
            i += 1;
            continue;
        }
        match t.kind {
            TokKind::LParen => p += 1,
            TokKind::RParen => p = p.saturating_sub(1),
            TokKind::LBrace => b += 1,
            TokKind::RBrace => b = b.saturating_sub(1),
            TokKind::LBracket => k += 1,
            TokKind::RBracket => k = k.saturating_sub(1),
            TokKind::LAngle => a += 1,
            TokKind::RAngle => a = a.saturating_sub(1),
            _ => {}
        }
        last_valid = Some(i);
        i += 1;
    }

    last_valid
}

fn find_matching_paren(toks: &[Tok], open_idx: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (idx, t) in toks.iter().enumerate().skip(open_idx) {
        match t.kind {
            TokKind::LParen => depth += 1,
            TokKind::RParen => {
                depth -= 1;
                if depth == 0 {
                    return Some(idx);
                }
            }
            _ => {}
        }
    }
    None
}

fn find_matching_brace(toks: &[Tok], open_idx: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (idx, t) in toks.iter().enumerate().skip(open_idx) {
        match t.kind {
            TokKind::LBrace => depth += 1,
            TokKind::RBrace => {
                depth -= 1;
                if depth == 0 {
                    return Some(idx);
                }
            }
            _ => {}
        }
    }
    None
}

fn find_matching_bracket(toks: &[Tok], open_idx: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (idx, t) in toks.iter().enumerate().skip(open_idx) {
        match t.kind {
            TokKind::LBracket => depth += 1,
            TokKind::RBracket => {
                depth -= 1;
                if depth == 0 {
                    return Some(idx);
                }
            }
            _ => {}
        }
    }
    None
}

fn find_matching_angle(toks: &[Tok], open_idx: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut p = 0usize;
    let mut b = 0usize;
    let mut k = 0usize;
    for (idx, t) in toks.iter().enumerate().skip(open_idx) {
        match t.kind {
            TokKind::LParen => p += 1,
            TokKind::RParen => {
                if p == 0 {
                    return None;
                }
                p -= 1;
            }
            TokKind::LBrace => b += 1,
            TokKind::RBrace => {
                if b == 0 {
                    return None;
                }
                b -= 1;
            }
            TokKind::LBracket => k += 1,
            TokKind::RBracket => {
                if k == 0 {
                    return None;
                }
                k -= 1;
            }
            TokKind::LAngle => depth += 1,
            TokKind::RAngle => {
                depth -= 1;
                if depth == 0 && p == 0 && b == 0 && k == 0 {
                    return Some(idx);
                }
            }
            TokKind::Semi if p == 0 && b == 0 && k == 0 => return None,
            _ => {}
        }
    }
    None
}

fn can_start_regex(src: &str, toks: &[Tok]) -> bool {
    let Some(prev) = toks.last() else {
        return true;
    };
    match prev.kind {
        TokKind::LParen
        | TokKind::LBrace
        | TokKind::LBracket
        | TokKind::Comma
        | TokKind::Semi
        | TokKind::Colon
        | TokKind::Question
        | TokKind::Equal
        | TokKind::FatArrow
        | TokKind::LAngle
        | TokKind::Bang
        | TokKind::Pipe
        | TokKind::Amp
        | TokKind::Punct => true,
        TokKind::Ident => matches!(
            prev.text(src),
            "return"
                | "throw"
                | "case"
                | "typeof"
                | "void"
                | "delete"
                | "yield"
                | "await"
                | "in"
                | "of"
                | "instanceof"
                | "else"
                | "do"
                | "as"
                | "satisfies"
        ),
        _ => false,
    }
}

fn tokenize(source: &str) -> Result<Vec<Tok>, String> {
    let bytes = source.as_bytes();
    let n = bytes.len();
    let mut toks = Vec::new();
    let mut i = 0usize;
    let mut newline_pending = false;
    let mut brace_depth = 0usize;
    let mut template_brace_stack: Vec<usize> = Vec::new();

    while i < n {
        let b = bytes[i];
        if b == b'\n' || b == b'\r' {
            newline_pending = true;
            i += 1;
            continue;
        }
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }

        // Comments
        if b == b'/' && i + 1 < n && bytes[i + 1] == b'/' {
            i += 2;
            while i < n && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if b == b'/' && i + 1 < n && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < n && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                if bytes[i] == b'\n' {
                    newline_pending = true;
                }
                i += 1;
            }
            i = (i + 2).min(n);
            continue;
        }

        // Regex literal
        if b == b'/' && can_start_regex(source, &toks) {
            let start = i;
            i += 1;
            let mut in_class = false;
            while i < n {
                let c = bytes[i];
                if c == b'\\' && i + 1 < n {
                    i += 2;
                    continue;
                }
                if c == b'[' {
                    in_class = true;
                } else if c == b']' {
                    in_class = false;
                } else if c == b'/' && !in_class {
                    i += 1;
                    break;
                } else if c == b'\n' {
                    break;
                }
                i += 1;
            }
            while i < n && bytes[i].is_ascii_alphabetic() {
                i += 1;
            }
            toks.push(Tok {
                kind: TokKind::Regex,
                start,
                end: i,
                newline_before: newline_pending,
            });
            newline_pending = false;
            continue;
        }

        // Strings `'...'` and `"..."`
        if b == b'\'' || b == b'"' {
            let quote = b;
            let start = i;
            i += 1;
            while i < n {
                if bytes[i] == b'\\' && i + 1 < n {
                    i += 2;
                    continue;
                }
                if bytes[i] == quote {
                    i += 1;
                    break;
                }
                i += 1;
            }
            toks.push(Tok {
                kind: TokKind::String,
                start,
                end: i,
                newline_before: newline_pending,
            });
            newline_pending = false;
            continue;
        }

        // Template literal start `` `... ``
        if b == b'`' {
            let start = i;
            i += 1;
            let mut is_head = false;
            while i < n {
                if bytes[i] == b'\\' && i + 1 < n {
                    i += 2;
                    continue;
                }
                if bytes[i] == b'$' && i + 1 < n && bytes[i + 1] == b'{' {
                    i += 2;
                    is_head = true;
                    break;
                }
                if bytes[i] == b'`' {
                    i += 1;
                    break;
                }
                i += 1;
            }
            if is_head {
                template_brace_stack.push(brace_depth);
                brace_depth += 1;
                toks.push(Tok {
                    kind: TokKind::TemplateHead,
                    start,
                    end: i,
                    newline_before: newline_pending,
                });
            } else {
                toks.push(Tok {
                    kind: TokKind::TemplateFull,
                    start,
                    end: i,
                    newline_before: newline_pending,
                });
            }
            newline_pending = false;
            continue;
        }

        // Template continuation `}`
        if b == b'}' && matches!(template_brace_stack.last(), Some(&d) if d + 1 == brace_depth) {
            let start = i;
            i += 1;
            let mut is_middle = false;
            while i < n {
                if bytes[i] == b'\\' && i + 1 < n {
                    i += 2;
                    continue;
                }
                if bytes[i] == b'$' && i + 1 < n && bytes[i + 1] == b'{' {
                    i += 2;
                    is_middle = true;
                    break;
                }
                if bytes[i] == b'`' {
                    i += 1;
                    break;
                }
                i += 1;
            }
            if is_middle {
                toks.push(Tok {
                    kind: TokKind::TemplateMiddle,
                    start,
                    end: i,
                    newline_before: newline_pending,
                });
            } else {
                brace_depth = brace_depth.saturating_sub(1);
                template_brace_stack.pop();
                toks.push(Tok {
                    kind: TokKind::TemplateTail,
                    start,
                    end: i,
                    newline_before: newline_pending,
                });
            }
            newline_pending = false;
            continue;
        }

        // Identifiers / keywords (supports UTF-8 non-ASCII chars as part of identifiers)
        if b.is_ascii_alphabetic() || b == b'_' || b == b'$' || b >= 0x80 {
            let start = i;
            i += 1;
            while i < n
                && (bytes[i].is_ascii_alphanumeric()
                    || bytes[i] == b'_'
                    || bytes[i] == b'$'
                    || bytes[i] >= 0x80)
            {
                i += 1;
            }
            toks.push(Tok {
                kind: TokKind::Ident,
                start,
                end: i,
                newline_before: newline_pending,
            });
            newline_pending = false;
            continue;
        }

        // Numbers
        if b.is_ascii_digit() {
            let start = i;
            i += 1;
            while i < n
                && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'.' || bytes[i] == b'_')
            {
                i += 1;
            }
            toks.push(Tok {
                kind: TokKind::Number,
                start,
                end: i,
                newline_before: newline_pending,
            });
            newline_pending = false;
            continue;
        }

        // Multi-char punctuation
        let start = i;
        let kind = if b == b'=' && i + 1 < n && bytes[i + 1] == b'>' {
            i += 2;
            TokKind::FatArrow
        } else if b == b'.' && i + 2 < n && bytes[i + 1] == b'.' && bytes[i + 2] == b'.' {
            i += 3;
            TokKind::Spread
        } else if matches!(b, b'=' | b'!' | b'<' | b'>') && i + 1 < n && bytes[i + 1] == b'=' {
            i += 2;
            if i < n && bytes[i] == b'=' {
                i += 1;
            }
            TokKind::Punct
        } else if (b == b'<' && i + 1 < n && bytes[i + 1] == b'<')
            || (b == b'>' && i + 1 < n && bytes[i + 1] == b'>')
            || (b == b'&' && i + 1 < n && bytes[i + 1] == b'&')
            || (b == b'|' && i + 1 < n && bytes[i + 1] == b'|')
            || (b == b'?' && i + 1 < n && (bytes[i + 1] == b'?' || bytes[i + 1] == b'.'))
        {
            i += 2;
            if b == b'>' && i < n && bytes[i] == b'>' {
                i += 1;
            }
            TokKind::Punct
        } else {
            i += 1;
            match b {
                b'(' => TokKind::LParen,
                b')' => TokKind::RParen,
                b'{' => {
                    brace_depth += 1;
                    TokKind::LBrace
                }
                b'}' => {
                    brace_depth = brace_depth.saturating_sub(1);
                    TokKind::RBrace
                }
                b'[' => TokKind::LBracket,
                b']' => TokKind::RBracket,
                b'<' => TokKind::LAngle,
                b'>' => TokKind::RAngle,
                b':' => TokKind::Colon,
                b'?' => TokKind::Question,
                b';' => TokKind::Semi,
                b',' => TokKind::Comma,
                b'=' => TokKind::Equal,
                b'.' => TokKind::Dot,
                b'!' => TokKind::Bang,
                b'|' => TokKind::Pipe,
                b'&' => TokKind::Amp,
                _ => TokKind::Punct,
            }
        };

        toks.push(Tok {
            kind,
            start,
            end: i,
            newline_before: newline_pending,
        });
        newline_pending = false;
    }

    Ok(toks)
}

#[cfg(test)]
mod tests {
    use super::strip_typescript_for_sandbox;

    #[test]
    fn strips_interfaces_types_params_generics_and_export_default() {
        let ts = r#"
import type { ToolContext } from "./types";

interface InputShape {
  items: { name: string; count?: number }[];
}

type OutShape = {
  total: number;
  tags: Array<string>;
};

const identity = <T,>(v: T): T => v;

function pickName(item: { name: string }, fallback: string = "n/a"): string {
  return (item.name as string | undefined) ?? fallback;
}

export default async function (input: InputShape, ctx: ToolContext): Promise<OutShape> {
  const seen = new Set<string>();
  const label: string = `count: ${input.items.length as number}`;
  const ternaryCheck = input.items.length > 0 ? pickName(input.items[0]!) : "none";
  void label;
  void identity(ternaryCheck);
  for (const row of input.items) {
    seen.add(row.name);
  }
  return { total: seen.size, tags: [...seen] } satisfies OutShape;
}
"#;
        let js = strip_typescript_for_sandbox(ts).expect("strip succeeds");
        assert!(js.contains("var __marklet_default__ = async function"));
        assert!(!js.contains("interface InputShape"));
        assert!(!js.contains("type OutShape"));
        assert!(!js.contains("as string"));
        assert!(!js.contains("satisfies OutShape"));
        assert!(js.contains("new Set ()") || js.contains("new Set(") || js.contains("new Set   "));
        // Verify QuickJS compiles stripped output cleanly
        use rquickjs::CatchResultExt;
        let rt = rquickjs::Runtime::new().unwrap();
        let ctx = rquickjs::Context::full(&rt).unwrap();
        ctx.with(|qctx| {
            qctx.compile(js.as_str(), "test.js", true)
                .catch(&qctx)
                .unwrap_or_else(|e| panic!("QuickJS compile failed: {e}\n---JS---\n{js}"));
        });
    }

    #[test]
    fn rejects_non_type_imports_in_sandbox() {
        let ts = r#"
import fs from "node:fs";
export default async function () { return fs.existsSync("."); }
"#;
        let err = strip_typescript_for_sandbox(ts).unwrap_err();
        assert!(err.contains("runtime"));
    }
}
