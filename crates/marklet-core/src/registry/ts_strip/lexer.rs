#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TokKind {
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
pub(super) struct Tok {
    pub(super) kind: TokKind,
    pub(super) start: usize,
    pub(super) end: usize,
    pub(super) newline_before: bool,
}

impl Tok {
    pub(super) fn text<'a>(&self, src: &'a str) -> &'a str {
        &src[self.start..self.end]
    }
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

pub(super) fn tokenize(source: &str) -> Result<Vec<Tok>, String> {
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
