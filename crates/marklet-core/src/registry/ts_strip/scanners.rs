use std::ops::Range;

use super::lexer::{Tok, TokKind};

pub(super) fn is_dot_rhs(toks: &[Tok], idx: usize) -> bool {
    idx > 0 && toks[idx - 1].kind == TokKind::Dot
}

pub(super) fn is_obj_key(toks: &[Tok], idx: usize) -> bool {
    idx + 1 < toks.len() && toks[idx + 1].kind == TokKind::Colon
}

pub(super) fn is_expr_end(tok: Tok, src: &str) -> bool {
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

pub(super) fn is_statement_start(src: &str, toks: &[Tok], i: usize) -> bool {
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

pub(super) fn scan_statement_end(src: &str, toks: &[Tok], start: usize) -> usize {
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

pub(super) fn scan_export_brace_stmt(toks: &[Tok], lbrace_idx: usize) -> usize {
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

pub(super) fn scan_interface_end(toks: &[Tok], start: usize) -> Option<usize> {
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

pub(super) fn scan_type_alias_end(toks: &[Tok], src: &str, start: usize) -> usize {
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
            _ => {
                let close_n = closing_angle_count(t, src);
                if close_n > 0 {
                    angle = angle.saturating_sub(close_n);
                }
            }
        }
        i += 1;
    }
    toks.len().saturating_sub(1)
}

pub(super) fn scan_declare_end(toks: &[Tok], src: &str, start: usize) -> usize {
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

pub(super) fn strip_var_decl_types(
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
                    _ => {
                        let close_n = closing_angle_count(t, src);
                        if close_n > 0 {
                            a = a.saturating_sub(close_n);
                        }
                    }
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

pub(super) fn is_arrow_or_method_params(toks: &[Tok], src: &str, lp_idx: usize, rp_idx: usize) -> bool {
    let next = rp_idx + 1;
    if next >= toks.len() {
        return false;
    }
    if toks[next].kind == TokKind::FatArrow {
        return true;
    }
    if toks[next].kind == TokKind::Colon {
        if find_return_type_end(toks, src, next + 1, false).is_some() {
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

pub(super) fn strip_param_list_inner(
    toks: &[Tok],
    src: &str,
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
                            _ => {
                                let close_n = closing_angle_count(ct, src);
                                if close_n > 0 {
                                    a = a.saturating_sub(close_n);
                                }
                            }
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
fn find_return_type_end(
    toks: &[Tok],
    src: &str,
    type_start: usize,
    allow_brace_only: bool,
) -> Option<(usize, usize)> {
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
            _ => {
                let close_n = closing_angle_count(t, src);
                if close_n > 0 {
                    a = a.saturating_sub(close_n);
                }
            }
        }
        i += 1;
    }
    None
}

pub(super) fn try_strip_return_type(
    toks: &[Tok],
    src: &str,
    rp_idx: usize,
    is_function_kw: bool,
    erasures: &mut Vec<Range<usize>>,
) -> Option<usize> {
    let colon_idx = rp_idx + 1;
    if colon_idx >= toks.len() || toks[colon_idx].kind != TokKind::Colon {
        return None;
    }
    let (end_type_idx, body_idx) = find_return_type_end(toks, src, colon_idx + 1, is_function_kw)?;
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
pub(super) fn scan_inline_type_expr(toks: &[Tok], src: &str, start: usize) -> Option<usize> {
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
                    let ra = find_matching_angle(toks, src, i)?;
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
            _ => {
                let close_n = closing_angle_count(t, src);
                if close_n > 0 {
                    a = a.saturating_sub(close_n);
                }
            }
        }
        last_valid = Some(i);
        i += 1;
    }

    last_valid
}

pub(super) fn find_matching_paren(toks: &[Tok], open_idx: usize) -> Option<usize> {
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

pub(super) fn find_matching_brace(toks: &[Tok], open_idx: usize) -> Option<usize> {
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

pub(super) fn find_matching_bracket(toks: &[Tok], open_idx: usize) -> Option<usize> {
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

fn closing_angle_count(tok: Tok, src: &str) -> usize {
    match tok.kind {
        TokKind::RAngle => 1,
        TokKind::Punct => match tok.text(src) {
            ">>" => 2,
            ">>>" => 3,
            _ => 0,
        },
        _ => 0,
    }
}

pub(super) fn find_matching_angle(toks: &[Tok], src: &str, open_idx: usize) -> Option<usize> {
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
            TokKind::Semi if p == 0 && b == 0 && k == 0 => return None,
            _ => {
                let close_n = closing_angle_count(*t, src);
                if close_n > 0 {
                    if depth >= close_n {
                        depth -= close_n;
                        if depth == 0 && p == 0 && b == 0 && k == 0 {
                            return Some(idx);
                        }
                    } else if p == 0 && b == 0 && k == 0 {
                        return None;
                    }
                }
            }
        }
    }
    None
}
