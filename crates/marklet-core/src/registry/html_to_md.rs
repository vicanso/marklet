use std::fmt::Write;

/// Decodes common named HTML entities and numeric (`&#...;` / `&#x...;`) character references.
pub(crate) fn decode_html_entities(input: &str) -> String {
    if !input.contains('&') {
        return input.to_string();
    }
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after_amp = &rest[amp + 1..];
        if let Some(semi) = after_amp.find(';').filter(|&idx| idx > 0 && idx <= 12) {
            let entity = &after_amp[..semi];
            if let Some(decoded) = decode_entity_token(entity) {
                decoded.push_to(&mut out);
                rest = &after_amp[semi + 1..];
                continue;
            }
        }
        out.push('&');
        rest = after_amp;
    }
    out.push_str(rest);
    out
}

enum DecodedEntity {
    Static(&'static str),
    Char(char),
}

impl DecodedEntity {
    fn push_to(&self, out: &mut String) {
        match self {
            DecodedEntity::Static(s) => out.push_str(s),
            DecodedEntity::Char(c) => out.push(*c),
        }
    }
}

fn decode_entity_token(entity: &str) -> Option<DecodedEntity> {
    if let Some(num) = entity.strip_prefix('#') {
        let cp = if let Some(hex) = num.strip_prefix('x').or_else(|| num.strip_prefix('X')) {
            u32::from_str_radix(hex, 16).ok()?
        } else {
            num.parse::<u32>().ok()?
        };
        if cp == 0 {
            return None;
        }
        return char::from_u32(cp).map(DecodedEntity::Char);
    }
    let mapped = match entity {
        "amp" => "&",
        "lt" => "<",
        "gt" => ">",
        "quot" => "\"",
        "apos" => "'",
        "nbsp" => " ",
        "mdash" => "\u{2014}",
        "ndash" => "\u{2013}",
        "hellip" => "\u{2026}",
        "copy" => "\u{00A9}",
        "reg" => "\u{00AE}",
        "trade" => "\u{2122}",
        "lsquo" => "\u{2018}",
        "rsquo" => "\u{2019}",
        "ldquo" => "\u{201C}",
        "rdquo" => "\u{201D}",
        "laquo" => "\u{00AB}",
        "raquo" => "\u{00BB}",
        "bull" => "\u{2022}",
        "middot" => "\u{00B7}",
        "times" => "\u{00D7}",
        "divide" => "\u{00F7}",
        "plusmn" => "\u{00B1}",
        "rarr" => "\u{2192}",
        "larr" => "\u{2190}",
        _ => return None,
    };
    Some(DecodedEntity::Static(mapped))
}

#[derive(Clone, Copy)]
enum ListKind {
    Ul,
    Ol(usize),
}

struct LinkCapture {
    href: String,
    text: String,
}

/// Converts HTML into compact, readable Markdown without constructing a full DOM tree.
pub(crate) fn html_to_markdown(html: &str) -> String {
    let mut conv = HtmlToMd::default();
    conv.feed(html);
    conv.finish()
}

#[derive(Default)]
struct HtmlToMd {
    out: String,
    skip_stack: Vec<String>,
    in_pre: usize,
    blockquote_depth: usize,
    list_stack: Vec<ListKind>,
    in_table: bool,
    table_row_idx: usize,
    in_cell: bool,
    cell_buf: String,
    row_cells: Vec<String>,
    link_stack: Vec<LinkCapture>,
    pending_space: bool,
}

impl HtmlToMd {
    fn feed(&mut self, html: &str) {
        let mut idx = 0;
        let bytes = html.as_bytes();
        while idx < bytes.len() {
            if let Some(rel_lt) = html[idx..].find('<') {
                if rel_lt > 0 {
                    let text = &html[idx..idx + rel_lt];
                    if self.skip_stack.is_empty() {
                        self.push_text(text);
                    }
                    idx += rel_lt;
                }
                if html[idx..].starts_with("<!--") {
                    if let Some(end) = html[idx + 4..].find("-->") {
                        idx = idx + 4 + end + 3;
                    } else {
                        break;
                    }
                    continue;
                }
                if html[idx..].starts_with("<!") || html[idx..].starts_with("<?") {
                    if let Some(end) = find_tag_end(&html[idx..]) {
                        idx += end + 1;
                    } else {
                        break;
                    }
                    continue;
                }
                let Some(tag_end_rel) = find_tag_end(&html[idx..]) else {
                    if self.skip_stack.is_empty() {
                        self.push_text(&html[idx..]);
                    }
                    break;
                };
                let raw_tag = &html[idx + 1..idx + tag_end_rel];
                idx += tag_end_rel + 1;

                if let Some(raw_skip_tag) = parse_raw_skip_open(raw_tag) {
                    if let Some(close_end) = find_raw_closing_tag(&html[idx..], raw_skip_tag) {
                        idx += close_end;
                    } else {
                        break;
                    }
                    continue;
                }

                self.handle_tag(raw_tag);
            } else {
                if self.skip_stack.is_empty() {
                    self.push_text(&html[idx..]);
                }
                break;
            }
        }
    }

    fn finish(mut self) -> String {
        while let Some(link) = self.link_stack.pop() {
            self.emit_link(link);
        }
        if self.in_cell {
            self.finish_cell();
        }
        if !self.row_cells.is_empty() {
            self.flush_table_row();
        }
        normalize_markdown(&self.out)
    }

    fn active_buf_mut(&mut self) -> &mut String {
        if let Some(link) = self.link_stack.last_mut() {
            &mut link.text
        } else if self.in_cell {
            &mut self.cell_buf
        } else {
            &mut self.out
        }
    }

    fn push_raw(&mut self, s: &str) {
        self.active_buf_mut().push_str(s);
    }

    fn push_text(&mut self, raw: &str) {
        let decoded = decode_html_entities(raw);
        if self.in_pre > 0 {
            self.push_raw(&decoded);
            return;
        }
        let mut has_leading_ws = false;
        let mut has_trailing_ws = false;
        let mut chars = decoded.chars();
        if let Some(first) = chars.next() {
            has_leading_ws = is_html_ws(first);
        }
        if let Some(last) = decoded.chars().next_back() {
            has_trailing_ws = is_html_ws(last);
        }

        let collapsed = collapse_html_ws(&decoded);
        if collapsed.is_empty() {
            if !decoded.is_empty() {
                self.pending_space = true;
            }
            return;
        }

        let add_space = (self.pending_space || has_leading_ws) && self.needs_space_before();
        self.pending_space = false;
        if add_space {
            self.push_raw(" ");
        }
        self.push_raw(&collapsed);
        if has_trailing_ws {
            self.pending_space = true;
        }
    }

    fn needs_space_before(&self) -> bool {
        let buf = if let Some(link) = self.link_stack.last() {
            &link.text
        } else if self.in_cell {
            &self.cell_buf
        } else {
            &self.out
        };
        let Some(last) = buf.chars().next_back() else {
            return false;
        };
        !matches!(last, ' ' | '\n' | '\t' | '>' | '(' | '[' | '`')
    }

    fn flush_pending_space_if_needed(&mut self) {
        if self.pending_space && self.needs_space_before() {
            self.push_raw(" ");
        }
        self.pending_space = false;
    }

    fn ensure_newlines(&mut self, count: usize) {
        self.pending_space = false;
        if self.in_cell || !self.link_stack.is_empty() {
            if count > 0 {
                let buf = self.active_buf_mut();
                if !buf.is_empty() && !buf.ends_with(' ') {
                    buf.push(' ');
                }
            }
            return;
        }
        if self.out.is_empty() {
            return;
        }
        let existing = self.out.chars().rev().take_while(|&c| c == '\n').count();
        for _ in existing..count {
            self.out.push('\n');
        }
        if existing < count && self.blockquote_depth > 0 {
            for _ in 0..self.blockquote_depth {
                self.out.push_str("> ");
            }
        }
    }

    fn handle_tag(&mut self, raw_tag: &str) {
        let trimmed = raw_tag.trim();
        if trimmed.is_empty() {
            return;
        }
        let is_close = trimmed.starts_with('/');
        let body = if is_close { trimmed[1..].trim_start() } else { trimmed };
        let self_closing = !is_close && body.ends_with('/');
        let body = if self_closing {
            body[..body.len() - 1].trim_end()
        } else {
            body
        };

        let mut name_end = 0;
        for (i, ch) in body.char_indices() {
            if ch.is_ascii_whitespace() {
                break;
            }
            name_end = i + ch.len_utf8();
        }
        let tag_name = body[..name_end].to_ascii_lowercase();
        let attrs = body[name_end..].trim();
        if tag_name.is_empty() {
            return;
        }

        if !self.skip_stack.is_empty() {
            if is_close {
                if let Some(pos) = self.skip_stack.iter().rposition(|t| t == &tag_name) {
                    self.skip_stack.truncate(pos);
                }
            } else if !self_closing && is_skipped_container(&tag_name) {
                self.skip_stack.push(tag_name);
            }
            return;
        }

        if !is_close && !self_closing && is_skipped_container(&tag_name) {
            self.skip_stack.push(tag_name);
            return;
        }

        match tag_name.as_str() {
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                if is_close {
                    self.ensure_newlines(2);
                } else {
                    self.ensure_newlines(2);
                    let level = tag_name.as_bytes()[1] - b'0';
                    for _ in 0..level {
                        self.push_raw("#");
                    }
                    self.push_raw(" ");
                }
            }
            "p" | "div" | "section" | "article" | "main" | "header" | "footer" | "aside"
            | "nav" => {
                self.ensure_newlines(2);
            }
            "br" => {
                if self.in_cell || !self.link_stack.is_empty() {
                    self.push_raw(" ");
                } else {
                    self.pending_space = false;
                    self.push_raw("\n");
                    if self.blockquote_depth > 0 {
                        for _ in 0..self.blockquote_depth {
                            self.push_raw("> ");
                        }
                    }
                }
            }
            "hr" => {
                self.ensure_newlines(2);
                self.push_raw("---");
                self.ensure_newlines(2);
            }
            "blockquote" => {
                if is_close {
                    self.blockquote_depth = self.blockquote_depth.saturating_sub(1);
                    self.ensure_newlines(2);
                } else {
                    self.ensure_newlines(2);
                    self.blockquote_depth += 1;
                    if self.out.is_empty() || self.out.ends_with('\n') {
                        self.out.push_str("> ");
                    }
                }
            }
            "pre" => {
                if is_close {
                    if self.in_pre > 0 {
                        self.in_pre -= 1;
                        if self.in_pre == 0 {
                            if !self.out.ends_with('\n') {
                                self.out.push('\n');
                            }
                            self.out.push_str("```\n\n");
                        }
                    }
                } else {
                    self.ensure_newlines(2);
                    if self.in_pre == 0 {
                        self.out.push_str("```\n");
                    }
                    self.in_pre += 1;
                }
            }
            "code" => {
                if self.in_pre == 0 && !self_closing {
                    if is_close {
                        self.pending_space = false;
                        self.push_raw("`");
                    } else {
                        self.flush_pending_space_if_needed();
                        self.push_raw("`");
                    }
                }
            }
            "strong" | "b" => {
                if !self_closing {
                    if is_close {
                        self.pending_space = false;
                        self.push_raw("**");
                    } else {
                        self.flush_pending_space_if_needed();
                        self.push_raw("**");
                    }
                }
            }
            "em" | "i" => {
                if !self_closing {
                    if is_close {
                        self.pending_space = false;
                        self.push_raw("*");
                    } else {
                        self.flush_pending_space_if_needed();
                        self.push_raw("*");
                    }
                }
            }
            "del" | "s" => {
                if !self_closing {
                    if is_close {
                        self.pending_space = false;
                        self.push_raw("~~");
                    } else {
                        self.flush_pending_space_if_needed();
                        self.push_raw("~~");
                    }
                }
            }
            "ul" => {
                if is_close {
                    if let Some(pos) = self
                        .list_stack
                        .iter()
                        .rposition(|k| matches!(k, ListKind::Ul))
                    {
                        self.list_stack.truncate(pos);
                    }
                    if self.list_stack.is_empty() {
                        self.ensure_newlines(2);
                    }
                } else if !self_closing {
                    if self.list_stack.is_empty() {
                        self.ensure_newlines(2);
                    }
                    self.list_stack.push(ListKind::Ul);
                }
            }
            "ol" => {
                if is_close {
                    if let Some(pos) = self
                        .list_stack
                        .iter()
                        .rposition(|k| matches!(k, ListKind::Ol(_)))
                    {
                        self.list_stack.truncate(pos);
                    }
                    if self.list_stack.is_empty() {
                        self.ensure_newlines(2);
                    }
                } else if !self_closing {
                    if self.list_stack.is_empty() {
                        self.ensure_newlines(2);
                    }
                    self.list_stack.push(ListKind::Ol(1));
                }
            }
            "li" => {
                if is_close {
                    self.ensure_newlines(1);
                } else {
                    self.ensure_newlines(1);
                    let depth = self.list_stack.len().saturating_sub(1);
                    for _ in 0..depth {
                        self.push_raw("  ");
                    }
                    match self.list_stack.last_mut() {
                        Some(ListKind::Ol(n)) => {
                            let _ = write!(self.out, "{n}. ");
                            *n += 1;
                        }
                        _ => {
                            self.push_raw("- ");
                        }
                    }
                }
            }
            "a" => {
                if is_close {
                    if let Some(link) = self.link_stack.pop() {
                        self.emit_link(link);
                    }
                } else if !self_closing {
                    self.flush_pending_space_if_needed();
                    let href = get_attr(attrs, "href").unwrap_or_default();
                    self.link_stack.push(LinkCapture {
                        href,
                        text: String::new(),
                    });
                }
            }
            "img" => {
                let src = get_attr(attrs, "src").unwrap_or_default();
                if !src.is_empty() {
                    let alt = get_attr(attrs, "alt").unwrap_or_default();
                    self.flush_pending_space_if_needed();
                    let formatted = format!("![{alt}]({src})");
                    self.push_raw(&formatted);
                }
            }
            "table" => {
                if is_close {
                    if self.in_cell {
                        self.finish_cell();
                    }
                    if !self.row_cells.is_empty() {
                        self.flush_table_row();
                    }
                    self.in_table = false;
                    self.table_row_idx = 0;
                    self.ensure_newlines(2);
                } else if !self_closing {
                    self.ensure_newlines(2);
                    self.in_table = true;
                    self.table_row_idx = 0;
                    self.row_cells.clear();
                }
            }
            "tr" => {
                if is_close {
                    if self.in_cell {
                        self.finish_cell();
                    }
                    self.flush_table_row();
                } else if !self_closing {
                    if self.in_cell {
                        self.finish_cell();
                    }
                    self.row_cells.clear();
                }
            }
            "th" | "td" => {
                if is_close {
                    self.finish_cell();
                } else if !self_closing {
                    if self.in_cell {
                        self.finish_cell();
                    }
                    self.in_cell = true;
                    self.cell_buf.clear();
                    self.pending_space = false;
                }
            }
            _ => {}
        }
    }

    fn emit_link(&mut self, link: LinkCapture) {
        let label = link.text.trim();
        let href = link.href.trim();
        let blocked_js = href
            .get(..11)
            .is_some_and(|p| p.eq_ignore_ascii_case("javascript:"));
        if !href.is_empty() && !blocked_js && !label.is_empty() {
            let formatted = format!("[{label}]({href})");
            self.push_raw(&formatted);
        } else if !label.is_empty() {
            self.push_raw(label);
        }
    }

    fn finish_cell(&mut self) {
        if !self.in_cell {
            return;
        }
        self.in_cell = false;
        self.pending_space = false;
        let cell = self.cell_buf.trim().replace('|', "\\|");
        self.row_cells.push(cell);
        self.cell_buf.clear();
    }

    fn flush_table_row(&mut self) {
        if self.row_cells.is_empty() {
            return;
        }
        self.ensure_newlines(1);
        self.out.push('|');
        for cell in &self.row_cells {
            let _ = write!(self.out, " {cell} |");
        }
        self.out.push('\n');
        if self.table_row_idx == 0 {
            self.out.push('|');
            for _ in &self.row_cells {
                self.out.push_str(" --- |");
            }
            self.out.push('\n');
        }
        self.table_row_idx += 1;
        self.row_cells.clear();
    }
}

fn is_skipped_container(tag: &str) -> bool {
    matches!(tag, "noscript" | "svg" | "template" | "head")
}

fn parse_raw_skip_open(raw_tag: &str) -> Option<&'static str> {
    let trimmed = raw_tag.trim();
    if trimmed.starts_with('/') || trimmed.ends_with('/') {
        return None;
    }
    let name_end = trimmed
        .find(|c: char| c.is_ascii_whitespace())
        .unwrap_or(trimmed.len());
    let name = &trimmed[..name_end];
    if name.eq_ignore_ascii_case("script") {
        Some("script")
    } else if name.eq_ignore_ascii_case("style") {
        Some("style")
    } else {
        None
    }
}

fn find_raw_closing_tag(haystack: &str, tag: &str) -> Option<usize> {
    let mut pos = 0;
    while let Some(rel) = haystack[pos..].find("</") {
        let start = pos + rel;
        let after = &haystack[start + 2..];
        if after.len() >= tag.len()
            && after[..tag.len()].eq_ignore_ascii_case(tag)
            && after[tag.len()..]
                .chars()
                .next()
                .is_some_and(|c| c == '>' || c.is_ascii_whitespace())
            && let Some(gt) = after[tag.len()..].find('>')
        {
            return Some(start + 2 + tag.len() + gt + 1);
        }
        pos = start + 2;
    }
    None
}

fn find_tag_end(s: &str) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut quote: Option<u8> = None;
    for (i, &b) in bytes.iter().enumerate() {
        if let Some(q) = quote {
            if b == q {
                quote = None;
            }
        } else if b == b'"' || b == b'\'' {
            quote = Some(b);
        } else if b == b'>' {
            return Some(i);
        }
    }
    None
}

fn get_attr(attrs: &str, name: &str) -> Option<String> {
    let mut pos = 0;
    let bytes = attrs.as_bytes();
    while pos < bytes.len() {
        while pos < bytes.len() && bytes[pos].is_ascii_whitespace() {
            pos += 1;
        }
        if pos >= bytes.len() {
            break;
        }
        let key_start = pos;
        while pos < bytes.len() && !bytes[pos].is_ascii_whitespace() && bytes[pos] != b'=' {
            pos += 1;
        }
        let key = &attrs[key_start..pos];
        while pos < bytes.len() && bytes[pos].is_ascii_whitespace() {
            pos += 1;
        }
        if pos < bytes.len() && bytes[pos] == b'=' {
            pos += 1;
            while pos < bytes.len() && bytes[pos].is_ascii_whitespace() {
                pos += 1;
            }
            if pos >= bytes.len() {
                break;
            }
            let val = if bytes[pos] == b'"' || bytes[pos] == b'\'' {
                let q = bytes[pos];
                pos += 1;
                let vstart = pos;
                while pos < bytes.len() && bytes[pos] != q {
                    pos += 1;
                }
                let v = &attrs[vstart..pos];
                if pos < bytes.len() {
                    pos += 1;
                }
                v
            } else {
                let vstart = pos;
                while pos < bytes.len() && !bytes[pos].is_ascii_whitespace() {
                    pos += 1;
                }
                &attrs[vstart..pos]
            };
            if key.eq_ignore_ascii_case(name) {
                return Some(decode_html_entities(val));
            }
        }
    }
    None
}

fn is_html_ws(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0C')
}

fn collapse_html_ws(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_ws = true;
    for ch in s.chars() {
        if is_html_ws(ch) {
            if !in_ws {
                out.push(' ');
                in_ws = true;
            }
        } else {
            out.push(ch);
            in_ws = false;
        }
    }
    if out.ends_with(' ') {
        out.pop();
    }
    out
}

fn normalize_markdown(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut blank_run = 0usize;
    let mut in_fence = false;
    for line in raw.lines() {
        let trimmed_end = line.trim_end();
        if trimmed_end.trim_start().starts_with("```") {
            in_fence = !in_fence;
        }
        if !in_fence && trimmed_end.is_empty() {
            blank_run += 1;
            if blank_run <= 1 && !out.is_empty() {
                out.push('\n');
            }
            continue;
        }
        blank_run = 0;
        out.push_str(trimmed_end);
        out.push('\n');
    }
    out.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::{decode_html_entities, html_to_markdown};

    #[test]
    fn decodes_named_and_numeric_entities() {
        assert_eq!(decode_html_entities("Hello &amp; World"), "Hello & World");
        assert_eq!(
            decode_html_entities("&lt;tag attr=&quot;1&quot;&gt;&#39;hi&#39;&#x21;"),
            "<tag attr=\"1\">'hi'!"
        );
        assert_eq!(decode_html_entities("a&nbsp;b &mdash; c"), "a b — c");
    }

    #[test]
    fn converts_headings_blocks_and_skips_scripts_with_lt() {
        let html = "<html><head><title>Hello &amp; World</title><style>body { color: red; }</style></head>\
            <body><h1>Docs</h1><p>Read <strong>me</strong> &amp; <em>more</em></p>\
            <script>if (a < b) { bad(); }</script><noscript>turn on js</noscript>\
            <svg><path d='M0 0'/><svg><rect/></svg></svg><template><p>hidden</p></template>\
            <p>After</p></body></html>";
        let md = html_to_markdown(html);
        assert!(md.contains("# Docs"), "{md}");
        assert!(md.contains("Read **me** & *more*"), "{md}");
        assert!(md.contains("After"), "{md}");
        assert!(!md.contains("bad()"), "{md}");
        assert!(!md.contains("color: red"), "{md}");
        assert!(!md.contains("turn on js"), "{md}");
        assert!(!md.contains("hidden"), "{md}");
    }

    #[test]
    fn converts_links_images_lists_quotes_code_and_tables() {
        let html = r#"
            <p>See <a href="https://example.com?a=1&amp;b=2" title="1 > 0">the <code>docs</code></a> or <a href="javascript:alert(1)">nope</a>.</p>
            <img src="https://example.com/a.png" alt="Logo">
            <blockquote><p>Quote line</p></blockquote>
            <pre><code>let x = 1 &lt; 2;
let y = 3;</code></pre>
            <ul><li>One<ul><li>Sub</li></ul></li><li>Two</li></ul>
            <ol><li>First</li><li>Second</li></ol>
            <table><tr><th>Key</th><th>Val</th></tr><tr><td>a|b</td><td>1</td></tr></table>
        "#;
        let md = html_to_markdown(html);
        assert!(md.contains("[the `docs`](https://example.com?a=1&b=2)"), "{md}");
        assert!(md.contains("or nope."), "{md}");
        assert!(md.contains("![Logo](https://example.com/a.png)"), "{md}");
        assert!(md.contains("> Quote line"), "{md}");
        assert!(md.contains("```\nlet x = 1 < 2;\nlet y = 3;\n```"), "{md}");
        assert!(md.contains("- One\n  - Sub\n- Two"), "{md}");
        assert!(md.contains("1. First\n2. Second"), "{md}");
        assert!(md.contains("| Key | Val |\n| --- | --- |\n| a\\|b | 1 |"), "{md}");
    }
}
