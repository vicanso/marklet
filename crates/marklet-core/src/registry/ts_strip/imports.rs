use std::ops::Range;

use super::lexer::{Tok, TokKind};
use super::scanners::{
    scan_declare_end, scan_export_brace_stmt, scan_interface_end, scan_statement_end,
    scan_type_alias_end,
};

pub(super) fn unquote_js_string(lit: &str) -> String {
    let bytes = lit.as_bytes();
    if bytes.len() < 2 {
        return lit.to_string();
    }
    let inner = &lit[1..lit.len() - 1];
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            if let Some(next) = chars.next() {
                match next {
                    'n' => out.push('\n'),
                    'r' => out.push('\r'),
                    't' => out.push('\t'),
                    '\\' => out.push('\\'),
                    '\'' => out.push('\''),
                    '"' => out.push('"'),
                    other => out.push(other),
                }
            }
        } else {
            out.push(ch);
        }
    }
    out
}

fn find_matching_brace(toks: &[Tok], lbrace_idx: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (idx, tok) in toks.iter().enumerate().skip(lbrace_idx) {
        match tok.kind {
            TokKind::LBrace => depth += 1,
            TokKind::RBrace => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(idx);
                }
            }
            _ => {}
        }
    }
    None
}

pub(super) fn extract_module_specifier(src: &str, toks: &[Tok], start: usize, end_idx: usize) -> Option<String> {
    if start + 1 <= end_idx && toks[start + 1].kind == TokKind::String {
        return Some(unquote_js_string(toks[start + 1].text(src)));
    }
    for k in (start..=end_idx).rev() {
        if toks[k].kind == TokKind::String
            && k > start
            && toks[k - 1].kind == TokKind::Ident
            && toks[k - 1].text(src) == "from"
        {
            return Some(unquote_js_string(toks[k].text(src)));
        }
    }
    None
}

/// Strip inline `type Foo` specifiers inside `{ ... }` import/export lists.
/// Returns `(rbrace_idx, all_items_erased, had_any_items)`.
fn strip_inline_type_specifiers(
    src: &str,
    toks: &[Tok],
    lbrace_idx: usize,
    erasures: &mut Vec<Range<usize>>,
) -> (usize, bool, bool) {
    let Some(rbrace_idx) = find_matching_brace(toks, lbrace_idx) else {
        return (lbrace_idx, false, false);
    };

    #[derive(Clone, Copy)]
    struct ItemSpan {
        start: usize,
        end: usize,
        comma_before: Option<usize>,
        comma_after: Option<usize>,
        is_type: bool,
    }

    let mut items: Vec<ItemSpan> = Vec::new();
    let mut cur_start = lbrace_idx + 1;
    let mut prev_comma: Option<usize> = None;

    for idx in (lbrace_idx + 1)..=rbrace_idx {
        let at_end = idx == rbrace_idx;
        let is_comma = !at_end && toks[idx].kind == TokKind::Comma;
        if at_end || is_comma {
            if cur_start < idx {
                let first = toks[cur_start];
                let item_len = idx - cur_start;
                let is_type = item_len >= 2
                    && first.kind == TokKind::Ident
                    && first.text(src) == "type"
                    && !(toks[cur_start + 1].kind == TokKind::Ident
                        && toks[cur_start + 1].text(src) == "as");
                items.push(ItemSpan {
                    start: cur_start,
                    end: idx,
                    comma_before: prev_comma,
                    comma_after: is_comma.then_some(idx),
                    is_type,
                });
            }
            if is_comma {
                prev_comma = Some(idx);
                cur_start = idx + 1;
            }
        }
    }

    if items.is_empty() {
        return (rbrace_idx, false, false);
    }

    let first_kept = items.iter().position(|it| !it.is_type);
    let Some(first_kept_idx) = first_kept else {
        return (rbrace_idx, true, true);
    };

    for (pos, item) in items.iter().enumerate() {
        if !item.is_type {
            continue;
        }
        if pos < first_kept_idx {
            let end_tok = item.comma_after.unwrap_or(item.end - 1);
            erasures.push(toks[item.start].start..toks[end_tok].end);
        } else {
            let start_tok = item.comma_before.unwrap_or(item.start);
            erasures.push(toks[start_tok].start..toks[item.end - 1].end);
        }
    }

    (rbrace_idx, false, true)
}

pub(super) fn handle_import_stmt(
    src: &str,
    toks: &[Tok],
    i: usize,
    stmt_start: bool,
    module_mode: bool,
    erasures: &mut Vec<Range<usize>>,
    imports: &mut Vec<String>,
) -> Result<Option<usize>, String> {
    let len = toks.len();
    if i > 0 && toks[i - 1].kind == TokKind::Dot {
        return Ok(None);
    }
    if i + 1 < len && toks[i + 1].kind == TokKind::Dot {
        return Ok(Some(i + 1));
    }
    if i + 1 < len && toks[i + 1].kind == TokKind::LParen {
        return Err(
            "Sandbox TypeScript tools cannot use dynamic import(); remove dynamic imports or switch tool `runtime` to `host`."
                .to_string(),
        );
    }
    if !stmt_start {
        return Ok(None);
    }

    let is_import_type = i + 1 < len
        && toks[i + 1].kind == TokKind::Ident
        && toks[i + 1].text(src) == "type"
        && toks
            .get(i + 2)
            .is_none_or(|t| t.kind != TokKind::Comma && !(t.kind == TokKind::Ident && t.text(src) == "from"));

    if is_import_type {
        let end_idx = scan_statement_end(src, toks, i);
        erasures.push(toks[i].start..toks[end_idx].end);
        return Ok(Some(end_idx + 1));
    }

    if !module_mode {
        return Err(
            "Sandbox TypeScript tools cannot import external modules; remove non-type imports or switch tool `runtime` to `host`."
                .to_string(),
        );
    }

    let end_idx = scan_statement_end(src, toks, i);
    let mut lbrace_idx = None;
    let mut has_default_or_ns = false;
    let mut comma_before_brace = None;
    for k in (i + 1)..=end_idx {
        if toks[k].kind == TokKind::Ident && toks[k].text(src) == "from" {
            break;
        }
        if toks[k].kind == TokKind::LBrace {
            lbrace_idx = Some(k);
            break;
        }
        if toks[k].kind == TokKind::Comma {
            comma_before_brace = Some(k);
        } else {
            has_default_or_ns = true;
        }
    }

    if let Some(lb) = lbrace_idx {
        let (rb, all_type, _) = strip_inline_type_specifiers(src, toks, lb, erasures);
        if all_type {
            if has_default_or_ns {
                let erase_start = comma_before_brace
                    .map(|c| toks[c].start)
                    .unwrap_or(toks[lb].start);
                erasures.push(erase_start..toks[rb].end);
            } else {
                erasures.push(toks[i].start..toks[end_idx].end);
                return Ok(Some(end_idx + 1));
            }
        }
    }

    if let Some(spec) = extract_module_specifier(src, toks, i, end_idx) {
        imports.push(spec);
    }
    Ok(Some(end_idx + 1))
}

pub(super) fn handle_export_stmt(
    src: &str,
    toks: &[Tok],
    i: usize,
    module_mode: bool,
    erasures: &mut Vec<Range<usize>>,
    replacements: &mut Vec<(Range<usize>, String)>,
    imports: &mut Vec<String>,
) -> Option<usize> {
    let len = toks.len();
    if i + 1 < len && toks[i + 1].kind == TokKind::Ident {
        let next_w = toks[i + 1].text(src);
        if next_w == "type" {
            let end_idx = if i + 2 < len && toks[i + 2].kind == TokKind::LBrace {
                let (_, _, _) = strip_inline_type_specifiers(src, toks, i + 2, erasures);
                scan_export_brace_stmt(toks, i + 2)
            } else {
                scan_type_alias_end(toks, src, i + 1)
            };
            let full_end = if module_mode {
                scan_statement_end(src, toks, end_idx).max(end_idx)
            } else {
                end_idx
            };
            erasures.push(toks[i].start..toks[full_end].end);
            return Some(full_end + 1);
        }
        if next_w == "interface" {
            if let Some(end_idx) = scan_interface_end(toks, i + 1) {
                erasures.push(toks[i].start..toks[end_idx].end);
                return Some(end_idx + 1);
            }
        }
        if next_w == "declare" {
            let end_idx = scan_declare_end(toks, src, i + 1);
            erasures.push(toks[i].start..toks[end_idx].end);
            return Some(end_idx + 1);
        }
        if next_w == "default" {
            if module_mode {
                return Some(i + 2);
            }
            replacements.push((
                toks[i].start..toks[i + 1].end,
                "var __marklet_default__ =".to_string(),
            ));
            return Some(i + 2);
        }
        if module_mode {
            return Some(i + 1);
        }
        erasures.push(toks[i].start..toks[i].end);
        return Some(i + 1);
    }

    if i + 1 < len && toks[i + 1].kind == TokKind::Punct && toks[i + 1].text(src) == "*" {
        let end_idx = scan_statement_end(src, toks, i);
        if module_mode {
            if let Some(spec) = extract_module_specifier(src, toks, i, end_idx) {
                imports.push(spec);
            }
            return Some(end_idx + 1);
        }
        erasures.push(toks[i].start..toks[end_idx].end);
        return Some(end_idx + 1);
    }

    if i + 1 < len && toks[i + 1].kind == TokKind::LBrace {
        if module_mode {
            let end_idx = scan_statement_end(src, toks, i);
            let (_, all_type, had_items) =
                strip_inline_type_specifiers(src, toks, i + 1, erasures);
            if had_items && all_type {
                erasures.push(toks[i].start..toks[end_idx].end);
                return Some(end_idx + 1);
            }
            if let Some(spec) = extract_module_specifier(src, toks, i, end_idx) {
                imports.push(spec);
            }
            return Some(end_idx + 1);
        }

        let end_idx = scan_export_brace_stmt(toks, i + 1);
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
                toks[i].start..toks[end_idx].end,
                format!("var __marklet_default__ = {ident};"),
            ));
        } else {
            erasures.push(toks[i].start..toks[end_idx].end);
        }
        return Some(end_idx + 1);
    }

    None
}
