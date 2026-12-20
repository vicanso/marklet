//! Line-preserving JSX-to-TypeScript transformer for workspace `panels/*.tsx`.
//!
//! Converts JSX elements and fragments into reactive getter-based `__marklet_jsx(...)` calls
//! without disturbing TypeScript generic syntax (`signal<Item[]>([])`, `Array<T>`, `x as Foo<Bar>`)
//! so `strip_typescript_module` can erase type annotations cleanly afterward.

use std::collections::{BTreeSet, HashMap};
use std::sync::{Mutex, OnceLock};

use sha2::{Digest, Sha256};

const TSX_TRANSFORM_CACHE_CAP: usize = 64;

fn tsx_transform_cache() -> &'static Mutex<HashMap<[u8; 32], (String, Vec<String>)>> {
    static CACHE: OnceLock<Mutex<HashMap<[u8; 32], (String, Vec<String>)>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PrevToken {
    ExprStart,
    Ident(bool), // true if keyword allowing following expression (`return`, `await`, `typeof`, ...)
    Other,
}

fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_' || b == b'$'
}

fn is_ident_continue(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'$'
}

fn is_expr_keyword(word: &str) -> bool {
    matches!(
        word,
        "return"
            | "throw"
            | "yield"
            | "await"
            | "else"
            | "case"
            | "default"
            | "typeof"
            | "void"
            | "delete"
            | "in"
            | "of"
            | "instanceof"
            | "do"
    )
}

struct Parser<'a> {
    src: &'a str,
    bytes: &'a [u8],
    pos: usize,
    tags: BTreeSet<String>,
    line_starts: Vec<usize>,
}

impl<'a> Parser<'a> {
    fn new(src: &'a str) -> Self {
        let bytes = src.as_bytes();
        let mut line_starts = Vec::with_capacity(64);
        line_starts.push(0);
        for (idx, &b) in bytes.iter().enumerate() {
            if b == b'\n' {
                line_starts.push(idx + 1);
            }
        }
        Self {
            src,
            bytes,
            pos: 0,
            tags: BTreeSet::new(),
            line_starts,
        }
    }

    fn line_at(&self, offset: usize) -> usize {
        self.line_starts
            .partition_point(|&s| s <= offset.min(self.bytes.len()))
            .max(1)
    }

    fn skip_ws_and_comments_into(&mut self, out: Option<&mut String>) {
        let n = self.bytes.len();
        let mut buf = out;
        while self.pos < n {
            let b = self.bytes[self.pos];
            if b.is_ascii_whitespace() {
                if let Some(ref mut o) = buf {
                    o.push(b as char);
                }
                self.pos += 1;
                continue;
            }
            if b == b'/' && self.pos + 1 < n && self.bytes[self.pos + 1] == b'/' {
                let start = self.pos;
                self.pos += 2;
                while self.pos < n && self.bytes[self.pos] != b'\n' {
                    self.pos += 1;
                }
                if let Some(ref mut o) = buf {
                    o.push_str(&self.src[start..self.pos]);
                }
                continue;
            }
            if b == b'/' && self.pos + 1 < n && self.bytes[self.pos + 1] == b'*' {
                let start = self.pos;
                self.pos += 2;
                while self.pos + 1 < n
                    && !(self.bytes[self.pos] == b'*' && self.bytes[self.pos + 1] == b'/')
                {
                    self.pos += 1;
                }
                self.pos = (self.pos + 2).min(n);
                if let Some(ref mut o) = buf {
                    o.push_str(&self.src[start..self.pos]);
                }
                continue;
            }
            break;
        }
    }

    fn peek_non_ws_offset(&self, mut i: usize) -> Option<usize> {
        let n = self.bytes.len();
        while i < n {
            let b = self.bytes[i];
            if b.is_ascii_whitespace() {
                i += 1;
                continue;
            }
            if b == b'/' && i + 1 < n && self.bytes[i + 1] == b'/' {
                i += 2;
                while i < n && self.bytes[i] != b'\n' {
                    i += 1;
                }
                continue;
            }
            if b == b'/' && i + 1 < n && self.bytes[i + 1] == b'*' {
                i += 2;
                while i + 1 < n && !(self.bytes[i] == b'*' && self.bytes[i + 1] == b'/') {
                    i += 1;
                }
                i = (i + 2).min(n);
                continue;
            }
            return Some(i);
        }
        None
    }

    fn parse_code_until(
        &mut self,
        stop_at_rbrace: bool,
        out: &mut String,
    ) -> Result<(), String> {
        let n = self.bytes.len();
        let mut prev = PrevToken::ExprStart;
        let mut brace_depth = 0usize;

        while self.pos < n {
            let b = self.bytes[self.pos];

            if stop_at_rbrace && b == b'}' && brace_depth == 0 {
                return Ok(());
            }

            if b.is_ascii_whitespace() {
                out.push(b as char);
                self.pos += 1;
                continue;
            }

            // Line comment
            if b == b'/' && self.pos + 1 < n && self.bytes[self.pos + 1] == b'/' {
                let start = self.pos;
                self.pos += 2;
                while self.pos < n && self.bytes[self.pos] != b'\n' {
                    self.pos += 1;
                }
                out.push_str(&self.src[start..self.pos]);
                continue;
            }
            // Block comment
            if b == b'/' && self.pos + 1 < n && self.bytes[self.pos + 1] == b'*' {
                let start = self.pos;
                self.pos += 2;
                while self.pos + 1 < n
                    && !(self.bytes[self.pos] == b'*' && self.bytes[self.pos + 1] == b'/')
                {
                    self.pos += 1;
                }
                self.pos = (self.pos + 2).min(n);
                out.push_str(&self.src[start..self.pos]);
                continue;
            }

            // String literal
            if b == b'\'' || b == b'"' {
                let quote = b;
                let start = self.pos;
                self.pos += 1;
                while self.pos < n {
                    let c = self.bytes[self.pos];
                    if c == b'\\' && self.pos + 1 < n {
                        self.pos += 2;
                        continue;
                    }
                    self.pos += 1;
                    if c == quote {
                        break;
                    }
                }
                out.push_str(&self.src[start..self.pos]);
                prev = PrevToken::Other;
                continue;
            }

            // Template literal
            if b == b'`' {
                self.parse_template_literal(out)?;
                prev = PrevToken::Other;
                continue;
            }

            // Regex literal
            if b == b'/'
                && matches!(prev, PrevToken::ExprStart | PrevToken::Ident(true))
            {
                let start = self.pos;
                self.pos += 1;
                let mut in_class = false;
                while self.pos < n {
                    let c = self.bytes[self.pos];
                    if c == b'\\' && self.pos + 1 < n {
                        self.pos += 2;
                        continue;
                    }
                    if c == b'[' {
                        in_class = true;
                    } else if c == b']' {
                        in_class = false;
                    } else if c == b'/' && !in_class {
                        self.pos += 1;
                        break;
                    } else if c == b'\n' {
                        break;
                    }
                    self.pos += 1;
                }
                while self.pos < n && self.bytes[self.pos].is_ascii_alphabetic() {
                    self.pos += 1;
                }
                out.push_str(&self.src[start..self.pos]);
                prev = PrevToken::Other;
                continue;
            }

            // Potential JSX start
            if b == b'<'
                && matches!(prev, PrevToken::ExprStart | PrevToken::Ident(true))
                && self.looks_like_jsx_start()
            {
                let jsx_js = self.parse_jsx_element()?;
                out.push_str(&jsx_js);
                prev = PrevToken::Other;
                continue;
            }

            // Identifier / keyword
            if is_ident_start(b) {
                let start = self.pos;
                self.pos += 1;
                while self.pos < n && is_ident_continue(self.bytes[self.pos]) {
                    self.pos += 1;
                }
                let word = &self.src[start..self.pos];
                out.push_str(word);
                prev = PrevToken::Ident(is_expr_keyword(word));
                continue;
            }

            // Numbers
            if b.is_ascii_digit() {
                let start = self.pos;
                self.pos += 1;
                while self.pos < n
                    && (self.bytes[self.pos].is_ascii_alphanumeric()
                        || self.bytes[self.pos] == b'_'
                        || self.bytes[self.pos] == b'.')
                {
                    self.pos += 1;
                }
                out.push_str(&self.src[start..self.pos]);
                prev = PrevToken::Other;
                continue;
            }

            // Braces
            if b == b'{' {
                brace_depth += 1;
                out.push('{');
                self.pos += 1;
                prev = PrevToken::ExprStart;
                continue;
            }
            if b == b'}' {
                brace_depth = brace_depth.saturating_sub(1);
                out.push('}');
                self.pos += 1;
                prev = PrevToken::Other;
                continue;
            }

            // Fat arrow =>
            if b == b'=' && self.pos + 1 < n && self.bytes[self.pos + 1] == b'>' {
                out.push_str("=>");
                self.pos += 2;
                prev = PrevToken::ExprStart;
                continue;
            }

            // Two-char logical / equality / compound operators that leave RHS in expr start
            if self.pos + 1 < n {
                let two = &self.bytes[self.pos..self.pos + 2];
                if matches!(two, b"&&" | b"||" | b"??" | b"==" | b"!=" | b"<=" | b">=") {
                    out.push(two[0] as char);
                    out.push(two[1] as char);
                    self.pos += 2;
                    prev = PrevToken::ExprStart;
                    continue;
                }
                if matches!(two, b"++" | b"--") {
                    out.push(two[0] as char);
                    out.push(two[1] as char);
                    self.pos += 2;
                    prev = PrevToken::Other;
                    continue;
                }
            }

            // Single-char punctuation
            out.push(b as char);
            self.pos += 1;
            prev = if matches!(
                b,
                b'(' | b'[' | b',' | b';' | b':' | b'?' | b'=' | b'!' | b'+' | b'-' | b'*'
                    | b'/' | b'%' | b'<' | b'>' | b'&' | b'|' | b'^' | b'~'
            ) {
                PrevToken::ExprStart
            } else {
                PrevToken::Other
            };
        }
        Ok(())
    }

    fn parse_template_literal(&mut self, out: &mut String) -> Result<(), String> {
        let n = self.bytes.len();
        out.push('`');
        self.pos += 1;
        while self.pos < n {
            let b = self.bytes[self.pos];
            if b == b'\\' && self.pos + 1 < n {
                out.push(b as char);
                out.push(self.bytes[self.pos + 1] as char);
                self.pos += 2;
                continue;
            }
            if b == b'`' {
                out.push('`');
                self.pos += 1;
                return Ok(());
            }
            if b == b'$' && self.pos + 1 < n && self.bytes[self.pos + 1] == b'{' {
                out.push_str("${");
                self.pos += 2;
                self.parse_code_until(true, out)?;
                if self.pos < n && self.bytes[self.pos] == b'}' {
                    out.push('}');
                    self.pos += 1;
                }
                continue;
            }
            let Some(ch) = self.src[self.pos..].chars().next() else {
                break;
            };
            out.push(ch);
            self.pos += ch.len_utf8();
        }
        Ok(())
    }

    fn looks_like_jsx_start(&self) -> bool {
        let n = self.bytes.len();
        let Some(after_lt) = self.peek_non_ws_offset(self.pos + 1) else {
            return false;
        };
        if self.bytes[after_lt] == b'>' {
            // Fragment `<>`
            return true;
        }
        if !is_ident_start(self.bytes[after_lt]) {
            return false;
        }
        // Scan tag identifier (plus optional dotted access `A.B`)
        let mut p = after_lt + 1;
        while p < n && (is_ident_continue(self.bytes[p]) || self.bytes[p] == b'.') {
            p += 1;
        }
        let Some(after_tag) = self.peek_non_ws_offset(p) else {
            return false;
        };
        // `<T, ...>`, `<T extends ...>`, `<T = ...>` are TS generics, never JSX
        if matches!(self.bytes[after_tag], b',' | b'=') {
            return false;
        }
        if self.src[after_tag..].starts_with("extends")
            && self
                .bytes
                .get(after_tag + 7)
                .is_none_or(|b| !is_ident_continue(*b))
        {
            return false;
        }
        if self.bytes[after_tag] == b':' {
            return false;
        }
        if self.bytes[after_tag] == b'>' {
            // Disambiguate `<T>(x: T) => ...` vs `<View>...</View>`
            if let Some(after_gt) = self.peek_non_ws_offset(after_tag + 1)
                && self.bytes[after_gt] == b'('
            {
                let tag = &self.src[after_lt..p];
                let close_needle = format!("</{tag}>");
                return self.src[after_gt..].contains(&close_needle);
            }
            return true;
        }
        if self.bytes[after_tag] == b'/' && self.bytes.get(after_tag + 1) == Some(&b'>') {
            return true;
        }
        is_ident_start(self.bytes[after_tag])
            || (self.bytes[after_tag] == b'{'
                && self.src[after_tag + 1..].trim_start().starts_with("..."))
    }

    fn parse_jsx_tag_name(&mut self) -> Result<String, String> {
        let start_pos = self.pos;
        self.skip_ws_and_comments_into(None);
        let start = self.pos;
        if self.pos >= self.bytes.len() || !is_ident_start(self.bytes[self.pos]) {
            return Err(format!(
                "JSX syntax error on line {}: expected tag name",
                self.line_at(start_pos)
            ));
        }
        self.pos += 1;
        while self.pos < self.bytes.len()
            && (is_ident_continue(self.bytes[self.pos])
                || self.bytes[self.pos] == b'.'
                || self.bytes[self.pos] == b'-')
        {
            self.pos += 1;
        }
        Ok(self.src[start..self.pos].to_string())
    }

    fn parse_jsx_element(&mut self) -> Result<String, String> {
        let open_pos = self.pos;
        debug_assert_eq!(self.bytes[self.pos], b'<');
        self.pos += 1; // consume '<'
        self.skip_ws_and_comments_into(None);

        // Fragment `<>...</>`
        if self.pos < self.bytes.len() && self.bytes[self.pos] == b'>' {
            self.pos += 1;
            let children_expr = self.parse_jsx_children("")?;
            return Ok(format!(
                "__marklet_jsx(__marklet_frag, null, {children_expr})"
            ));
        }

        let tag = self.parse_jsx_tag_name()?;
        let root_tag = tag.split('.').next().unwrap_or(tag.as_str());
        self.tags.insert(root_tag.to_string());

        let mut prop_entries: Vec<String> = Vec::new();
        let mut spread_parts: Vec<String> = Vec::new();
        let mut has_children_prop = false;

        let self_closing = loop {
            self.skip_ws_and_comments_into(None);
            if self.pos >= self.bytes.len() {
                return Err(format!(
                    "JSX syntax error: unclosed `<{tag}>` started on line {}",
                    self.line_at(open_pos)
                ));
            }
            if self.bytes[self.pos] == b'/' && self.bytes.get(self.pos + 1) == Some(&b'>') {
                self.pos += 2;
                break true;
            }
            if self.bytes[self.pos] == b'>' {
                self.pos += 1;
                break false;
            }
            if self.bytes[self.pos] == b'{' {
                self.pos += 1;
                self.skip_ws_and_comments_into(None);
                if !self.src[self.pos..].starts_with("...") {
                    return Err(format!(
                        "JSX syntax error on line {}: expected `{{...spread}}` attribute",
                        self.line_at(self.pos)
                    ));
                }
                self.pos += 3;
                let mut expr = String::new();
                self.parse_code_until(true, &mut expr)?;
                if self.pos >= self.bytes.len() || self.bytes[self.pos] != b'}' {
                    return Err(format!(
                        "JSX syntax error on line {}: unclosed spread attribute",
                        self.line_at(self.pos)
                    ));
                }
                self.pos += 1;
                if !prop_entries.is_empty() {
                    spread_parts.push(format!("({{ {} }})", prop_entries.join(", ")));
                    prop_entries.clear();
                }
                spread_parts.push(format!("({expr})"));
                continue;
            }

            // Attribute name
            let attr_start = self.pos;
            if !is_ident_start(self.bytes[self.pos]) {
                return Err(format!(
                    "JSX syntax error on line {}: invalid attribute in `<{tag}>`",
                    self.line_at(self.pos)
                ));
            }
            self.pos += 1;
            while self.pos < self.bytes.len()
                && (is_ident_continue(self.bytes[self.pos]) || self.bytes[self.pos] == b'-')
            {
                self.pos += 1;
            }
            let attr_name = &self.src[attr_start..self.pos];
            if attr_name == "children" {
                has_children_prop = true;
            }
            let key_lit = serde_json::to_string(attr_name).unwrap_or_else(|_| format!("\"{attr_name}\""));
            self.skip_ws_and_comments_into(None);
            if self.pos < self.bytes.len() && self.bytes[self.pos] == b'=' {
                self.pos += 1;
                self.skip_ws_and_comments_into(None);
                if self.pos >= self.bytes.len() {
                    return Err(format!(
                        "JSX syntax error on line {}: expected value for attribute `{attr_name}`",
                        self.line_at(self.pos)
                    ));
                }
                let q = self.bytes[self.pos];
                if q == b'"' || q == b'\'' {
                    self.pos += 1;
                    let s_start = self.pos;
                    while self.pos < self.bytes.len() {
                        if self.bytes[self.pos] == b'\\' && self.pos + 1 < self.bytes.len() {
                            self.pos += 2;
                            continue;
                        }
                        if self.bytes[self.pos] == q {
                            break;
                        }
                        self.pos += 1;
                    }
                    let raw_inner = &self.src[s_start..self.pos];
                    if self.pos < self.bytes.len() {
                        self.pos += 1;
                    }
                    let str_lit = if q == b'"' {
                        format!("\"{raw_inner}\"")
                    } else {
                        let escaped = raw_inner.replace('"', "\\\"");
                        format!("\"{escaped}\"")
                    };
                    prop_entries.push(format!("{key_lit}: {str_lit}"));
                } else if q == b'{' {
                    self.pos += 1;
                    let mut expr = String::new();
                    self.parse_code_until(true, &mut expr)?;
                    if self.pos >= self.bytes.len() || self.bytes[self.pos] != b'}' {
                        return Err(format!(
                            "JSX syntax error on line {}: unclosed `{{` for `{attr_name}`",
                            self.line_at(self.pos)
                        ));
                    }
                    self.pos += 1;
                    let trimmed = expr.trim();
                    prop_entries.push(format!("get {key_lit}() {{ return ({trimmed}); }}"));
                } else {
                    return Err(format!(
                        "JSX syntax error on line {}: expected quoted string or `{{expr}}` for `{attr_name}`",
                        self.line_at(self.pos)
                    ));
                }
            } else {
                prop_entries.push(format!("{key_lit}: true"));
            }
        };

        let props_expr = if spread_parts.is_empty() {
            if prop_entries.is_empty() {
                "null".to_string()
            } else {
                format!("{{ {} }}", prop_entries.join(", "))
            }
        } else {
            if !prop_entries.is_empty() {
                spread_parts.push(format!("({{ {} }})", prop_entries.join(", ")));
            }
            format!("__marklet_merge_props([{}])", spread_parts.join(", "))
        };

        let tag_expr = if tag
            .as_bytes()
            .first()
            .is_some_and(|c| c.is_ascii_lowercase())
            && !tag.contains('.')
        {
            serde_json::to_string(&tag).unwrap_or_else(|_| format!("\"{tag}\""))
        } else {
            tag.clone()
        };

        if self_closing {
            Ok(format!("__marklet_jsx({tag_expr}, {props_expr}, null)"))
        } else {
            let children_expr = self.parse_jsx_children(&tag)?;
            if has_children_prop && children_expr == "null" {
                Ok(format!("__marklet_jsx({tag_expr}, {props_expr}, null)"))
            } else {
                Ok(format!(
                    "__marklet_jsx({tag_expr}, {props_expr}, {children_expr})"
                ))
            }
        }
    }

    fn parse_jsx_children(&mut self, expected_tag: &str) -> Result<String, String> {
        let open_pos = self.pos;
        let mut child_exprs: Vec<String> = Vec::new();
        let n = self.bytes.len();
        let mut text_start = self.pos;

        loop {
            if self.pos >= n {
                return Err(format!(
                    "JSX syntax error: expected closing `</{expected_tag}>` for element opened on line {}",
                    self.line_at(open_pos)
                ));
            }
            let b = self.bytes[self.pos];
            if b == b'<' {
                if self.pos > text_start
                    && let Some(text_node) = normalize_jsx_text(&self.src[text_start..self.pos])
                {
                    child_exprs.push(
                        serde_json::to_string(&text_node).map_err(|e| e.to_string())?,
                    );
                }
                if self.pos + 1 < n && self.bytes[self.pos + 1] == b'/' {
                    // Closing tag `</Tag>` or `</>`
                    self.pos += 2;
                    self.skip_ws_and_comments_into(None);
                    let close_tag = if self.pos < n && self.bytes[self.pos] == b'>' {
                        String::new()
                    } else {
                        self.parse_jsx_tag_name()?
                    };
                    self.skip_ws_and_comments_into(None);
                    if self.pos >= n || self.bytes[self.pos] != b'>' {
                        return Err(format!(
                            "JSX syntax error on line {}: malformed closing tag",
                            self.line_at(self.pos)
                        ));
                    }
                    self.pos += 1;
                    if close_tag != expected_tag {
                        return Err(format!(
                            "JSX syntax error on line {}: expected `</{expected_tag}>`, found `</{close_tag}>`",
                            self.line_at(self.pos)
                        ));
                    }
                    break;
                }
                let el = self.parse_jsx_element()?;
                child_exprs.push(el);
                text_start = self.pos;
                continue;
            }

            if b == b'{' {
                if self.pos > text_start
                    && let Some(text_node) = normalize_jsx_text(&self.src[text_start..self.pos])
                {
                    child_exprs.push(
                        serde_json::to_string(&text_node).map_err(|e| e.to_string())?,
                    );
                }
                self.pos += 1;
                let mut expr = String::new();
                self.parse_code_until(true, &mut expr)?;
                if self.pos >= n || self.bytes[self.pos] != b'}' {
                    return Err(format!(
                        "JSX syntax error on line {}: unclosed `{{` child expression",
                        self.line_at(self.pos)
                    ));
                }
                self.pos += 1;
                let trimmed = strip_js_comments(expr.trim());
                if !trimmed.is_empty() {
                    child_exprs.push(format!("({trimmed})"));
                }
                text_start = self.pos;
                continue;
            }

            self.pos += 1;
        }

        if child_exprs.is_empty() {
            Ok("null".to_string())
        } else if child_exprs.len() == 1 {
            Ok(format!("() => {}", child_exprs[0]))
        } else {
            Ok(format!("() => [{}]", child_exprs.join(", ")))
        }
    }
}

fn strip_js_comments(raw: &str) -> &str {
    let mut s = raw.trim();
    loop {
        if let Some(rest) = s.strip_prefix("/*") {
            if let Some(end) = rest.find("*/") {
                s = rest[end + 2..].trim();
                continue;
            }
        }
        break;
    }
    s
}

fn normalize_jsx_text(raw: &str) -> Option<String> {
    if !raw.contains('\n') && !raw.contains('\r') {
        return if raw.is_empty() {
            None
        } else {
            Some(raw.to_string())
        };
    }
    let raw_lines: Vec<&str> = raw.split('\n').map(|l| l.trim_end_matches('\r')).collect();
    let last_idx = raw_lines.len().saturating_sub(1);
    let mut kept: Vec<&str> = Vec::new();
    for (idx, line) in raw_lines.iter().enumerate() {
        let mut s = *line;
        if idx > 0 {
            s = s.trim_start_matches([' ', '\t']);
        }
        if idx < last_idx {
            s = s.trim_end_matches([' ', '\t']);
        }
        if !s.is_empty() {
            kept.push(s);
        }
    }
    if kept.is_empty() {
        None
    } else {
        Some(kept.join(" "))
    }
}

/// Transforms TSX syntax into TypeScript (preserving TS types for `ts_strip` and collecting JSX tags).
pub fn transform_tsx_to_ts(source: &str) -> Result<(String, Vec<String>), String> {
    let key: [u8; 32] = Sha256::digest(source.as_bytes()).into();
    if let Ok(cache) = tsx_transform_cache().lock()
        && let Some(hit) = cache.get(&key)
    {
        return Ok(hit.clone());
    }
    let mut parser = Parser::new(source);
    let mut out = String::with_capacity(source.len() + 128);
    parser.parse_code_until(false, &mut out)?;
    let result = (out, parser.tags.into_iter().collect::<Vec<_>>());
    if let Ok(mut cache) = tsx_transform_cache().lock() {
        if cache.len() >= TSX_TRANSFORM_CACHE_CAP {
            cache.clear();
        }
        cache.insert(key, result.clone());
    }
    Ok(result)
}
