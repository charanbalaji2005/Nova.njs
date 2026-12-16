//! Source files, spans and diagnostics rendering.

use std::fmt::Write as _;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub struct Span {
    pub file: u32,
    pub start: u32,
    pub end: u32,
}

impl Span {
    pub fn new(file: u32, start: usize, end: usize) -> Span {
        Span { file, start: start as u32, end: end as u32 }
    }
    pub fn to(self, other: Span) -> Span {
        Span { file: self.file, start: self.start.min(other.start), end: self.end.max(other.end) }
    }
}

#[derive(Clone, Debug)]
pub struct SourceFile {
    pub name: String,
    pub text: String,
    line_starts: Vec<usize>,
}

impl SourceFile {
    pub fn new(name: impl Into<String>, text: impl Into<String>) -> SourceFile {
        let text = text.into();
        let mut line_starts = vec![0];
        for (i, b) in text.bytes().enumerate() {
            if b == b'\n' {
                line_starts.push(i + 1);
            }
        }
        SourceFile { name: name.into(), text, line_starts }
    }

    /// 0-based line, 0-based column (in chars)
    pub fn line_col(&self, offset: usize) -> (usize, usize) {
        let line = match self.line_starts.binary_search(&offset) {
            Ok(l) => l,
            Err(l) => l - 1,
        };
        let start = self.line_starts[line];
        let col = self.text[start..offset.min(self.text.len())].chars().count();
        (line, col)
    }

    pub fn line_text(&self, line: usize) -> &str {
        let start = self.line_starts[line];
        let end = self.line_starts.get(line + 1).copied().unwrap_or(self.text.len());
        self.text[start..end].trim_end_matches(['\n', '\r'])
    }
}

#[derive(Default, Clone, Debug)]
pub struct SourceMap {
    pub files: Vec<SourceFile>,
}

impl SourceMap {
    pub fn add(&mut self, name: impl Into<String>, text: impl Into<String>) -> u32 {
        self.files.push(SourceFile::new(name, text));
        (self.files.len() - 1) as u32
    }
    pub fn get(&self, id: u32) -> &SourceFile {
        &self.files[id as usize]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Error,
    Warning,
    Note,
}

#[derive(Clone, Debug)]
pub struct Diagnostic {
    pub level: Level,
    pub message: String,
    pub span: Span,
    pub labels: Vec<(Span, String)>,
    pub help: Option<String>,
}

impl Diagnostic {
    pub fn error(span: Span, msg: impl Into<String>) -> Diagnostic {
        Diagnostic { level: Level::Error, message: msg.into(), span, labels: vec![], help: None }
    }
    pub fn warning(span: Span, msg: impl Into<String>) -> Diagnostic {
        Diagnostic { level: Level::Warning, message: msg.into(), span, labels: vec![], help: None }
    }
    pub fn with_help(mut self, help: impl Into<String>) -> Diagnostic {
        self.help = Some(help.into());
        self
    }
    pub fn with_label(mut self, span: Span, msg: impl Into<String>) -> Diagnostic {
        self.labels.push((span, msg.into()));
        self
    }

    pub fn render(&self, sm: &SourceMap, color: bool) -> String {
        let (red, yellow, blue, bold, reset) = if color { ("\x1b[31m", "\x1b[33m", "\x1b[34m", "\x1b[1m", "\x1b[0m") } else { ("", "", "", "", "") };
        let (lvl, lc) = match self.level {
            Level::Error => ("error", red),
            Level::Warning => ("warning", yellow),
            Level::Note => ("note", blue),
        };
        let mut out = String::new();
        let _ = writeln!(out, "{bold}{lc}{lvl}{reset}{bold}: {}{reset}", self.message);
        let mut spans = vec![(self.span, String::new(), true)];
        for (s, m) in &self.labels {
            spans.push((*s, m.clone(), false));
        }
        for (span, msg, primary) in spans {
            if (span.file as usize) >= sm.files.len() {
                continue;
            }
            let f = sm.get(span.file);
            let (line, col) = f.line_col(span.start as usize);
            let (eline, ecol) = f.line_col((span.end as usize).max(span.start as usize));
            let gutter = format!("{}", line + 1).len();
            if primary {
                let _ = writeln!(out, "{blue}{:>w$}-->{reset} {}:{}:{}", "", f.name, line + 1, col + 1, w = gutter);
            }
            let _ = writeln!(out, "{blue}{:>w$} |{reset}", "", w = gutter);
            let text = f.line_text(line);
            let _ = writeln!(out, "{blue}{:>w$} |{reset} {}", line + 1, text, w = gutter);
            let width = if eline == line { (ecol.saturating_sub(col)).max(1) } else { text.chars().count().saturating_sub(col).max(1) };
            let mark = if primary { '^' } else { '-' };
            let c = if primary { lc } else { blue };
            let _ = writeln!(
                out,
                "{blue}{:>w$} |{reset} {}{c}{}{}{reset}",
                "",
                " ".repeat(col),
                mark.to_string().repeat(width),
                if msg.is_empty() { String::new() } else { format!(" {msg}") },
                w = gutter
            );
        }
        if let Some(h) = &self.help {
            let _ = writeln!(out, "  {bold}help{reset}: {h}");
        }
        out
    }
}
