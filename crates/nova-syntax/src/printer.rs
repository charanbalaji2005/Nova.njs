//! AST dump (for `nova inspect ast`) and a comment-preserving source formatter
//! (for `nova fmt`).

use crate::ast::*;
use crate::lexer::{lex, Tok};
use std::fmt::Write;

// ---------------------------------------------------------------- AST dump

pub fn dump_module(m: &Module) -> String {
    let mut out = String::new();
    for it in &m.items {
        dump_item(&mut out, it, 0);
    }
    out
}

fn ind(out: &mut String, n: usize) {
    for _ in 0..n {
        out.push_str("  ");
    }
}

pub fn type_str(t: &TypeExpr) -> String {
    match t {
        TypeExpr::Named { name, args, .. } => {
            if args.is_empty() {
                name.clone()
            } else {
                format!("{name}<{}>", args.iter().map(type_str).collect::<Vec<_>>().join(", "))
            }
        }
        TypeExpr::Array(t, _) => format!("{}[]", type_str(t)),
        TypeExpr::Tuple(ts, _) => format!("({})", ts.iter().map(type_str).collect::<Vec<_>>().join(", ")),
        TypeExpr::Func(ps, r, _) => {
            format!("func({}){}", ps.iter().map(type_str).collect::<Vec<_>>().join(", "), r.as_ref().map(|r| format!(": {}", type_str(r))).unwrap_or_default())
        }
        TypeExpr::Optional(t, _) => format!("{}?", type_str(t)),
    }
}

fn params_str(ps: &[Param]) -> String {
    ps.iter()
        .map(|p| format!("{}{}{}", if p.variadic { "..." } else { "" }, p.name, p.ty.as_ref().map(|t| format!(": {}", type_str(t))).unwrap_or_default()))
        .collect::<Vec<_>>()
        .join(", ")
}

fn dump_item(out: &mut String, it: &Item, d: usize) {
    ind(out, d);
    match it {
        Item::Func(f) => {
            let _ = writeln!(
                out,
                "(func {}{}{} ({}){}",
                if f.is_async { "async " } else { "" },
                f.receiver.as_ref().map(|r| format!("[{}] ", params_str(std::slice::from_ref(r)))).unwrap_or_default(),
                f.name,
                params_str(&f.params),
                f.ret.as_ref().map(|t| format!(" -> {}", type_str(t))).unwrap_or_default()
            );
            dump_block(out, &f.body, d + 1);
            ind(out, d);
            out.push_str(")\n");
        }
        Item::Struct(s) => {
            let _ = writeln!(out, "(struct {}", s.name);
            for f in &s.fields {
                ind(out, d + 1);
                let _ = writeln!(out, "(field {}: {})", f.name, type_str(&f.ty));
            }
            ind(out, d);
            out.push_str(")\n");
        }
        Item::Interface(i) => {
            let _ = writeln!(out, "(interface {} [{}])", i.name, i.methods.iter().map(|m| m.name.clone()).collect::<Vec<_>>().join(", "));
        }
        Item::Enum(e) => {
            let _ = writeln!(out, "(enum {} [{}])", e.name, e.variants.iter().map(|v| v.0.clone()).collect::<Vec<_>>().join(", "));
        }
        Item::Import(p, a, _) => {
            let _ = writeln!(out, "(import {p:?}{})", a.as_ref().map(|a| format!(" as {a}")).unwrap_or_default());
        }
        Item::Stmt(s) => {
            out.truncate(out.len() - d * 2);
            dump_stmt(out, s, d);
        }
    }
}

fn dump_block(out: &mut String, b: &Block, d: usize) {
    for s in &b.stmts {
        dump_stmt(out, s, d);
    }
}

fn dump_stmt(out: &mut String, s: &Stmt, d: usize) {
    ind(out, d);
    match &s.kind {
        StmtKind::Let { names, ty, init, is_const } => {
            let _ = writeln!(
                out,
                "({} {}{} {})",
                if *is_const { "const" } else { "let" },
                names.iter().map(|n| n.0.clone()).collect::<Vec<_>>().join(", "),
                ty.as_ref().map(|t| format!(": {}", type_str(t))).unwrap_or_default(),
                init.as_ref().map(expr_str).unwrap_or_default()
            );
        }
        StmtKind::Assign { op, target, value } => {
            let _ = writeln!(out, "(assign{:?} {} {})", op, expr_str(target), expr_str(value));
        }
        StmtKind::MultiAssign { targets, value } => {
            let _ = writeln!(out, "(assign [{}] {})", targets.iter().map(expr_str).collect::<Vec<_>>().join(" "), expr_str(value));
        }
        StmtKind::IncDec { target, inc } => {
            let _ = writeln!(out, "({} {})", if *inc { "++" } else { "--" }, expr_str(target));
        }
        StmtKind::Expr(e) => {
            let _ = writeln!(out, "{}", expr_str(e));
        }
        StmtKind::If { cond, then, els } => {
            let _ = writeln!(out, "(if {}", expr_str(cond));
            dump_block(out, then, d + 1);
            if let Some(e) = els {
                ind(out, d);
                out.push_str(" else\n");
                dump_stmt(out, e, d + 1);
            }
            ind(out, d);
            out.push_str(")\n");
        }
        StmtKind::While { cond, body } => {
            let _ = writeln!(out, "(while {}", expr_str(cond));
            dump_block(out, body, d + 1);
            ind(out, d);
            out.push_str(")\n");
        }
        StmtKind::For { init, cond, post, body } => {
            out.push_str("(for\n");
            if let Some(i) = init {
                dump_stmt(out, i, d + 1);
            }
            ind(out, d + 1);
            let _ = writeln!(out, "(cond {})", cond.as_ref().map(expr_str).unwrap_or_default());
            if let Some(p) = post {
                dump_stmt(out, p, d + 1);
            }
            dump_block(out, body, d + 1);
            ind(out, d);
            out.push_str(")\n");
        }
        StmtKind::ForIn { key, value, iter, body } => {
            let _ = writeln!(out, "(for-in {}{} {}", key.as_ref().map(|k| format!("{}, ", k.0)).unwrap_or_default(), value.0, expr_str(iter));
            dump_block(out, body, d + 1);
            ind(out, d);
            out.push_str(")\n");
        }
        StmtKind::Return(v) => {
            let _ = writeln!(out, "(return {})", v.iter().map(expr_str).collect::<Vec<_>>().join(" "));
        }
        StmtKind::Break => out.push_str("(break)\n"),
        StmtKind::Continue => out.push_str("(continue)\n"),
        StmtKind::Block(b) => {
            out.push_str("(block\n");
            dump_block(out, b, d + 1);
            ind(out, d);
            out.push_str(")\n");
        }
        StmtKind::Defer(e) => {
            let _ = writeln!(out, "(defer {})", expr_str(e));
        }
        StmtKind::Spawn(e) => {
            let _ = writeln!(out, "(spawn {})", expr_str(e));
        }
        StmtKind::Using { name, init, body } => {
            let _ = writeln!(out, "(using {} {}", name.0, expr_str(init));
            dump_block(out, body, d + 1);
            ind(out, d);
            out.push_str(")\n");
        }
        StmtKind::Group(b) => {
            out.push_str("(group\n");
            dump_block(out, b, d + 1);
            ind(out, d);
            out.push_str(")\n");
        }
    }
}

pub fn expr_str(e: &Expr) -> String {
    match &e.kind {
        ExprKind::Int(v) => v.to_string(),
        ExprKind::Float(v) => format!("{v:?}"),
        ExprKind::Str(s) => format!("{s:?}"),
        ExprKind::Bool(b) => b.to_string(),
        ExprKind::Nil => "nil".into(),
        ExprKind::Template(segs) => format!(
            "(template {})",
            segs.iter()
                .map(|s| match s {
                    TemplateSeg::Lit(l) => format!("{l:?}"),
                    TemplateSeg::Expr(e) => expr_str(e),
                })
                .collect::<Vec<_>>()
                .join(" ")
        ),
        ExprKind::Ident(n) => n.clone(),
        ExprKind::Array(xs) => format!("[{}]", xs.iter().map(expr_str).collect::<Vec<_>>().join(" ")),
        ExprKind::StructLit { name, fields, .. } => {
            format!("({name} {{{}}})", fields.iter().map(|(n, v, _)| format!("{n}: {}", expr_str(v))).collect::<Vec<_>>().join(", "))
        }
        ExprKind::ObjectLit(fields) => format!("{{{}}}", fields.iter().map(|(n, v)| format!("{n}: {}", expr_str(v))).collect::<Vec<_>>().join(", ")),
        ExprKind::Tuple(xs) => format!("(tuple {})", xs.iter().map(expr_str).collect::<Vec<_>>().join(" ")),
        ExprKind::Unary(op, x) => format!(
            "({} {})",
            match op {
                UnOp::Neg => "-",
                UnOp::Not => "!",
                UnOp::BitNot => "~",
            },
            expr_str(x)
        ),
        ExprKind::Binary(op, a, b) => format!("({} {} {})", op.as_str(), expr_str(a), expr_str(b)),
        ExprKind::Ternary(c, a, b) => format!("(? {} {} {})", expr_str(c), expr_str(a), expr_str(b)),
        ExprKind::Call { callee, targs, args } => format!(
            "(call {}{} {})",
            expr_str(callee),
            if targs.is_empty() { String::new() } else { format!("<{}>", targs.iter().map(type_str).collect::<Vec<_>>().join(", ")) },
            args.iter().map(expr_str).collect::<Vec<_>>().join(" ")
        ),
        ExprKind::Field(x, f, _) => format!("(. {} {f})", expr_str(x)),
        ExprKind::Index(x, i) => format!("(index {} {})", expr_str(x), expr_str(i)),
        ExprKind::Slice(x, a, b) => {
            format!("(slice {} {} {})", expr_str(x), a.as_ref().map(|a| expr_str(a)).unwrap_or("_".into()), b.as_ref().map(|b| expr_str(b)).unwrap_or("_".into()))
        }
        ExprKind::Range(a, b) => format!("(.. {} {})", expr_str(a), expr_str(b)),
        ExprKind::Lambda { params, body, is_async, .. } => format!(
            "({}lambda ({}) {})",
            if *is_async { "async " } else { "" },
            params_str(params),
            match body {
                Body::Expr(e) => expr_str(e),
                Body::Block(b) => format!("{{{} stmts}}", b.stmts.len()),
            }
        ),
        ExprKind::ChanNew { elem, cap } => format!("(chan<{}> {})", type_str(elem), cap.as_ref().map(|c| expr_str(c)).unwrap_or_default()),
        ExprKind::Accelerate { mode, body } => format!("(accelerate {} {{{} stmts}})", mode.as_ref().map(|m| m.0.as_str()).unwrap_or("auto"), body.stmts.len()),
        ExprKind::Match { scrutinee, arms } => format!("(match {} {} arms)", expr_str(scrutinee), arms.len()),
        ExprKind::Await(x) => format!("(await {})", expr_str(x)),
        ExprKind::Cast(t, x) => format!("(cast {} {})", type_str(t), expr_str(x)),
    }
}

// ---------------------------------------------------------------- formatter

/// Re-indent source by delimiter nesting (4 spaces), normalise trailing
/// whitespace and blank lines. Comments and string contents are preserved
/// byte-for-byte. Returns `None` if the input does not lex cleanly.
pub fn format_source(src: &str) -> Option<String> {
    let (toks, diags) = lex(src, 0);
    if !diags.is_empty() {
        return None;
    }
    // compute, for each line, the nesting depth at its start and whether it
    // starts with a closing delimiter; lines that begin inside a multi-line
    // string/template/comment are copied verbatim.
    let line_starts: Vec<usize> = std::iter::once(0).chain(src.match_indices('\n').map(|(i, _)| i + 1)).collect();
    let nlines = line_starts.len();
    let mut depth_at = vec![0i32; nlines];
    let mut verbatim = vec![false; nlines];
    let line_of = |off: usize| match line_starts.binary_search(&off) {
        Ok(l) => l,
        Err(l) => l - 1,
    };
    let mut depth = 0i32;
    let mut ti = 0;
    for (l, &ls) in line_starts.iter().enumerate() {
        // advance tokens fully before this line start
        while ti < toks.len() && (toks[ti].span.start as usize) < ls {
            let t = &toks[ti];
            if (t.span.end as usize) > ls && !matches!(t.tok, Tok::Semi) {
                verbatim[l] = true; // token spans across this line start
            }
            match t.tok {
                Tok::LParen | Tok::LBrace | Tok::LBracket => depth += 1,
                Tok::RParen | Tok::RBrace | Tok::RBracket => depth -= 1,
                _ => {}
            }
            ti += 1;
        }
        let mut d = depth;
        // leading closers on this line dedent it
        let mut tj = ti;
        while tj < toks.len() && line_of(toks[tj].span.start as usize) == l && matches!(toks[tj].tok, Tok::RParen | Tok::RBrace | Tok::RBracket) {
            d -= 1;
            tj += 1;
        }
        depth_at[l] = d.max(0);
    }
    // block comments spanning lines: mark inner lines verbatim
    {
        let b = src.as_bytes();
        let mut i = 0;
        let mut in_str: Option<u8> = None;
        while i + 1 < b.len() {
            if let Some(q) = in_str {
                if b[i] == b'\\' {
                    i += 2;
                    continue;
                }
                if b[i] == q {
                    in_str = None;
                }
                i += 1;
                continue;
            }
            if b[i] == b'"' || b[i] == b'\'' || b[i] == b'`' {
                in_str = Some(b[i]);
            } else if b[i] == b'/' && b[i + 1] == b'/' {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
                continue;
            } else if b[i] == b'/' && b[i + 1] == b'*' {
                let s = i;
                i += 2;
                while i + 1 < b.len() && !(b[i] == b'*' && b[i + 1] == b'/') {
                    i += 1;
                }
                for l in line_of(s) + 1..=line_of(i.min(b.len() - 1)) {
                    verbatim[l] = true;
                }
            }
            i += 1;
        }
    }
    let mut out = String::with_capacity(src.len());
    let mut blank_run = 0;
    for l in 0..nlines {
        let start = line_starts[l];
        let end = if l + 1 < nlines { line_starts[l + 1] - 1 } else { src.len() };
        if start > src.len() {
            break;
        }
        let raw = &src[start..end.max(start)];
        let raw = raw.strip_suffix('\r').unwrap_or(raw);
        if verbatim[l] {
            out.push_str(raw);
            out.push('\n');
            blank_run = 0;
            continue;
        }
        let t = raw.trim();
        if t.is_empty() {
            blank_run += 1;
            if blank_run == 1 && !out.is_empty() {
                out.push('\n');
            }
            continue;
        }
        blank_run = 0;
        for _ in 0..depth_at[l] {
            out.push_str("    ");
        }
        out.push_str(t);
        out.push('\n');
    }
    while out.ends_with("\n\n") {
        out.pop();
    }
    if !out.ends_with('\n') {
        out.push('\n');
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formatter_reindents_and_keeps_comments() {
        let src = "func main() {\n  // hi\nlet x = 1\n      if x > 0 {\nprint(x) /* c */\n}\n\n\n\n}\n";
        let f = format_source(src).unwrap();
        assert_eq!(f, "func main() {\n    // hi\n    let x = 1\n    if x > 0 {\n        print(x) /* c */\n    }\n\n}\n");
        // idempotent
        assert_eq!(format_source(&f).unwrap(), f);
    }

    #[test]
    fn formatter_keeps_multiline_templates() {
        let src = "let s = `a\n   b`\n";
        assert_eq!(format_source(src).unwrap(), src);
    }
}
