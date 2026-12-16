//! Human-readable HIR dump for `nova inspect hir`.

use crate::hir::*;
use std::fmt::Write;

pub fn dump(p: &Program) -> String {
    let mut o = String::new();
    for s in &p.structs {
        let _ = writeln!(o, "struct {} {{ {} }}", s.name, s.fields.iter().map(|(n, t)| format!("{n}: {}", TyDisplay(t, p))).collect::<Vec<_>>().join(", "));
    }
    for (i, g) in p.globals.iter().enumerate() {
        let _ = writeln!(o, "global g{i} {}: {}", g.name, TyDisplay(&g.ty, p));
    }
    for (i, f) in p.funcs.iter().enumerate() {
        let params: Vec<String> = f.params.iter().map(|l| format!("%{l} {}: {}", f.locals[*l].name, TyDisplay(&f.locals[*l].ty, p))).collect();
        let caps: Vec<String> = f.captures.iter().map(|l| format!("%{l} {}", f.locals[*l].name)).collect();
        let _ = writeln!(
            o,
            "\nfn#{i} {}({}){}{}{}{} {{",
            f.name,
            params.join(", "),
            if f.ret == Ty::Void { String::new() } else { format!(": {}", TyDisplay(&f.ret, p)) },
            if caps.is_empty() { String::new() } else { format!(" captures[{}]", caps.join(", ")) },
            if f.pure_ { " pure" } else { "" },
            if f.locals.iter().any(|l| l.boxed) { " boxed-locals" } else { "" }
        );
        block(&mut o, p, f, &f.body, 1);
        o.push_str("}\n");
    }
    o
}

fn ind(o: &mut String, d: usize) {
    for _ in 0..d {
        o.push_str("  ");
    }
}

fn block(o: &mut String, p: &Program, f: &Func, b: &Block, d: usize) {
    for s in &b.stmts {
        stmt(o, p, f, s, d);
    }
}

fn stmt(o: &mut String, p: &Program, f: &Func, s: &Stmt, d: usize) {
    if matches!(s, Stmt::Loc(_)) {
        return;
    }
    ind(o, d);
    match s {
        Stmt::Let(l, e) => {
            let _ = writeln!(o, "let %{l} {}{}: {} = {}", f.locals[*l].name, if f.locals[*l].boxed { " [boxed]" } else { "" }, TyDisplay(&f.locals[*l].ty, p), expr(p, e));
        }
        Stmt::Assign(pl, e) => {
            let _ = writeln!(o, "{} = {}", place(p, pl), expr(p, e));
        }
        Stmt::Expr(e) => {
            let _ = writeln!(o, "{}", expr(p, e));
        }
        Stmt::If(c, a, b) => {
            let _ = writeln!(o, "if {} {{", expr(p, c));
            block(o, p, f, a, d + 1);
            if let Some(b) = b {
                ind(o, d);
                o.push_str("} else {\n");
                block(o, p, f, b, d + 1);
            }
            ind(o, d);
            o.push_str("}\n");
        }
        Stmt::Loop { cond, body, post } => {
            let _ = writeln!(o, "loop {} {{", cond.as_ref().map(|c| format!("while {}", expr(p, c))).unwrap_or_default());
            block(o, p, f, body, d + 1);
            if let Some(pb) = post {
                ind(o, d);
                o.push_str("} continue {\n");
                block(o, p, f, pb, d + 1);
            }
            ind(o, d);
            o.push_str("}\n");
        }
        Stmt::ChanLoop { chan, var, body } => {
            let _ = writeln!(o, "for %{var} in chan {} {{", expr(p, chan));
            block(o, p, f, body, d + 1);
            ind(o, d);
            o.push_str("}\n");
        }
        Stmt::Return(e) => {
            let _ = writeln!(o, "return {}", e.as_ref().map(|e| expr(p, e)).unwrap_or_default());
        }
        Stmt::Break => o.push_str("break\n"),
        Stmt::Loc(_) => {}
        Stmt::Continue => o.push_str("continue\n"),
        Stmt::Defer(e) => {
            let _ = writeln!(o, "defer {}", expr(p, e));
        }
        Stmt::Spawn(e) => {
            let _ = writeln!(o, "spawn {}", expr(p, e));
        }
        Stmt::Using { close, body } => {
            let _ = writeln!(o, "using (close = {}) {{", expr(p, close));
            block(o, p, f, body, d + 1);
            ind(o, d);
            o.push_str("}\n");
        }
        Stmt::Group(b) | Stmt::Block(b) => {
            let _ = writeln!(o, "{}{{", if matches!(s, Stmt::Group(_)) { "group " } else { "" });
            block(o, p, f, b, d + 1);
            ind(o, d);
            o.push_str("}\n");
        }
    }
}

fn place(p: &Program, pl: &Place) -> String {
    match pl {
        Place::Local(l) => format!("%{l}"),
        Place::Global(g) => format!("@g{g}"),
        Place::Field(i, n) => format!("{}.{n}", place(p, i)),
        Place::Index(a, i) => format!("{}[{}]", expr(p, a), expr(p, i)),
        Place::MapEntry(a, i) => format!("{}{{{}}}", expr(p, a), expr(p, i)),
        Place::Deref(e) => format!("*{}", expr(p, e)),
    }
}

fn list(p: &Program, xs: &[Expr]) -> String {
    xs.iter().map(|x| expr(p, x)).collect::<Vec<_>>().join(", ")
}

pub fn expr(p: &Program, e: &Expr) -> String {
    match &e.kind {
        ExprKind::Int(v) => format!("{v}:{}", TyDisplay(&e.ty, p)),
        ExprKind::Float(v) => format!("{v:?}"),
        ExprKind::Bool(b) => b.to_string(),
        ExprKind::Str(s) => format!("{s:?}"),
        ExprKind::Zero => format!("zero<{}>", TyDisplay(&e.ty, p)),
        ExprKind::Local(l) => format!("%{l}"),
        ExprKind::Global(g) => format!("@g{g}"),
        ExprKind::FuncRef(f) => format!("&fn#{f}"),
        ExprKind::MakeClosure { func, captures } => format!("closure fn#{func}[{}]", captures.iter().map(|c| format!("%{c}")).collect::<Vec<_>>().join(", ")),
        ExprKind::Call(c, a) => match c {
            Callee::Direct(f) => format!("call fn#{f} {}({})", p.funcs[*f].name, list(p, a)),
            Callee::Indirect(x) => format!("call* {}({})", expr(p, x), list(p, a)),
            Callee::Dynamic(x, m) => format!("dyncall {}.m{m}({})", expr(p, x), list(p, a)),
            Callee::Builtin(b) => format!("{b:?}({})", list(p, a)),
        },
        ExprKind::MethodCall(f, pl, a) => format!("call fn#{f} {}(&{}, {})", p.funcs[*f].name, place(p, pl), list(p, a)),
        ExprKind::Unary(op, x) => format!("({op:?} {})", expr(p, x)),
        ExprKind::Arith(op, a, b) => format!("({op:?} {} {})", expr(p, a), expr(p, b)),
        ExprKind::Cmp(op, a, b) => format!("({op:?} {} {})", expr(p, a), expr(p, b)),
        ExprKind::LogicAnd(a, b) => format!("({} && {})", expr(p, a), expr(p, b)),
        ExprKind::LogicOr(a, b) => format!("({} || {})", expr(p, a), expr(p, b)),
        ExprKind::If(c, a, b) => format!("(if {} then {} else {})", expr(p, c), expr(p, a), expr(p, b)),
        ExprKind::Seq(ss, r) => {
            let mut o = String::new();
            for s in ss {
                let mut t = String::new();
                stmt(&mut t, p, &p.funcs[0], s, 0);
                o.push_str(t.trim_end());
                o.push_str("; ");
            }
            format!("{{ {o}{} }}", expr(p, r))
        }
        ExprKind::StructLit(xs) => format!("{} {{{}}}", TyDisplay(&e.ty, p), list(p, xs)),
        ExprKind::Field(x, i) => format!("{}.{i}", expr(p, x)),
        ExprKind::TupleLit(xs) => format!("({})", list(p, xs)),
        ExprKind::TupleGet(x, i) => format!("{}.{i}", expr(p, x)),
        ExprKind::ArrayLit(xs) => format!("[{}]", list(p, xs)),
        ExprKind::Index(a, i) => format!("{}[{}]", expr(p, a), expr(p, i)),
        ExprKind::Cast(x) => format!("{}({})", TyDisplay(&e.ty, p), expr(p, x)),
        ExprKind::Some(x) => format!("some({})", expr(p, x)),
        ExprKind::IsSome(x) => format!("is_some({})", expr(p, x)),
        ExprKind::Unwrap(x) => format!("unwrap({})", expr(p, x)),
        ExprKind::Coalesce(a, b) => format!("({} ?? {})", expr(p, a), expr(p, b)),
        ExprKind::IsNull(x) => format!("is_null({})", expr(p, x)),
        ExprKind::ToIface(x, v) => format!("iface<vt{v}>({})", expr(p, x)),
        ExprKind::ChanNew(c) => format!("chan({})", c.as_ref().map(|c| expr(p, c)).unwrap_or_default()),
        ExprKind::Accelerate { mode, body } => format!("accelerate[mode={mode}] {}", expr(p, body)),
        ExprKind::EnumVal(i) => format!("{}#{i}", TyDisplay(&e.ty, p)),
    }
}
