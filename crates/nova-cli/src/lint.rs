//! AST-level lints: unused variables, unreachable code, self-assignment and
//! self-comparison.

use nova_syntax::ast::*;
use nova_syntax::{Diagnostic, Span};
use std::collections::HashMap;

struct Linter {
    scopes: Vec<HashMap<String, (Span, bool)>>,
    out: Vec<Diagnostic>,
}

impl Linter {
    fn push(&mut self) {
        self.scopes.push(HashMap::new());
    }
    fn pop(&mut self) {
        if let Some(s) = self.scopes.pop() {
            let mut v: Vec<_> = s.into_iter().filter(|(n, (_, used))| !used && !n.starts_with('_')).collect();
            v.sort_by_key(|(_, (sp, _))| sp.start);
            for (n, (sp, _)) in v {
                self.out.push(Diagnostic::warning(sp, format!("unused variable `{n}`")).with_help(format!("remove it or rename it to `_{n}`")));
            }
        }
    }
    fn declare(&mut self, n: &str, sp: Span) {
        if let Some(s) = self.scopes.last_mut() {
            s.insert(n.to_string(), (sp, false));
        }
    }
    fn use_name(&mut self, n: &str) {
        for s in self.scopes.iter_mut().rev() {
            if let Some(e) = s.get_mut(n) {
                e.1 = true;
                return;
            }
        }
    }
    fn block(&mut self, b: &Block) {
        self.push();
        let mut dead = false;
        for s in &b.stmts {
            if dead {
                self.out.push(Diagnostic::warning(s.span, "unreachable code"));
                dead = false;
            }
            self.stmt(s);
            if matches!(s.kind, StmtKind::Return(_) | StmtKind::Break | StmtKind::Continue) {
                dead = true;
            }
        }
        self.pop();
    }
    fn stmt(&mut self, s: &Stmt) {
        match &s.kind {
            StmtKind::Let { names, init, .. } => {
                if let Some(e) = init {
                    self.expr(e);
                }
                for (n, sp) in names {
                    if self.scopes.len() > 1 {
                        self.declare(n, *sp);
                    }
                }
            }
            StmtKind::Assign { target, value, op } => {
                if *op == AssignOp::Set {
                    if let (ExprKind::Ident(a), ExprKind::Ident(b)) = (&target.kind, &value.kind) {
                        if a == b {
                            self.out.push(Diagnostic::warning(s.span, format!("self-assignment of `{a}` has no effect")));
                        }
                    }
                }
                self.expr(target);
                self.expr(value);
            }
            StmtKind::MultiAssign { targets, value } => {
                for t in targets {
                    self.expr(t);
                }
                self.expr(value);
            }
            StmtKind::IncDec { target, .. } => self.expr(target),
            StmtKind::Expr(e) | StmtKind::Defer(e) | StmtKind::Spawn(e) => self.expr(e),
            StmtKind::If { cond, then, els } => {
                self.expr(cond);
                self.block(then);
                if let Some(e) = els {
                    self.stmt(e);
                }
            }
            StmtKind::While { cond, body } => {
                self.expr(cond);
                self.block(body);
            }
            StmtKind::For { init, cond, post, body } => {
                self.push();
                if let Some(i) = init {
                    self.stmt(i);
                }
                if let Some(c) = cond {
                    self.expr(c);
                }
                if let Some(p) = post {
                    self.stmt(p);
                }
                self.block(body);
                self.pop();
            }
            StmtKind::ForIn { key, value, iter, body } => {
                self.expr(iter);
                self.push();
                if let Some((k, sp)) = key {
                    self.declare(k, *sp);
                }
                self.declare(&value.0, value.1);
                self.block(body);
                self.pop();
            }
            StmtKind::Return(v) => {
                for e in v {
                    self.expr(e);
                }
            }
            StmtKind::Block(b) | StmtKind::Group(b) => self.block(b),
            StmtKind::Using { name, init, body } => {
                self.expr(init);
                self.push();
                self.declare(&name.0, name.1);
                self.use_name(&name.0);
                self.block(body);
                self.pop();
            }
            StmtKind::Break | StmtKind::Continue => {}
        }
    }
    fn expr(&mut self, e: &Expr) {
        match &e.kind {
            ExprKind::Ident(n) => self.use_name(n),
            ExprKind::Template(segs) => {
                for s in segs {
                    if let TemplateSeg::Expr(x) = s {
                        self.expr(x);
                    }
                }
            }
            ExprKind::Array(xs) | ExprKind::Tuple(xs) => xs.iter().for_each(|x| self.expr(x)),
            ExprKind::StructLit { fields, .. } => fields.iter().for_each(|(_, x, _)| self.expr(x)),
            ExprKind::ObjectLit(fields) => fields.iter().for_each(|(_, x)| self.expr(x)),
            ExprKind::Unary(_, x) | ExprKind::Await(x) | ExprKind::Cast(_, x) => self.expr(x),
            ExprKind::Binary(op, a, b) => {
                if matches!(op, BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Gt | BinOp::Le | BinOp::Ge) {
                    if let (ExprKind::Ident(x), ExprKind::Ident(y)) = (&a.kind, &b.kind) {
                        if x == y {
                            self.out.push(Diagnostic::warning(e.span, format!("comparing `{x}` with itself")));
                        }
                    }
                }
                self.expr(a);
                self.expr(b);
            }
            ExprKind::Ternary(a, b, c) => {
                self.expr(a);
                self.expr(b);
                self.expr(c);
            }
            ExprKind::Call { callee, args, .. } => {
                self.expr(callee);
                args.iter().for_each(|x| self.expr(x));
            }
            ExprKind::Field(x, _, _) => self.expr(x),
            ExprKind::Index(a, b) | ExprKind::Range(a, b) => {
                self.expr(a);
                self.expr(b);
            }
            ExprKind::Slice(a, b, c) => {
                self.expr(a);
                if let Some(b) = b {
                    self.expr(b);
                }
                if let Some(c) = c {
                    self.expr(c);
                }
            }
            ExprKind::Lambda { params, body, .. } => {
                self.push();
                for p in params {
                    self.declare(&p.name, p.span);
                    self.use_name(&p.name);
                }
                match body {
                    Body::Expr(x) => self.expr(x),
                    Body::Block(b) => self.block(b),
                }
                self.pop();
            }
            ExprKind::ChanNew { cap: Some(c), .. } => self.expr(c),
            ExprKind::Accelerate { body, .. } => self.block(body),
            ExprKind::Match { scrutinee, arms } => {
                self.expr(scrutinee);
                for a in arms {
                    if let Some(g) = &a.guard {
                        self.expr(g);
                    }
                    match &a.body {
                        Body::Expr(x) => self.expr(x),
                        Body::Block(b) => self.block(b),
                    }
                }
            }
            _ => {}
        }
    }
}

pub fn run(m: &Module) -> Vec<Diagnostic> {
    let mut l = Linter { scopes: vec![HashMap::new()], out: vec![] };
    for it in &m.items {
        match it {
            Item::Func(f) => {
                l.push();
                l.block(&f.body);
                l.pop();
            }
            Item::Stmt(s) => l.stmt(s),
            _ => {}
        }
    }
    l.out
}
