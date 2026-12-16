//! Unicode-aware lexer with Go-style automatic semicolon insertion.
//!
//! Newline rule: a newline becomes a `;` token when the innermost open
//! delimiter is `{` (or there is none) and the previous token can end a
//! statement (identifier, literal, `)`, `]`, `}`, `++`, `--`, `?`, or the
//! keywords `return`, `break`, `continue`). Newlines inside `(` / `[` are
//! ignored, so multi-line argument lists and array literals need no escapes.

use crate::source::{Diagnostic, Span};

#[derive(Clone, Debug, PartialEq)]
pub enum Tok {
    Ident(String),
    Int(u64),
    Float(f64),
    Str(String),
    /// Template literal: alternating literal text and embedded expression
    /// source (with its byte offset in the file).
    Template(Vec<TemplatePart>),
    // keywords
    Let,
    Const,
    Func,
    Return,
    If,
    Else,
    For,
    In,
    While,
    Break,
    Continue,
    Struct,
    Interface,
    Enum,
    Spawn,
    Async,
    Await,
    Chan,
    Defer,
    Accelerate,
    Match,
    True,
    False,
    Nil,
    Import,
    Kernel,
    Group,
    // punctuation
    LParen,
    RParen,
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    Comma,
    Dot,
    DotDot,
    DotDotDot,
    Colon,
    Semi,
    ColonEq,
    Eq,
    PlusEq,
    MinusEq,
    StarEq,
    SlashEq,
    PercentEq,
    PlusPlus,
    MinusMinus,
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    At,
    EqEq,
    NotEq,
    Lt,
    Le,
    Gt,
    Ge,
    AndAnd,
    OrOr,
    Bang,
    Question,
    QuestionQuestion,
    FatArrow,
    Amp,
    Pipe,
    Caret,
    Tilde,
    Shl,
    Shr,
    Eof,
}

#[derive(Clone, Debug, PartialEq)]
pub enum TemplatePart {
    Lit(String),
    Expr(String, usize),
}

#[derive(Clone, Debug)]
pub struct Token {
    pub tok: Tok,
    pub span: Span,
    /// true if this token was preceded by a newline (used for diagnostics)
    pub nl_before: bool,
}

pub fn keyword(s: &str) -> Option<Tok> {
    Some(match s {
        "let" => Tok::Let,
        "const" => Tok::Const,
        "func" => Tok::Func,
        "return" => Tok::Return,
        "if" => Tok::If,
        "else" => Tok::Else,
        "for" => Tok::For,
        "in" => Tok::In,
        "while" => Tok::While,
        "break" => Tok::Break,
        "continue" => Tok::Continue,
        "struct" => Tok::Struct,
        "interface" => Tok::Interface,
        "enum" => Tok::Enum,
        "spawn" => Tok::Spawn,
        "async" => Tok::Async,
        "await" => Tok::Await,
        "chan" => Tok::Chan,
        "defer" => Tok::Defer,
        "accelerate" => Tok::Accelerate,
        "match" => Tok::Match,
        "true" => Tok::True,
        "false" => Tok::False,
        "nil" => Tok::Nil,
        "import" => Tok::Import,
        "kernel" => Tok::Kernel,
        "group" => Tok::Group,
        _ => return None,
    })
}

pub struct Lexer<'a> {
    src: &'a str,
    bytes: &'a [u8],
    pos: usize,
    /// offset added to every span (used when lexing template sub-expressions)
    base: usize,
    file: u32,
    toks: Vec<Token>,
    delims: Vec<char>,
    pub diags: Vec<Diagnostic>,
}

impl<'a> Lexer<'a> {
    pub fn new(src: &'a str, file: u32, base: usize) -> Lexer<'a> {
        Lexer { src, bytes: src.as_bytes(), pos: 0, base, file, toks: vec![], delims: vec![], diags: vec![] }
    }

    fn span(&self, start: usize, end: usize) -> Span {
        Span::new(self.file, start + self.base, end + self.base)
    }

    fn peek(&self) -> Option<char> {
        self.src[self.pos..].chars().next()
    }
    fn peek_at(&self, n: usize) -> Option<char> {
        self.src[self.pos..].chars().nth(n)
    }

    fn newline_ends_stmt(&self) -> bool {
        if let Some(d) = self.delims.last() {
            if *d != '{' {
                return false;
            }
        }
        match self.toks.last() {
            None => false,
            Some(t) => matches!(
                t.tok,
                Tok::Ident(_)
                    | Tok::Int(_)
                    | Tok::Float(_)
                    | Tok::Str(_)
                    | Tok::Template(_)
                    | Tok::True
                    | Tok::False
                    | Tok::Nil
                    | Tok::Return
                    | Tok::Break
                    | Tok::Continue
                    | Tok::RParen
                    | Tok::RBracket
                    | Tok::RBrace
                    | Tok::PlusPlus
                    | Tok::MinusMinus
                    | Tok::Question
                    | Tok::Gt
            ),
        }
    }

    fn push(&mut self, tok: Tok, start: usize, nl: bool) {
        let span = self.span(start, self.pos);
        self.toks.push(Token { tok, span, nl_before: nl });
    }

    pub fn tokenize(mut self) -> (Vec<Token>, Vec<Diagnostic>) {
        let mut nl = false;
        loop {
            // skip whitespace and comments, handling newlines
            loop {
                match self.peek() {
                    Some('\n') => {
                        if self.newline_ends_stmt() {
                            let p = self.pos;
                            self.pos += 1;
                            self.push(Tok::Semi, p, nl);
                        } else {
                            self.pos += 1;
                        }
                        nl = true;
                    }
                    Some(c) if c.is_whitespace() => self.pos += c.len_utf8(),
                    Some('/') if self.peek_at(1) == Some('/') => {
                        while let Some(c) = self.peek() {
                            if c == '\n' {
                                break;
                            }
                            self.pos += c.len_utf8();
                        }
                    }
                    Some('/') if self.peek_at(1) == Some('*') => {
                        let start = self.pos;
                        self.pos += 2;
                        let mut depth = 1;
                        let mut had_nl = false;
                        while depth > 0 {
                            match self.peek() {
                                None => {
                                    let sp = self.span(start, self.pos);
                                    self.diags.push(Diagnostic::error(sp, "unterminated block comment"));
                                    break;
                                }
                                Some('*') if self.peek_at(1) == Some('/') => {
                                    depth -= 1;
                                    self.pos += 2;
                                }
                                Some('/') if self.peek_at(1) == Some('*') => {
                                    depth += 1;
                                    self.pos += 2;
                                }
                                Some(c) => {
                                    if c == '\n' {
                                        had_nl = true;
                                    }
                                    self.pos += c.len_utf8();
                                }
                            }
                        }
                        if had_nl && self.newline_ends_stmt() {
                            self.push(Tok::Semi, start, nl);
                            nl = true;
                        }
                    }
                    _ => break,
                }
            }
            let start = self.pos;
            let c = match self.peek() {
                None => {
                    if self.newline_ends_stmt() {
                        self.push(Tok::Semi, start, nl);
                    }
                    self.push(Tok::Eof, start, nl);
                    break;
                }
                Some(c) => c,
            };
            if c.is_alphabetic() || c == '_' {
                while let Some(c) = self.peek() {
                    if c.is_alphanumeric() || c == '_' {
                        self.pos += c.len_utf8();
                    } else {
                        break;
                    }
                }
                let word = &self.src[start..self.pos];
                let tok = keyword(word).unwrap_or_else(|| Tok::Ident(word.to_string()));
                self.push(tok, start, nl);
            } else if c.is_ascii_digit() {
                self.lex_number(start, nl);
            } else if c == '"' || c == '\'' {
                self.lex_string(c, start, nl);
            } else if c == '`' {
                self.lex_template(start, nl);
            } else {
                self.lex_punct(c, start, nl);
            }
            nl = false;
        }
        (self.toks, self.diags)
    }

    fn lex_number(&mut self, start: usize, nl: bool) {
        let b = self.bytes;
        if b[self.pos] == b'0' && self.pos + 1 < b.len() && matches!(b[self.pos + 1], b'x' | b'X' | b'b' | b'B' | b'o' | b'O') {
            let radix = match b[self.pos + 1] {
                b'x' | b'X' => 16,
                b'b' | b'B' => 2,
                _ => 8,
            };
            self.pos += 2;
            let ds = self.pos;
            while self.pos < b.len() && ((b[self.pos] as char).is_digit(radix) || b[self.pos] == b'_') {
                self.pos += 1;
            }
            let digits: String = self.src[ds..self.pos].chars().filter(|c| *c != '_').collect();
            match u64::from_str_radix(&digits, radix) {
                Ok(v) => self.push(Tok::Int(v), start, nl),
                Err(_) => {
                    let sp = self.span(start, self.pos);
                    self.diags.push(Diagnostic::error(sp, "invalid integer literal"));
                    self.push(Tok::Int(0), start, nl);
                }
            }
            return;
        }
        let mut is_float = false;
        while self.pos < b.len() && (b[self.pos].is_ascii_digit() || b[self.pos] == b'_') {
            self.pos += 1;
        }
        if self.pos + 1 < b.len() && b[self.pos] == b'.' && b[self.pos + 1].is_ascii_digit() {
            is_float = true;
            self.pos += 1;
            while self.pos < b.len() && (b[self.pos].is_ascii_digit() || b[self.pos] == b'_') {
                self.pos += 1;
            }
        }
        if self.pos < b.len() && (b[self.pos] == b'e' || b[self.pos] == b'E') {
            let save = self.pos;
            self.pos += 1;
            if self.pos < b.len() && (b[self.pos] == b'+' || b[self.pos] == b'-') {
                self.pos += 1;
            }
            if self.pos < b.len() && b[self.pos].is_ascii_digit() {
                is_float = true;
                while self.pos < b.len() && b[self.pos].is_ascii_digit() {
                    self.pos += 1;
                }
            } else {
                self.pos = save;
            }
        }
        let text: String = self.src[start..self.pos].chars().filter(|c| *c != '_').collect();
        if is_float {
            self.push(Tok::Float(text.parse().unwrap_or(0.0)), start, nl);
        } else {
            match text.parse::<u64>() {
                Ok(v) => self.push(Tok::Int(v), start, nl),
                Err(_) => {
                    let sp = self.span(start, self.pos);
                    self.diags.push(Diagnostic::error(sp, "integer literal is too large for 64 bits"));
                    self.push(Tok::Int(0), start, nl);
                }
            }
        }
    }

    fn read_escape(&mut self, out: &mut String) {
        // assumes current char is '\\'
        let esc_start = self.pos;
        self.pos += 1;
        let c = match self.peek() {
            Some(c) => c,
            None => return,
        };
        self.pos += c.len_utf8();
        match c {
            'n' => out.push('\n'),
            't' => out.push('\t'),
            'r' => out.push('\r'),
            '0' => out.push('\0'),
            '\\' => out.push('\\'),
            '"' => out.push('"'),
            '\'' => out.push('\''),
            '`' => out.push('`'),
            '$' => out.push('$'),
            'u' => {
                if self.peek() == Some('{') {
                    self.pos += 1;
                    let s = self.pos;
                    while let Some(c) = self.peek() {
                        if c == '}' {
                            break;
                        }
                        self.pos += c.len_utf8();
                    }
                    let hex = &self.src[s..self.pos];
                    self.pos += 1;
                    match u32::from_str_radix(hex, 16).ok().and_then(char::from_u32) {
                        Some(ch) => out.push(ch),
                        None => {
                            let sp = self.span(esc_start, self.pos);
                            self.diags.push(Diagnostic::error(sp, "invalid unicode escape"));
                        }
                    }
                } else {
                    let sp = self.span(esc_start, self.pos);
                    self.diags.push(Diagnostic::error(sp, "expected `{` after \\u").with_help("write unicode escapes as \\u{1F600}"));
                }
            }
            other => {
                let sp = self.span(esc_start, self.pos);
                self.diags.push(Diagnostic::error(sp, format!("unknown escape sequence `\\{other}`")));
            }
        }
    }

    fn lex_string(&mut self, q: char, start: usize, nl: bool) {
        self.pos += 1;
        let mut s = String::new();
        loop {
            match self.peek() {
                None | Some('\n') => {
                    let sp = self.span(start, self.pos);
                    self.diags.push(Diagnostic::error(sp, "unterminated string literal"));
                    break;
                }
                Some(c) if c == q => {
                    self.pos += 1;
                    break;
                }
                Some('\\') => self.read_escape(&mut s),
                Some(c) => {
                    s.push(c);
                    self.pos += c.len_utf8();
                }
            }
        }
        self.push(Tok::Str(s), start, nl);
    }

    fn lex_template(&mut self, start: usize, nl: bool) {
        self.pos += 1;
        let mut parts = vec![];
        let mut cur = String::new();
        loop {
            match self.peek() {
                None => {
                    let sp = self.span(start, self.pos);
                    self.diags.push(Diagnostic::error(sp, "unterminated template literal"));
                    break;
                }
                Some('`') => {
                    self.pos += 1;
                    break;
                }
                Some('\\') => self.read_escape(&mut cur),
                Some('$') if self.peek_at(1) == Some('{') => {
                    if !cur.is_empty() {
                        parts.push(TemplatePart::Lit(std::mem::take(&mut cur)));
                    }
                    self.pos += 2;
                    let es = self.pos;
                    let mut depth = 1;
                    while let Some(c) = self.peek() {
                        if c == '{' {
                            depth += 1;
                        } else if c == '}' {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        self.pos += c.len_utf8();
                    }
                    let src = self.src[es..self.pos].to_string();
                    parts.push(TemplatePart::Expr(src, es + self.base));
                    if self.peek() == Some('}') {
                        self.pos += 1;
                    } else {
                        let sp = self.span(es, self.pos);
                        self.diags.push(Diagnostic::error(sp, "unterminated `${` in template literal"));
                    }
                }
                Some(c) => {
                    cur.push(c);
                    self.pos += c.len_utf8();
                }
            }
        }
        if !cur.is_empty() || parts.is_empty() {
            parts.push(TemplatePart::Lit(cur));
        }
        self.push(Tok::Template(parts), start, nl);
    }

    fn lex_punct(&mut self, c: char, start: usize, nl: bool) {
        let n1 = self.peek_at(1);
        let n2 = self.peek_at(2);
        let (tok, len) = match (c, n1, n2) {
            ('.', Some('.'), Some('.')) => (Tok::DotDotDot, 3),
            ('.', Some('.'), _) => (Tok::DotDot, 2),
            ('<', Some('<'), _) => (Tok::Shl, 2),
            // `>>` is lexed as two `>` so nested generics like chan<chan<int>> work;
            // the parser recombines adjacent `>` `>` into a shift.
            (':', Some('='), _) => (Tok::ColonEq, 2),
            ('=', Some('='), _) => (Tok::EqEq, 2),
            ('=', Some('>'), _) => (Tok::FatArrow, 2),
            ('!', Some('='), _) => (Tok::NotEq, 2),
            ('<', Some('='), _) => (Tok::Le, 2),
            ('>', Some('='), _) => (Tok::Ge, 2),
            ('+', Some('='), _) => (Tok::PlusEq, 2),
            ('-', Some('='), _) => (Tok::MinusEq, 2),
            ('*', Some('='), _) => (Tok::StarEq, 2),
            ('/', Some('='), _) => (Tok::SlashEq, 2),
            ('%', Some('='), _) => (Tok::PercentEq, 2),
            ('+', Some('+'), _) => (Tok::PlusPlus, 2),
            ('-', Some('-'), _) => (Tok::MinusMinus, 2),
            ('&', Some('&'), _) => (Tok::AndAnd, 2),
            ('|', Some('|'), _) => (Tok::OrOr, 2),
            ('?', Some('?'), _) => (Tok::QuestionQuestion, 2),
            ('(', ..) => (Tok::LParen, 1),
            (')', ..) => (Tok::RParen, 1),
            ('{', ..) => (Tok::LBrace, 1),
            ('}', ..) => (Tok::RBrace, 1),
            ('[', ..) => (Tok::LBracket, 1),
            (']', ..) => (Tok::RBracket, 1),
            (',', ..) => (Tok::Comma, 1),
            ('.', ..) => (Tok::Dot, 1),
            (':', ..) => (Tok::Colon, 1),
            (';', ..) => (Tok::Semi, 1),
            ('=', ..) => (Tok::Eq, 1),
            ('+', ..) => (Tok::Plus, 1),
            ('-', ..) => (Tok::Minus, 1),
            ('*', ..) => (Tok::Star, 1),
            ('/', ..) => (Tok::Slash, 1),
            ('%', ..) => (Tok::Percent, 1),
            ('@', ..) => (Tok::At, 1),
            ('<', ..) => (Tok::Lt, 1),
            ('>', ..) => (Tok::Gt, 1),
            ('!', ..) => (Tok::Bang, 1),
            ('?', ..) => (Tok::Question, 1),
            ('&', ..) => (Tok::Amp, 1),
            ('|', ..) => (Tok::Pipe, 1),
            ('^', ..) => (Tok::Caret, 1),
            ('~', ..) => (Tok::Tilde, 1),
            _ => {
                self.pos += c.len_utf8();
                let sp = self.span(start, self.pos);
                self.diags.push(Diagnostic::error(sp, format!("unexpected character `{c}`")));
                return;
            }
        };
        self.pos += len;
        match tok {
            Tok::LParen => self.delims.push('('),
            Tok::LBracket => self.delims.push('['),
            Tok::LBrace => self.delims.push('{'),
            Tok::RParen | Tok::RBracket | Tok::RBrace => {
                // closing brace ends a statement if the previous line didn't
                if tok == Tok::RBrace && self.delims.last() == Some(&'{') {
                    // no-op: `}` itself is a terminator for the parser
                }
                self.delims.pop();
            }
            _ => {}
        }
        self.push(tok, start, nl);
    }
}

pub fn lex(src: &str, file: u32) -> (Vec<Token>, Vec<Diagnostic>) {
    Lexer::new(src, file, 0).tokenize()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(s: &str) -> Vec<Tok> {
        let (t, d) = lex(s, 0);
        assert!(d.is_empty(), "{d:?}");
        t.into_iter().map(|t| t.tok).collect()
    }

    #[test]
    fn semicolon_insertion() {
        let k = kinds("let a = 1\nlet b = 2\n");
        assert_eq!(k.iter().filter(|t| **t == Tok::Semi).count(), 2);
    }

    #[test]
    fn no_semicolon_inside_parens() {
        let k = kinds("f(\n 1,\n 2\n)\n");
        assert_eq!(k.iter().filter(|t| **t == Tok::Semi).count(), 1);
    }

    #[test]
    fn numbers() {
        assert_eq!(kinds("0x1F 1_000 3.5 1e3")[..4], [Tok::Int(31), Tok::Int(1000), Tok::Float(3.5), Tok::Float(1000.0)]);
        assert_eq!(kinds("0..10")[..3], [Tok::Int(0), Tok::DotDot, Tok::Int(10)]);
    }

    #[test]
    fn unicode_identifiers_and_strings() {
        let k = kinds("let héllo = \"wörld \\u{1F600}\"");
        assert_eq!(k[1], Tok::Ident("héllo".into()));
        assert_eq!(k[3], Tok::Str("wörld 😀".into()));
    }

    #[test]
    fn template() {
        let k = kinds("`Hello ${user.name}!`");
        match &k[0] {
            Tok::Template(p) => {
                assert_eq!(p[0], TemplatePart::Lit("Hello ".into()));
                assert!(matches!(&p[1], TemplatePart::Expr(s, 9) if s == "user.name"));
                assert_eq!(p[2], TemplatePart::Lit("!".into()));
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn errors_reported() {
        let (_, d) = lex("\"abc", 0);
        assert_eq!(d.len(), 1);
    }
}
