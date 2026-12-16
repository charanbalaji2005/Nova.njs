//! Statement and expression checking (child module of `check`).

use super::*;

fn lit_like(e: &ast::Expr) -> bool {
    match &e.kind {
        AK::Int(_) | AK::Float(_) | AK::Nil => true,
        AK::Unary(ast::UnOp::Neg, x) => lit_like(x),
        _ => false,
    }
}

fn accel_mode(name: &str) -> Option<u32> {
    Some(match name {
        "auto" => ACCEL_AUTO,
        "cpu" | "sequential" => ACCEL_CPU,
        "simd" => ACCEL_SIMD,
        "parallel" | "multicore" => ACCEL_PARALLEL,
        "gpu" => ACCEL_GPU,
        "cuda" => ACCEL_CUDA,
        "gpux" => ACCEL_GPUX,
        _ => return None,
    })
}

fn local(l: LocalId, ty: Ty) -> Expr {
    Expr::new(ExprKind::Local(l), ty)
}

fn int(v: i128) -> Expr {
    Expr::new(ExprKind::Int(v), Ty::INT)
}

fn builtin(b: Builtin, args: Vec<Expr>, ty: Ty) -> Expr {
    Expr::new(ExprKind::Call(Callee::Builtin(b), args), ty)
}

impl Checker {
    // ============================================================ bindings

    pub(crate) fn push_scope(&mut self) {
        self.ctx().scopes.push(Scope { vars: HashMap::new() });
    }
    pub(crate) fn pop_scope(&mut self) {
        self.ctx().scopes.pop();
    }

    pub(crate) fn declare(&mut self, name: &str, ty: Ty, span: Span, is_const: bool) -> Binding {
        let c = self.fstack.last().unwrap();
        if c.is_entry && c.scopes.len() == 1 {
            if let Some(g) = self.globals_by_name.get(name).copied() {
                self.prog.globals[g].ty = ty;
                return Binding::Global(g);
            }
        }
        if name != "_" && self.fstack.last().unwrap().scopes.last().unwrap().vars.contains_key(name) {
            self.err_help(span, format!("`{name}` is already declared in this scope"), format!("use `{name} = ...` to assign, or pick a new name"));
        }
        let l = self.ctx().add_local(name, ty);
        if is_const {
            self.ctx().consts.insert(l);
        }
        self.ctx().scopes.last_mut().unwrap().vars.insert(name.to_string(), Binding::Local(l));
        Binding::Local(l)
    }

    pub(crate) fn temp(&mut self, ty: Ty) -> LocalId {
        let l = self.ctx().add_local("$tmp", ty);
        self.ctx().consts.insert(l);
        l
    }

    pub(crate) fn lookup(&mut self, name: &str, span: Span) -> Option<Binding> {
        let top = self.fstack.len() - 1;
        for d in (0..=top).rev() {
            let found = self.fstack[d].scopes.iter().rev().find_map(|s| s.vars.get(name).copied());
            let Some(b) = found else { continue };
            let Binding::Local(l) = b else { return Some(b) };
            if d == top {
                return Some(b);
            }
            let mut cur = l;
            for k in d + 1..=top {
                if let Some(&inner) = self.fstack[k].capture_of.get(&cur) {
                    cur = inner;
                    continue;
                }
                let outer = k - 1;
                if self.fstack[outer].locals[cur].by_ref {
                    self.err_help(span, format!("closures cannot capture the method receiver `{name}`"), format!("copy it first: `let copy = {name}` and capture `copy`"));
                    return None;
                }
                let is_const = self.fstack[outer].consts.contains(&cur);
                let ty = self.fstack[outer].locals[cur].ty.clone();
                if !is_const {
                    self.fstack[outer].locals[cur].boxed = true;
                }
                let inner = self.fstack[k].add_local(name, ty);
                if is_const {
                    self.fstack[k].consts.insert(inner);
                } else {
                    self.fstack[k].locals[inner].boxed = true;
                }
                self.fstack[k].captures.push((inner, cur));
                self.fstack[k].capture_of.insert(cur, inner);
                cur = inner;
            }
            return Some(Binding::Local(cur));
        }
        self.globals_by_name.get(name).map(|g| Binding::Global(*g))
    }

    pub(crate) fn read_binding(&mut self, b: Binding, span: Span, name: &str) -> Expr {
        match b {
            Binding::Local(l) => {
                let t = self.ctx().locals[l].ty.clone();
                local(l, t)
            }
            Binding::Global(g) => {
                let t = self.prog.globals[g].ty.clone();
                if t == Ty::Never {
                    self.err_help(span, format!("global `{name}` is used before its type is known"), "move the declaration above its first use or annotate its type");
                }
                Expr::new(ExprKind::Global(g), t)
            }
        }
    }

    // ============================================================ statements

    pub(crate) fn block(&mut self, b: &ast::Block) -> Block {
        self.push_scope();
        let mut out = vec![];
        for s in &b.stmts {
            self.stmt(s, &mut out);
        }
        self.pop_scope();
        Block { stmts: out }
    }

    /// Check a block that may end in an expression whose value is the result.
    pub(crate) fn block_value(&mut self, b: &ast::Block, expected: Option<&Ty>) -> Expr {
        self.push_scope();
        let mut out = vec![];
        let n = b.stmts.len();
        let mut val = Expr::void();
        for (i, s) in b.stmts.iter().enumerate() {
            if i + 1 == n {
                if let SK::Expr(e) = &s.kind {
                    val = self.expr(e, expected);
                    break;
                }
            }
            self.stmt(s, &mut out);
        }
        self.pop_scope();
        let ty = val.ty.clone();
        if out.is_empty() {
            val
        } else {
            Expr::new(ExprKind::Seq(out, Box::new(val)), ty)
        }
    }

    pub(crate) fn stmt(&mut self, s: &ast::Stmt, out: &mut Vec<Stmt>) {
        out.push(Stmt::Loc(s.span));
        match &s.kind {
            SK::Let { names, ty, init, is_const } => self.let_stmt(names, ty.as_ref(), init.as_ref(), *is_const, s.span, out),
            SK::Assign { op, target, value } => self.assign(*op, target, value, out),
            SK::MultiAssign { targets, value } => {
                let v = self.expr(value, None);
                let ts = match &v.ty {
                    Ty::Tuple(ts) if ts.len() == targets.len() => ts.clone(),
                    t => {
                        let tstr = self.tys(t);
                        self.err(value.span, format!("expected {} values on the right-hand side, found `{tstr}`", targets.len()));
                        return;
                    }
                };
                let tmp = self.temp(v.ty.clone());
                out.push(Stmt::Let(tmp, v));
                let tupty = Ty::Tuple(ts.clone());
                for (i, (t, ety)) in targets.iter().zip(ts).enumerate() {
                    if matches!(&t.kind, AK::Ident(n) if n == "_") {
                        continue;
                    }
                    if let Some((p, pty)) = self.place(t) {
                        let val = Expr::new(ExprKind::TupleGet(Box::new(local(tmp, tupty.clone())), i), ety);
                        let val = self.coerce(val, &pty, t.span);
                        out.push(Stmt::Assign(p, val));
                    }
                }
            }
            SK::IncDec { target, inc } => {
                let one = ast::Expr { id: u32::MAX, kind: AK::Int(1), span: s.span };
                self.assign(if *inc { ast::AssignOp::Add } else { ast::AssignOp::Sub }, target, &one, out);
            }
            SK::Expr(e) => {
                let x = self.expr(e, None);
                out.push(Stmt::Expr(x));
            }
            SK::If { cond, then, els } => self.if_stmt(cond, then, els.as_deref(), out),
            SK::While { cond, body } => {
                let c = self.cond(cond);
                self.ctx().loop_depth += 1;
                let b = self.block(body);
                self.ctx().loop_depth -= 1;
                out.push(Stmt::Loop { cond: Some(c), body: b, post: None });
            }
            SK::For { init, cond, post, body } => {
                self.push_scope();
                let mut inner = vec![];
                if let Some(i) = init {
                    self.stmt(i, &mut inner);
                }
                let c = cond.as_ref().map(|c| self.cond(c));
                self.ctx().loop_depth += 1;
                let b = self.block(body);
                self.ctx().loop_depth -= 1;
                let p = post.as_ref().map(|p| {
                    let mut ps = vec![];
                    self.stmt(p, &mut ps);
                    Block { stmts: ps }
                });
                self.pop_scope();
                inner.push(Stmt::Loop { cond: c, body: b, post: p });
                out.push(Stmt::Block(Block { stmts: inner }));
            }
            SK::ForIn { key, value, iter, body } => self.for_in(key.as_ref(), value, iter, body, out),
            SK::Return(vals) => self.return_stmt(vals, s.span, out),
            SK::Break | SK::Continue => {
                if self.ctx().loop_depth == 0 {
                    let w = if matches!(s.kind, SK::Break) { "break" } else { "continue" };
                    self.err(s.span, format!("`{w}` outside of a loop"));
                }
                out.push(if matches!(s.kind, SK::Break) { Stmt::Break } else { Stmt::Continue });
            }
            SK::Block(b) => {
                let b = self.block(b);
                out.push(Stmt::Block(b));
            }
            SK::Defer(e) => {
                let clo = self.deferred(e, out);
                self.ctx().has_defer = true;
                out.push(Stmt::Defer(clo));
            }
            SK::Spawn(e) => {
                let clo = self.deferred(e, out);
                self.ctx().mark_impure("spawns a task");
                out.push(Stmt::Spawn(clo));
            }
            SK::Group(b) => {
                let b = self.block(b);
                self.ctx().mark_impure("spawns tasks");
                out.push(Stmt::Group(b));
            }
            SK::Using { name, init, body } => {
                self.push_scope();
                let v = self.expr(init, None);
                let vt = v.ty.clone();
                let mut inner = vec![];
                if let Binding::Local(l) = self.declare(&name.0, vt.clone(), name.1, true) {
                    inner.push(Stmt::Let(l, v));
                }
                // `name.close()` (or `dispose()` for tensors) as a deferred call
                let method = if vt == Ty::Tensor { "dispose" } else { "close" };
                let recv = ast::Expr { id: u32::MAX, kind: AK::Ident(name.0.clone()), span: name.1 };
                let callee = ast::Expr { id: u32::MAX, kind: AK::Field(Box::new(recv), method.into(), name.1), span: name.1 };
                let call = ast::Expr { id: u32::MAX, kind: AK::Call { callee: Box::new(callee), targs: vec![], args: vec![] }, span: name.1 };
                let nd = self.diags.len();
                let close = self.deferred(&call, &mut inner);
                if self.diags.len() > nd {
                    self.diags.truncate(nd);
                    let ts = self.tys(&vt);
                    self.err_help(
                        name.1,
                        format!("`using` needs a value with a `close()` method, but `{}` has type `{ts}`", name.0),
                        "use a file from `fs.open`, a tensor, or a struct with `func (x: T) close()`",
                    );
                }
                let b = self.block(body);
                self.pop_scope();
                self.ctx().has_defer = true;
                inner.push(Stmt::Using { close, body: b });
                out.push(Stmt::Block(Block { stmts: inner }));
            }
        }
    }

    pub(crate) fn let_stmt(&mut self, names: &[(String, Span)], ty: Option<&TypeExpr>, init: Option<&ast::Expr>, is_const: bool, span: Span, out: &mut Vec<Stmt>) {
        let tenv = self.tenv();
        let ann = ty.map(|t| self.resolve_type(t, &tenv));
        if names.len() == 1 {
            let (name, nspan) = &names[0];
            let value = match (init, &ann) {
                (Some(e), _) => {
                    let v = self.expr(e, ann.as_ref());
                    match &ann {
                        Some(t) => self.coerce(v, t, e.span),
                        None => v,
                    }
                }
                (None, Some(t)) => {
                    if is_const {
                        self.err(span, format!("constant `{name}` must be initialised"));
                    }
                    Expr::new(ExprKind::Zero, t.clone())
                }
                (None, None) => {
                    self.err_help(span, format!("cannot infer the type of `{name}`"), format!("add a type (`let {name}: int`) or an initial value"));
                    Expr::new(ExprKind::Zero, Ty::Never)
                }
            };
            let vt = value.ty.clone();
            if vt == Ty::Nil {
                self.err_help(span, format!("cannot infer the type of `{name}` from `nil`"), format!("annotate it, e.g. `let {name}: string? = nil`"));
            } else if vt == Ty::Void {
                self.err(span, format!("`{name}` would have type `void`: the expression produces no value"));
            } else if contains_never(&vt) && vt != Ty::Never {
                self.err_help(span, "cannot infer the element type of an empty collection", format!("annotate it, e.g. `let {name}: int[] = []`"));
            }
            match self.declare(name, vt, *nspan, is_const) {
                Binding::Local(l) => out.push(Stmt::Let(l, value)),
                Binding::Global(g) => out.push(Stmt::Assign(Place::Global(g), value)),
            }
            return;
        }
        // destructuring
        let Some(e) = init else {
            self.err(span, "destructuring declaration needs an initial value");
            return;
        };
        let v = self.expr(e, ann.as_ref());
        let ts = match &v.ty {
            Ty::Tuple(ts) if ts.len() == names.len() => ts.clone(),
            t => {
                let ts = self.tys(t);
                self.err(e.span, format!("cannot destructure `{ts}` into {} names", names.len()));
                return;
            }
        };
        let tmp = self.temp(v.ty.clone());
        let tupty = v.ty.clone();
        out.push(Stmt::Let(tmp, v));
        for (i, ((n, nsp), t)) in names.iter().zip(ts).enumerate() {
            if n == "_" {
                continue;
            }
            let val = Expr::new(ExprKind::TupleGet(Box::new(local(tmp, tupty.clone())), i), t.clone());
            match self.declare(n, t, *nsp, is_const) {
                Binding::Local(l) => out.push(Stmt::Let(l, val)),
                Binding::Global(g) => out.push(Stmt::Assign(Place::Global(g), val)),
            }
        }
    }

    pub(crate) fn assign(&mut self, op: ast::AssignOp, target: &ast::Expr, value: &ast::Expr, out: &mut Vec<Stmt>) {
        let Some((p, pty)) = self.place(target) else { return };
        if op == ast::AssignOp::Set {
            let v = self.expr(value, Some(&pty));
            let v = self.coerce(v, &pty, value.span);
            out.push(Stmt::Assign(p, v));
            return;
        }
        // compound: hoist index operands to avoid double evaluation
        let p = self.hoist_place(p, out);
        let cur = self.place_read(&p);
        let rhs = self.expr(value, Some(&pty));
        let bop = match op {
            ast::AssignOp::Add => BinOp::Add,
            ast::AssignOp::Sub => BinOp::Sub,
            ast::AssignOp::Mul => BinOp::Mul,
            ast::AssignOp::Div => BinOp::Div,
            _ => BinOp::Rem,
        };
        let v = self.binary_typed(bop, cur, rhs, target.span.to(value.span), value.span);
        let v = self.coerce(v, &pty, value.span);
        out.push(Stmt::Assign(p, v));
    }

    pub(crate) fn hoist_place(&mut self, p: Place, out: &mut Vec<Stmt>) -> Place {
        match p {
            Place::Index(a, i) => {
                let ta = self.temp(a.ty.clone());
                let ti = self.temp(i.ty.clone());
                let (aty, ity) = (a.ty.clone(), i.ty.clone());
                out.push(Stmt::Let(ta, *a));
                out.push(Stmt::Let(ti, *i));
                Place::Index(Box::new(local(ta, aty)), Box::new(local(ti, ity)))
            }
            Place::MapEntry(a, i) => {
                let ta = self.temp(a.ty.clone());
                let ti = self.temp(i.ty.clone());
                let (aty, ity) = (a.ty.clone(), i.ty.clone());
                out.push(Stmt::Let(ta, *a));
                out.push(Stmt::Let(ti, *i));
                Place::MapEntry(Box::new(local(ta, aty)), Box::new(local(ti, ity)))
            }
            Place::Field(inner, f) => Place::Field(Box::new(self.hoist_place(*inner, out)), f),
            other => other,
        }
    }

    /// Resolve an assignment target.
    pub(crate) fn place(&mut self, e: &ast::Expr) -> Option<(Place, Ty)> {
        match &e.kind {
            AK::Ident(n) => {
                let b = match self.lookup(n, e.span) {
                    Some(b) => b,
                    None => {
                        self.err(e.span, format!("cannot find `{n}` in this scope"));
                        return None;
                    }
                };
                match b {
                    Binding::Local(l) => {
                        if self.ctx().consts.contains(&l) {
                            let is_cap = self.ctx().capture_of.values().any(|v| *v == l);
                            if is_cap || self.ctx().locals[l].name == "$tmp" {
                                self.err(e.span, format!("cannot assign to captured constant `{n}`"));
                            } else {
                                self.err_help(e.span, format!("cannot assign to constant `{n}`"), "declare it with `let` instead of `const` to make it mutable");
                            }
                            return None;
                        }
                        if self.ctx().capture_of.values().any(|v| *v == l) {
                            self.ctx().mark_impure(format!("assigns captured variable `{n}`"));
                        }
                        let t = self.ctx().locals[l].ty.clone();
                        Some((Place::Local(l), t))
                    }
                    Binding::Global(g) => {
                        if self.const_globals.contains(&g) && !(self.fstack.len() == 1 && self.fstack[0].is_entry && self.prog.globals[g].ty == Ty::Never) {
                            self.err_help(e.span, format!("cannot assign to constant `{n}`"), "declare it with `let` instead of `const` to make it mutable");
                            return None;
                        }
                        self.ctx().mark_impure(format!("writes global `{n}`"));
                        Some((Place::Global(g), self.prog.globals[g].ty.clone()))
                    }
                }
            }
            AK::Field(obj, name, nsp) => {
                let (inner, ity) = self.place(obj)?;
                match &ity {
                    Ty::Struct(sid) => {
                        let fields = &self.prog.structs[*sid].fields;
                        match fields.iter().position(|f| &f.0 == name) {
                            Some(i) => {
                                let t = fields[i].1.clone();
                                Some((Place::Field(Box::new(inner), i), t))
                            }
                            None => {
                                let sname = self.prog.structs[*sid].name.clone();
                                let h = did_you_mean(name, self.prog.structs[*sid].fields.iter().map(|f| f.0.as_str()));
                                let d = Diagnostic::error(*nsp, format!("struct `{sname}` has no field `{name}`"));
                                self.diags.push(if let Some(h) = h { d.with_help(h) } else { d });
                                None
                            }
                        }
                    }
                    t => {
                        let ts = self.tys(t);
                        self.err(*nsp, format!("cannot assign to field `{name}` of type `{ts}`"));
                        None
                    }
                }
            }
            AK::Index(arr, idx) => {
                let a = self.expr(arr, None);
                match a.ty.clone() {
                    Ty::Array(el) => {
                        let i = self.expr(idx, Some(&Ty::INT));
                        let i = self.coerce(i, &Ty::INT, idx.span);
                        self.ctx().mark_impure("writes an array element");
                        Some((Place::Index(Box::new(a), Box::new(i)), *el))
                    }
                    Ty::Map(k, v) => {
                        let i = self.expr(idx, Some(&k));
                        let i = self.coerce(i, &k, idx.span);
                        self.ctx().mark_impure("writes a map entry");
                        Some((Place::MapEntry(Box::new(a), Box::new(i)), *v))
                    }
                    Ty::Str => {
                        self.err(e.span, "strings are immutable; build a new string instead");
                        None
                    }
                    t => {
                        let ts = self.tys(&t);
                        self.err(arr.span, format!("cannot index into a value of type `{ts}`"));
                        None
                    }
                }
            }
            _ => {
                self.err(e.span, "invalid assignment target");
                None
            }
        }
    }

    pub(crate) fn cond(&mut self, e: &ast::Expr) -> Expr {
        let c = self.expr(e, Some(&Ty::Bool));
        if c.ty != Ty::Bool && c.ty != Ty::Never {
            let ts = self.tys(&c.ty);
            let help = match &c.ty {
                Ty::Int(_) => "compare explicitly, e.g. `x != 0`",
                Ty::Optional(_) | Ty::Error => "compare with nil, e.g. `x != nil`",
                _ => "conditions must be `bool`",
            };
            self.err_help(e.span, format!("expected `bool` condition, found `{ts}`"), help);
        }
        c
    }

    /// `x != nil` / `x == nil` on an optional local → Some((name, inner type, is_ne))
    pub(crate) fn nil_test(&mut self, cond: &ast::Expr) -> Option<(String, Ty, bool)> {
        if let AK::Binary(op @ (BinOp::Ne | BinOp::Eq), a, b) = &cond.kind {
            if let (AK::Ident(n), AK::Nil) = (&a.kind, &b.kind) {
                let t = match self.lookup(n, a.span) {
                    Some(Binding::Local(l)) => self.ctx().locals[l].ty.clone(),
                    Some(Binding::Global(g)) => self.prog.globals[g].ty.clone(),
                    None => return None,
                };
                if let Ty::Optional(t) = t {
                    return Some((n.clone(), *t, *op == BinOp::Ne));
                }
            }
        }
        None
    }

    pub(crate) fn narrow(&mut self, name: &str, inner: Ty, span: Span, out: &mut Vec<Stmt>) {
        let src = match self.lookup(name, span) {
            Some(Binding::Local(l)) => {
                let oty = self.ctx().locals[l].ty.clone();
                local(l, oty)
            }
            Some(Binding::Global(g)) => Expr::new(ExprKind::Global(g), self.prog.globals[g].ty.clone()),
            None => return,
        };
        let nl = self.ctx().add_local(name, inner.clone());
        self.ctx().consts.insert(nl);
        self.ctx().scopes.last_mut().unwrap().vars.insert(name.to_string(), Binding::Local(nl));
        out.push(Stmt::Let(nl, Expr::new(ExprKind::Unwrap(Box::new(src)), inner)));
    }

    pub(crate) fn if_stmt(&mut self, cond: &ast::Expr, then: &ast::Block, els: Option<&ast::Stmt>, out: &mut Vec<Stmt>) {
        let nt = self.nil_test(cond);
        let c = self.cond(cond);
        // then-branch, with flow-sensitive narrowing for `x != nil`
        self.push_scope();
        let mut tstmts = vec![];
        if let Some((n, t, true)) = &nt {
            self.narrow(n, t.clone(), cond.span, &mut tstmts);
        }
        for s in &then.stmts {
            self.stmt(s, &mut tstmts);
        }
        self.pop_scope();
        let tb = Block { stmts: tstmts };
        let eb = els.map(|e| {
            self.push_scope();
            let mut es = vec![];
            if let Some((n, t, false)) = &nt {
                self.narrow(n, t.clone(), cond.span, &mut es);
            }
            match &e.kind {
                SK::Block(b) => {
                    for s in &b.stmts {
                        self.stmt(s, &mut es);
                    }
                }
                _ => self.stmt(e, &mut es),
            }
            self.pop_scope();
            Block { stmts: es }
        });
        let then_returns = block_returns(&tb);
        out.push(Stmt::If(c, tb, eb));
        // `if x == nil { return }` narrows x for the rest of the scope
        if let Some((n, t, false)) = nt {
            if then_returns && els.is_none() {
                self.narrow(&n, t, cond.span, out);
            }
        }
    }

    pub(crate) fn for_in(&mut self, key: Option<&(String, Span)>, value: &(String, Span), iter: &ast::Expr, body: &ast::Block, out: &mut Vec<Stmt>) {
        self.push_scope();
        let mut pre = vec![];
        let mut head: Vec<Stmt> = vec![];
        let loop_stmt;
        if let AK::Range(lo, hi) = &iter.kind {
            if key.is_some() {
                self.err(iter.span, "ranges yield a single value: write `for i in a..b`");
            }
            let l = self.expr(lo, Some(&Ty::INT));
            let lt = if l.ty.is_int() { l.ty.clone() } else { Ty::INT };
            let l = self.coerce(l, &lt, lo.span);
            let h = self.expr(hi, Some(&lt));
            let h = self.coerce(h, &lt, hi.span);
            let i = self.temp(lt.clone());
            self.ctx().consts.remove(&i);
            let end = self.temp(lt.clone());
            pre.push(Stmt::Let(i, l));
            pre.push(Stmt::Let(end, h));
            self.push_scope();
            let v = self.declare(&value.0, lt.clone(), value.1, false);
            if let Binding::Local(v) = v {
                head.push(Stmt::Let(v, local(i, lt.clone())));
            }
            self.ctx().loop_depth += 1;
            for s in &body.stmts {
                self.stmt(s, &mut head);
            }
            self.ctx().loop_depth -= 1;
            self.pop_scope();
            let cond = Expr::new(ExprKind::Cmp(CmpOp::Lt, Box::new(local(i, lt.clone())), Box::new(local(end, lt.clone()))), Ty::Bool);
            let one = Expr::new(ExprKind::Int(1), lt.clone());
            let inc = Expr::new(ExprKind::Arith(ArithOp::Add, Box::new(local(i, lt.clone())), Box::new(one)), lt.clone());
            loop_stmt = Stmt::Loop { cond: Some(cond), body: Block { stmts: head }, post: Some(Block { stmts: vec![Stmt::Assign(Place::Local(i), inc)] }) };
        } else {
            let it = self.expr(iter, None);
            match it.ty.clone() {
                Ty::Chan(el) => {
                    if key.is_some() {
                        self.err(iter.span, "channels yield a single value: write `for v in ch`");
                    }
                    self.push_scope();
                    let v = self.ctx().add_local(&value.0, (*el).clone());
                    self.ctx().scopes.last_mut().unwrap().vars.insert(value.0.clone(), Binding::Local(v));
                    self.ctx().loop_depth += 1;
                    for s in &body.stmts {
                        self.stmt(s, &mut head);
                    }
                    self.ctx().loop_depth -= 1;
                    self.pop_scope();
                    self.ctx().mark_impure("receives from a channel");
                    loop_stmt = Stmt::ChanLoop { chan: it, var: v, body: Block { stmts: head } };
                }
                Ty::Array(_) | Ty::Str | Ty::Map(..) => {
                    // materialise the sequence we iterate over
                    let (seq, el, map) = match it.ty.clone() {
                        Ty::Array(el) => (it, *el, None),
                        Ty::Str => (builtin(Builtin::StrMethod("chars"), vec![it], Ty::Array(Box::new(Ty::Str))), Ty::Str, None),
                        Ty::Map(k, v) => {
                            let mt = it.ty.clone();
                            let m = self.temp(mt.clone());
                            pre.push(Stmt::Let(m, it));
                            (builtin(Builtin::MapKeys, vec![local(m, mt.clone())], Ty::Array(k.clone())), *k, Some((m, mt, *v)))
                        }
                        _ => unreachable!(),
                    };
                    let aty = seq.ty.clone();
                    let arr = self.temp(aty.clone());
                    let i = self.temp(Ty::INT);
                    self.ctx().consts.remove(&i);
                    pre.push(Stmt::Let(arr, seq));
                    pre.push(Stmt::Let(i, int(0)));
                    self.push_scope();
                    let elem = Expr::new(ExprKind::Index(Box::new(local(arr, aty.clone())), Box::new(local(i, Ty::INT))), el.clone());
                    match (&map, key) {
                        (Some((m, mt, vt)), Some(k)) => {
                            // for k, v in map
                            if let Binding::Local(kl) = self.declare(&k.0, el.clone(), k.1, false) {
                                head.push(Stmt::Let(kl, elem));
                                let mv = builtin(Builtin::MapGet, vec![local(*m, mt.clone()), local(kl, el.clone())], vt.clone());
                                if let Binding::Local(vl) = self.declare(&value.0, vt.clone(), value.1, false) {
                                    head.push(Stmt::Let(vl, mv));
                                }
                            }
                        }
                        _ => {
                            if let Some(k) = key {
                                if let Binding::Local(kl) = self.declare(&k.0, Ty::INT, k.1, false) {
                                    head.push(Stmt::Let(kl, local(i, Ty::INT)));
                                }
                            }
                            if let Binding::Local(vl) = self.declare(&value.0, el.clone(), value.1, false) {
                                head.push(Stmt::Let(vl, elem));
                            }
                        }
                    }
                    self.ctx().loop_depth += 1;
                    for s in &body.stmts {
                        self.stmt(s, &mut head);
                    }
                    self.ctx().loop_depth -= 1;
                    self.pop_scope();
                    let len = builtin(Builtin::Len, vec![local(arr, aty.clone())], Ty::INT);
                    let cond = Expr::new(ExprKind::Cmp(CmpOp::Lt, Box::new(local(i, Ty::INT)), Box::new(len)), Ty::Bool);
                    let inc = Expr::new(ExprKind::Arith(ArithOp::Add, Box::new(local(i, Ty::INT)), Box::new(int(1))), Ty::INT);
                    loop_stmt = Stmt::Loop { cond: Some(cond), body: Block { stmts: head }, post: Some(Block { stmts: vec![Stmt::Assign(Place::Local(i), inc)] }) };
                }
                Ty::Never => {
                    self.pop_scope();
                    return;
                }
                t => {
                    let ts = self.tys(&t);
                    self.err_help(iter.span, format!("cannot iterate over a value of type `{ts}`"), "for-in works on arrays, strings, maps, channels and ranges `a..b`");
                    self.pop_scope();
                    return;
                }
            }
        }
        self.pop_scope();
        pre.push(loop_stmt);
        out.push(Stmt::Block(Block { stmts: pre }));
    }

    pub(crate) fn return_stmt(&mut self, vals: &[ast::Expr], span: Span, out: &mut Vec<Stmt>) {
        let expected = self.ctx().ret.clone();
        let v = match vals.len() {
            0 => None,
            1 => Some(self.expr(&vals[0], expected.as_ref())),
            _ => {
                let ets: Option<Vec<Ty>> = match &expected {
                    Some(Ty::Tuple(ts)) if ts.len() == vals.len() => Some(ts.clone()),
                    _ => None,
                };
                let mut items = vec![];
                for (i, v) in vals.iter().enumerate() {
                    let et = ets.as_ref().map(|t| t[i].clone());
                    let x = self.expr(v, et.as_ref());
                    let x = match &et {
                        Some(t) => self.coerce(x, t, v.span),
                        None => x,
                    };
                    items.push(x);
                }
                let t = Ty::Tuple(items.iter().map(|i| i.ty.clone()).collect());
                Some(Expr::new(ExprKind::TupleLit(items), t))
            }
        };
        match (expected, v) {
            (None, None) => {
                self.ctx().ret = Some(Ty::Void);
                out.push(Stmt::Return(None));
            }
            (None, Some(v)) => {
                self.ctx().ret = Some(v.ty.clone());
                out.push(Stmt::Return(Some(v)));
            }
            (Some(Ty::Void), None) => out.push(Stmt::Return(None)),
            (Some(Ty::Void), Some(v)) => {
                if v.ty != Ty::Void {
                    self.err_help(span, "this function does not return a value", "add a return type to the signature, e.g. `func f(): int`");
                }
                out.push(Stmt::Expr(v));
                out.push(Stmt::Return(None));
            }
            (Some(t), None) => {
                let ts = self.tys(&t);
                self.err(span, format!("missing return value of type `{ts}`"));
                out.push(Stmt::Return(None));
            }
            (Some(t), Some(v)) => {
                let sp = vals.last().map(|v| vals[0].span.to(v.span)).unwrap_or(span);
                let v = self.coerce(v, &t, sp);
                out.push(Stmt::Return(Some(v)));
            }
        }
    }

    /// Lower the operand of `spawn` / `defer` (and async calls) into a closure.
    /// Call arguments are evaluated now (Go semantics); block bodies capture
    /// by reference.
    pub(crate) fn deferred(&mut self, e: &ast::Expr, out: &mut Vec<Stmt>) -> Expr {
        if let AK::Lambda { .. } = &e.kind {
            let want = Ty::Func(vec![], Box::new(Ty::Void));
            let c = self.expr(e, Some(&want));
            if let Ty::Func(ps, _) = &c.ty {
                if !ps.is_empty() {
                    self.err(e.span, "a spawned/deferred function must take no parameters");
                }
            }
            return c;
        }
        let call = self.expr(e, None);
        if !matches!(call.kind, ExprKind::Call(..) | ExprKind::MethodCall(..)) {
            self.err_help(e.span, "expected a function call or a block", "write `spawn f(x)` or `spawn { ... }`");
        }
        let ret = call.ty.clone();
        self.wrap_call_in_closure(call, ret, out)
    }

    pub(crate) fn wrap_call_in_closure(&mut self, call: Expr, ret: Ty, out: &mut Vec<Stmt>) -> Expr {
        let mut ctx = FnCtx::new(Some(ret.clone()), true);
        ctx.mark_impure("deferred call wrapper");
        let mut outer_caps = vec![];
        let mut hoist = |this: &mut Checker, ctx: &mut FnCtx, e: Expr, out: &mut Vec<Stmt>| -> Expr {
            if matches!(e.kind, ExprKind::Int(_) | ExprKind::Float(_) | ExprKind::Bool(_) | ExprKind::Str(_) | ExprKind::Zero | ExprKind::FuncRef(_) | ExprKind::EnumVal(_)) {
                return e;
            }
            let t = e.ty.clone();
            let tmp = this.temp(t.clone());
            out.push(Stmt::Let(tmp, e));
            let inner = ctx.add_local("$cap", t.clone());
            ctx.consts.insert(inner);
            ctx.captures.push((inner, tmp));
            outer_caps.push(tmp);
            local(inner, t)
        };
        let ty = call.ty.clone();
        let new_call = match call.kind {
            ExprKind::Call(callee, args) => {
                let callee = match callee {
                    Callee::Indirect(f) => Callee::Indirect(Box::new(hoist(self, &mut ctx, *f, out))),
                    Callee::Dynamic(i, m) => Callee::Dynamic(Box::new(hoist(self, &mut ctx, *i, out)), m),
                    c => c,
                };
                if let Callee::Direct(f) = &callee {
                    ctx.callees.push(*f);
                }
                let args = args.into_iter().map(|a| hoist(self, &mut ctx, a, out)).collect();
                Expr::new(ExprKind::Call(callee, args), ty)
            }
            ExprKind::MethodCall(f, p, args) => {
                let rt = self.prog.funcs[f].locals.first().map(|l| l.ty.clone()).unwrap_or(Ty::Void);
                let _ = rt;
                let pr = self.place_read(&p);
                let recv = hoist(self, &mut ctx, pr, out);
                let rl = match recv.kind {
                    ExprKind::Local(l) => l,
                    _ => unreachable!(),
                };
                let args = args.into_iter().map(|a| hoist(self, &mut ctx, a, out)).collect();
                Expr::new(ExprKind::MethodCall(f, Place::Local(rl), args), ty)
            }
            k => Expr::new(k, ty),
        };
        let body = if ret == Ty::Void { vec![Stmt::Expr(new_call)] } else { vec![Stmt::Return(Some(new_call))] };
        self.lambda_count += 1;
        let fid = self.new_func_slot(format!("$closure{}", self.lambda_count));
        let caps = ctx.captures.clone();
        self.finish_func(fid, ctx, vec![], ret.clone(), Block { stmts: body }, false, true);
        let _ = caps;
        Expr::new(ExprKind::MakeClosure { func: fid, captures: outer_caps }, Ty::Func(vec![], Box::new(ret)))
    }

    // ============================================================ coercion

    pub(crate) fn coerce(&mut self, e: Expr, to: &Ty, span: Span) -> Expr {
        if &e.ty == to || *to == Ty::Never {
            return e;
        }
        match (&e.ty, to) {
            (Ty::Never, _) => {
                let t = to.clone();
                return Expr::new(ExprKind::Seq(vec![Stmt::Expr(e)], Box::new(Expr::new(ExprKind::Zero, t.clone()))), t);
            }
            (Ty::Nil, Ty::Optional(_) | Ty::Error | Ty::Chan(_) | Ty::Map(..) | Ty::Tensor | Ty::Func(..) | Ty::Future(_)) => {
                return Expr::new(ExprKind::Zero, to.clone());
            }
            _ => {}
        }
        // literal adaptation
        if let ExprKind::Int(v) = e.kind {
            match to {
                Ty::Int(k) => {
                    if v < k.min() || v > k.max() {
                        self.err(span, format!("integer literal {v} does not fit in `{}`", k.name()));
                    }
                    return Expr::new(ExprKind::Int(v), to.clone());
                }
                Ty::F32 | Ty::F64 => return Expr::new(ExprKind::Float(v as f64), to.clone()),
                Ty::Optional(inner) if inner.is_numeric() => {
                    let x = self.coerce(e, inner, span);
                    return Expr::new(ExprKind::Some(Box::new(x)), to.clone());
                }
                _ => {}
            }
        }
        if let (ExprKind::Float(v), Ty::F32 | Ty::F64) = (&e.kind, to) {
            return Expr::new(ExprKind::Float(*v), to.clone());
        }
        match (&e.ty, to) {
            (Ty::Array(a), Ty::Array(b)) if matches!(e.kind, ExprKind::ArrayLit(_)) && (**a == Ty::Never || a.is_numeric()) => {
                let b = (**b).clone();
                if let ExprKind::ArrayLit(items) = e.kind {
                    let items = items.into_iter().map(|i| self.coerce(i, &b, span)).collect();
                    return Expr::new(ExprKind::ArrayLit(items), to.clone());
                }
                unreachable!()
            }
            (Ty::Tuple(a), Ty::Tuple(b)) if a.len() == b.len() && matches!(e.kind, ExprKind::TupleLit(_)) => {
                let bs = b.clone();
                if let ExprKind::TupleLit(items) = e.kind {
                    let items = items.into_iter().zip(bs.iter()).map(|(i, t)| self.coerce(i, t, span)).collect();
                    return Expr::new(ExprKind::TupleLit(items), to.clone());
                }
                unreachable!()
            }
            (Ty::Map(..), Ty::Map(..)) if contains_never(&e.ty) => return Expr::new(e.kind, to.clone()),
            (from, Ty::Optional(inner)) if from == &**inner || coercible(from, inner) => {
                let inner = (**inner).clone();
                let x = self.coerce(e, &inner, span);
                return Expr::new(ExprKind::Some(Box::new(x)), to.clone());
            }
            (Ty::Struct(sid), Ty::Iface(iid)) => {
                let (sid, iid) = (*sid, *iid);
                if let Some(vt) = self.vtable_for(sid, iid, span) {
                    return Expr::new(ExprKind::ToIface(Box::new(e), vt), to.clone());
                }
                return Expr::new(ExprKind::Zero, to.clone());
            }
            _ => {}
        }
        let (a, b) = (self.tys(&e.ty), self.tys(to));
        let help = if e.ty.is_numeric() && to.is_numeric() {
            Some(format!("convert explicitly: `{b}(value)`"))
        } else if *to == Ty::Str {
            Some("convert explicitly with `string(value)` or use a template literal `${value}`".into())
        } else if e.ty == Ty::Nil {
            Some(format!("`nil` is only valid for optional types; use `{b}?`"))
        } else {
            None
        };
        let d = Diagnostic::error(span, format!("type mismatch: expected `{b}`, found `{a}`"));
        self.diags.push(match help {
            Some(h) => d.with_help(h),
            None => d,
        });
        Expr::new(ExprKind::Zero, to.clone())
    }

    pub(crate) fn vtable_for(&mut self, sid: StructId, iid: IfaceId, span: Span) -> Option<usize> {
        if let Some(v) = self.vtable_ids.get(&(sid, iid)) {
            return Some(*v);
        }
        let methods = self.prog.ifaces[iid].methods.clone();
        let mut fids = vec![];
        let mut missing = vec![];
        for (name, ps, r) in &methods {
            match self.method_func(sid, name) {
                Some(f) => {
                    let (fps, fr) = self.func_sig(f);
                    if &fps[1..] != ps.as_slice() || &fr != r {
                        missing.push(format!("`{name}` has the wrong signature"));
                    }
                    fids.push(f);
                }
                None => missing.push(format!("missing method `{name}`")),
            }
        }
        if !missing.is_empty() {
            let (s, i) = (self.prog.structs[sid].name.clone(), self.prog.ifaces[iid].name.clone());
            self.err(span, format!("`{s}` does not implement interface `{i}`: {}", missing.join(", ")));
            return None;
        }
        let id = self.prog.vtables.len();
        self.prog.vtables.push(VTable { sid, iface: iid, methods: fids });
        self.vtable_ids.insert((sid, iid), id);
        Some(id)
    }

    // ============================================================ expressions

    pub(crate) fn expr(&mut self, e: &ast::Expr, expected: Option<&Ty>) -> Expr {
        match &e.kind {
            AK::Int(v) => {
                let v = *v as i128;
                match expected {
                    Some(Ty::Int(k)) => {
                        if v > k.max() {
                            self.err(e.span, format!("integer literal {v} does not fit in `{}`", k.name()));
                        }
                        Expr::new(ExprKind::Int(v), Ty::Int(*k))
                    }
                    Some(t @ (Ty::F32 | Ty::F64)) => Expr::new(ExprKind::Float(v as f64), t.clone()),
                    _ => {
                        if v > i64::MAX as i128 {
                            self.err_help(e.span, format!("integer literal {v} does not fit in `int`"), "annotate the type as `uint`");
                        }
                        Expr::new(ExprKind::Int(v), Ty::INT)
                    }
                }
            }
            AK::Float(v) => Expr::new(ExprKind::Float(*v), if expected == Some(&Ty::F32) { Ty::F32 } else { Ty::F64 }),
            AK::Str(s) => Expr::new(ExprKind::Str(s.clone()), Ty::Str),
            AK::Bool(b) => Expr::new(ExprKind::Bool(*b), Ty::Bool),
            AK::Nil => match expected {
                Some(t @ (Ty::Optional(_) | Ty::Error | Ty::Chan(_) | Ty::Map(..) | Ty::Tensor | Ty::Func(..))) => Expr::new(ExprKind::Zero, t.clone()),
                _ => Expr::new(ExprKind::Zero, Ty::Nil),
            },
            AK::Template(segs) => {
                let mut parts = vec![];
                for s in segs {
                    match s {
                        ast::TemplateSeg::Lit(l) => {
                            if !l.is_empty() {
                                parts.push(Expr::new(ExprKind::Str(l.clone()), Ty::Str));
                            }
                        }
                        ast::TemplateSeg::Expr(x) => {
                            let v = self.expr(x, None);
                            parts.push(self.to_str(v, x.span));
                        }
                    }
                }
                match parts.len() {
                    0 => Expr::new(ExprKind::Str(String::new()), Ty::Str),
                    1 => parts.pop().unwrap(),
                    _ => builtin(Builtin::StrConcat, parts, Ty::Str),
                }
            }
            AK::Ident(n) => self.ident(n, e.span, expected),
            AK::Array(items) => {
                let mut elem = match expected {
                    Some(Ty::Array(t)) => Some((**t).clone()),
                    _ => None,
                };
                let mut out = vec![];
                // pick the element type from the first non-literal item if not given
                if elem.is_none() {
                    if let Some(first) = items.iter().find(|i| !lit_like(i)).or(items.first()) {
                        let probe = self.expr(first, None);
                        elem = Some(probe.ty.clone());
                        // re-check all items below with this expectation; discard probe diagnostics duplication
                        let ndiag = self.diags.len();
                        let _ = ndiag;
                        if items.len() == 1 {
                            return Expr::new(ExprKind::ArrayLit(vec![probe.clone()]), Ty::Array(Box::new(probe.ty)));
                        }
                        // check the remaining items in order, reusing the probe for `first`
                        for it in items {
                            if std::ptr::eq(it, first) {
                                out.push(probe.clone());
                            } else {
                                let et = elem.clone().unwrap();
                                let x = self.expr(it, Some(&et));
                                out.push(self.coerce(x, &et, it.span));
                            }
                        }
                        let et = elem.unwrap();
                        return Expr::new(ExprKind::ArrayLit(out), Ty::Array(Box::new(et)));
                    }
                }
                let et = elem.unwrap_or(Ty::Never);
                for it in items {
                    let x = self.expr(it, Some(&et));
                    out.push(self.coerce(x, &et, it.span));
                }
                Expr::new(ExprKind::ArrayLit(out), Ty::Array(Box::new(et)))
            }
            AK::StructLit { name, targs, fields } => self.struct_lit(name, targs, fields, e.span, expected),
            AK::ObjectLit(fields) if matches!(expected, Some(Ty::Map(..))) => {
                let mt = expected.unwrap().clone();
                let Ty::Map(kt, vt) = mt.clone() else { unreachable!() };
                if *kt != Ty::Str && !fields.is_empty() {
                    self.err(e.span, "object literal keys are strings; this map needs non-string keys");
                }
                let tmp = self.temp(mt.clone());
                let mut stmts = vec![Stmt::Let(tmp, Expr::new(ExprKind::Zero, mt.clone()))];
                for (k, v) in fields {
                    let x = self.expr(v, Some(&vt));
                    let x = self.coerce(x, &vt, v.span);
                    let key = Expr::new(ExprKind::Str(k.clone()), Ty::Str);
                    stmts.push(Stmt::Assign(Place::MapEntry(Box::new(local(tmp, mt.clone())), Box::new(key)), x));
                }
                Expr::new(ExprKind::Seq(stmts, Box::new(local(tmp, mt.clone()))), mt)
            }
            AK::ObjectLit(fields) => {
                let mut vals = vec![];
                let mut sig = vec![];
                for (k, v) in fields {
                    let x = self.expr(v, None);
                    if x.ty == Ty::Nil || x.ty == Ty::Void {
                        self.err(v.span, format!("cannot infer a type for field `{k}`"));
                    }
                    sig.push((k.clone(), x.ty.clone()));
                    vals.push(x);
                }
                let sid = match self.anon_structs.get(&sig) {
                    Some(s) => *s,
                    None => {
                        let id = self.prog.structs.len();
                        self.prog.structs.push(StructDef {
                            name: format!("{{{}}}", sig.iter().map(|f| f.0.clone()).collect::<Vec<_>>().join(", ")),
                            fields: sig.clone(),
                            anonymous: true,
                        });
                        self.anon_structs.insert(sig, id);
                        id
                    }
                };
                Expr::new(ExprKind::StructLit(vals), Ty::Struct(sid))
            }
            AK::Tuple(items) => {
                let ets = match expected {
                    Some(Ty::Tuple(ts)) if ts.len() == items.len() => Some(ts.clone()),
                    _ => None,
                };
                let xs: Vec<Expr> = items
                    .iter()
                    .enumerate()
                    .map(|(i, x)| {
                        let et = ets.as_ref().map(|t| t[i].clone());
                        let v = self.expr(x, et.as_ref());
                        match &et {
                            Some(t) => self.coerce(v, t, x.span),
                            None => v,
                        }
                    })
                    .collect();
                let t = Ty::Tuple(xs.iter().map(|x| x.ty.clone()).collect());
                Expr::new(ExprKind::TupleLit(xs), t)
            }
            AK::Unary(op, x) => {
                if let (ast::UnOp::Neg, AK::Int(v)) = (op, &x.kind) {
                    let v = -(*v as i128);
                    return match expected {
                        Some(t @ (Ty::F32 | Ty::F64)) => Expr::new(ExprKind::Float(v as f64), t.clone()),
                        Some(Ty::Int(k)) if k.signed() => {
                            if v < k.min() {
                                self.err(e.span, format!("integer literal {v} does not fit in `{}`", k.name()));
                            }
                            Expr::new(ExprKind::Int(v), Ty::Int(*k))
                        }
                        _ => {
                            if v < i64::MIN as i128 {
                                self.err(e.span, "integer literal does not fit in `int`");
                            }
                            Expr::new(ExprKind::Int(v), Ty::INT)
                        }
                    };
                }
                if let (ast::UnOp::Neg, AK::Float(v)) = (op, &x.kind) {
                    return Expr::new(ExprKind::Float(-*v), if expected == Some(&Ty::F32) { Ty::F32 } else { Ty::F64 });
                }
                let v = self.expr(x, expected);
                match op {
                    ast::UnOp::Neg => {
                        if v.ty == Ty::Tensor {
                            return builtin(Builtin::Tensor("scalar:mul"), vec![v, Expr::new(ExprKind::Float(-1.0), Ty::F64)], Ty::Tensor);
                        }
                        if !v.ty.is_numeric() && v.ty != Ty::Never {
                            let ts = self.tys(&v.ty);
                            self.err(e.span, format!("cannot negate a value of type `{ts}`"));
                        }
                        let t = v.ty.clone();
                        Expr::new(ExprKind::Unary(UnaryOp::Neg, Box::new(v)), t)
                    }
                    ast::UnOp::Not => {
                        if v.ty != Ty::Bool && v.ty != Ty::Never {
                            let ts = self.tys(&v.ty);
                            self.err(e.span, format!("`!` expects a `bool`, found `{ts}`"));
                        }
                        Expr::new(ExprKind::Unary(UnaryOp::Not, Box::new(v)), Ty::Bool)
                    }
                    ast::UnOp::BitNot => {
                        if !v.ty.is_int() {
                            let ts = self.tys(&v.ty);
                            self.err(e.span, format!("`~` expects an integer, found `{ts}`"));
                        }
                        let t = v.ty.clone();
                        Expr::new(ExprKind::Unary(UnaryOp::BitNot, Box::new(v)), t)
                    }
                }
            }
            AK::Binary(op, a, b) => self.binary(*op, a, b, e.span, expected),
            AK::Ternary(c, a, b) => {
                let c = self.cond(c);
                let x = self.expr(a, expected);
                let t = if x.ty == Ty::Nil { expected.cloned().unwrap_or(Ty::Nil) } else { x.ty.clone() };
                let y = self.expr(b, Some(&t));
                let (x, y, t) = if x.ty == Ty::Nil && y.ty != Ty::Nil {
                    let t = Ty::Optional(Box::new(y.ty.clone()));
                    let t = expected.cloned().unwrap_or(t);
                    (self.coerce(x, &t, a.span), self.coerce(y, &t, b.span), t)
                } else {
                    let y = self.coerce(y, &t, b.span);
                    (x, y, t)
                };
                Expr::new(ExprKind::If(Box::new(c), Box::new(x), Box::new(y)), t)
            }
            AK::Call { callee, targs, args } => self.call(callee, targs, args, e.span, expected),
            AK::Field(obj, name, nsp) => self.field(obj, name, *nsp, e.span),
            AK::Index(arr, idx) => {
                let a = self.expr(arr, None);
                match a.ty.clone() {
                    Ty::Array(el) => {
                        let i = self.expr(idx, Some(&Ty::INT));
                        let i = self.coerce(i, &Ty::INT, idx.span);
                        Expr::new(ExprKind::Index(Box::new(a), Box::new(i)), *el)
                    }
                    Ty::Map(k, v) => {
                        let i = self.expr(idx, Some(&k));
                        let i = self.coerce(i, &k, idx.span);
                        builtin(Builtin::MapGet, vec![a, i], *v)
                    }
                    Ty::Str => {
                        let i = self.expr(idx, Some(&Ty::INT));
                        let i = self.coerce(i, &Ty::INT, idx.span);
                        builtin(Builtin::StrMethod("byteAt"), vec![a, i], Ty::Int(IntTy::U8))
                    }
                    Ty::Tuple(ts) => match &idx.kind {
                        AK::Int(n) if (*n as usize) < ts.len() => Expr::new(ExprKind::TupleGet(Box::new(a), *n as usize), ts[*n as usize].clone()),
                        _ => {
                            self.err(idx.span, "tuple index must be an integer literal within bounds");
                            Expr::new(ExprKind::Zero, Ty::Never)
                        }
                    },
                    Ty::Never => Expr::new(ExprKind::Zero, Ty::Never),
                    t => {
                        let ts = self.tys(&t);
                        self.err(arr.span, format!("cannot index into a value of type `{ts}`"));
                        Expr::new(ExprKind::Zero, Ty::Never)
                    }
                }
            }
            AK::Slice(arr, lo, hi) => {
                let a = self.expr(arr, None);
                let lo = match lo {
                    Some(l) => {
                        let x = self.expr(l, Some(&Ty::INT));
                        self.coerce(x, &Ty::INT, l.span)
                    }
                    None => int(0),
                };
                let hi = match hi {
                    Some(h) => {
                        let x = self.expr(h, Some(&Ty::INT));
                        self.coerce(x, &Ty::INT, h.span)
                    }
                    None => int(-1),
                };
                match a.ty.clone() {
                    Ty::Array(_) => {
                        let t = a.ty.clone();
                        builtin(Builtin::ArraySlice, vec![a, lo, hi], t)
                    }
                    Ty::Str => builtin(Builtin::StrMethod("substring"), vec![a, lo, hi], Ty::Str),
                    t => {
                        let ts = self.tys(&t);
                        self.err(arr.span, format!("cannot slice a value of type `{ts}`"));
                        Expr::new(ExprKind::Zero, Ty::Never)
                    }
                }
            }
            AK::Range(..) => {
                self.err_help(e.span, "a range can only be used in a `for ... in` loop", "write `for i in 0..n { ... }`");
                Expr::new(ExprKind::Zero, Ty::Never)
            }
            AK::Lambda { params, ret, body, .. } => self.lambda(params, ret.as_ref(), body, expected, e.span),
            AK::ChanNew { elem, cap } => {
                let tenv = self.tenv();
                let et = self.resolve_type(elem, &tenv);
                let c = cap.as_ref().map(|c| {
                    let x = self.expr(c, Some(&Ty::INT));
                    Box::new(self.coerce(x, &Ty::INT, c.span))
                });
                Expr::new(ExprKind::ChanNew(c), Ty::Chan(Box::new(et)))
            }
            AK::Accelerate { mode, body } => {
                let m = match mode {
                    None => ACCEL_AUTO,
                    Some((name, sp)) => match accel_mode(name) {
                        Some(m) => m,
                        None => {
                            self.err_help(
                                *sp,
                                format!("unknown acceleration mode `{name}`"),
                                "valid modes: auto, cpu, simd, parallel, gpu, cuda, gpux (also `accelerate(device: \"cuda\")`)",
                            );
                            ACCEL_AUTO
                        }
                    },
                };
                self.ctx().accel.push(m);
                let v = self.block_value(body, expected);
                self.ctx().accel.pop();
                let t = v.ty.clone();
                Expr::new(ExprKind::Accelerate { mode: m, body: Box::new(v) }, t)
            }
            AK::Match { scrutinee, arms } => self.match_expr(scrutinee, arms, e.span, expected),
            AK::Await(x) => {
                let v = self.expr(x, None);
                self.ctx().mark_impure("awaits a future");
                match v.ty.clone() {
                    Ty::Future(t) => builtin(Builtin::FutureAwait, vec![v], *t),
                    _ => v,
                }
            }
            AK::Cast(t, x) => {
                let tenv = self.tenv();
                let t = self.resolve_type(t, &tenv);
                let v = self.expr(x, None);
                Expr::new(ExprKind::Cast(Box::new(v)), t)
            }
        }
    }

    pub(crate) fn to_str(&mut self, v: Expr, span: Span) -> Expr {
        match v.ty {
            Ty::Str => v,
            Ty::Void => {
                self.err(span, "cannot convert a `void` expression to a string");
                Expr::new(ExprKind::Str(String::new()), Ty::Str)
            }
            _ => builtin(Builtin::ToStr, vec![v], Ty::Str),
        }
    }

    pub(crate) fn ident(&mut self, n: &str, span: Span, expected: Option<&Ty>) -> Expr {
        if let Some(b) = self.lookup(n, span) {
            return self.read_binding(b, span, n);
        }
        if self.funcs.contains_key(n) {
            let decl_tps = self.funcs[n].decl.tparams.len();
            if decl_tps > 0 {
                // generic function used as a value: infer from expected func type
                if let Some(Ty::Func(ps, _)) = expected {
                    let d = self.funcs[n].decl.clone();
                    let tps: Vec<String> = d.tparams.iter().map(|t| t.0.clone()).collect();
                    let mut binds = HashMap::new();
                    for (p, t) in d.params.iter().zip(ps) {
                        if let Some(pt) = &p.ty {
                            self.unify(pt, t, &tps, &mut binds);
                        }
                    }
                    if tps.iter().all(|t| binds.contains_key(t)) {
                        let targs = tps.iter().map(|t| binds[t].clone()).collect();
                        if let Some(fid) = self.instantiate_func(n, targs, span) {
                            let (ps, r) = self.func_sig(fid);
                            return Expr::new(ExprKind::FuncRef(fid), Ty::Func(ps, Box::new(r)));
                        }
                    }
                }
                self.err_help(span, format!("cannot use generic function `{n}` as a value without type arguments"), format!("wrap it: `(a, b) => {n}(a, b)`"));
                return Expr::new(ExprKind::Zero, Ty::Never);
            }
            if let Some(fid) = self.instantiate_func(n, vec![], span) {
                let (ps, r) = self.func_sig(fid);
                return Expr::new(ExprKind::FuncRef(fid), Ty::Func(ps, Box::new(r)));
            }
        }
        if STD_MODULES.contains(&n) {
            self.err_help(span, format!("module `{n}` cannot be used as a value"), format!("call one of its functions, e.g. `{n}.something(...)`"));
            return Expr::new(ExprKind::Zero, Ty::Never);
        }
        let mut cands: Vec<String> = vec![];
        for c in &self.fstack {
            for s in &c.scopes {
                cands.extend(s.vars.keys().cloned());
            }
        }
        cands.extend(self.globals_by_name.keys().cloned());
        cands.extend(self.funcs.keys().cloned());
        cands.extend(["print", "len", "error", "panic", "sync", "assert"].iter().map(|s| s.to_string()));
        let h = did_you_mean(n, cands.iter().map(|s| s.as_str()));
        let d = Diagnostic::error(span, format!("cannot find `{n}` in this scope"));
        self.diags.push(match h {
            Some(h) => d.with_help(h),
            None => d,
        });
        Expr::new(ExprKind::Zero, Ty::Never)
    }

    pub(crate) fn struct_lit(&mut self, name: &str, targs: &[TypeExpr], fields: &[(String, ast::Expr, Span)], span: Span, expected: Option<&Ty>) -> Expr {
        let Some(decl) = self.struct_decls.get(name).cloned() else {
            let h = did_you_mean(name, self.struct_decls.keys().map(|s| s.as_str()));
            let d = Diagnostic::error(span, format!("unknown struct `{name}`"));
            self.diags.push(match h {
                Some(h) => d.with_help(h),
                None => d,
            });
            return Expr::new(ExprKind::Zero, Ty::Never);
        };
        let tenv = self.tenv();
        let sid = if !decl.tparams.is_empty() && targs.is_empty() {
            // infer type arguments from the expected type or the field values
            if let Some(Ty::Struct(s)) = expected {
                if self.struct_decl_of(*s).is_some_and(|(n, _)| n == name) {
                    Some(*s)
                } else {
                    None
                }
            } else {
                let tps: Vec<String> = decl.tparams.iter().map(|t| t.0.clone()).collect();
                let mut binds = HashMap::new();
                for (fname, fe, _) in fields {
                    if let Some(fd) = decl.fields.iter().find(|f| &f.name == fname) {
                        if Self::mentions(&fd.ty, &tps) {
                            let probe = self.expr(fe, None);
                            self.unify(&fd.ty, &probe.ty, &tps, &mut binds);
                        }
                    }
                }
                if tps.iter().all(|t| binds.contains_key(t)) {
                    let args = tps.iter().map(|t| binds[t].clone()).collect();
                    self.get_struct(name, args, span)
                } else {
                    self.err_help(span, format!("cannot infer type arguments for `{name}`"), format!("write them explicitly: `{name}<int> {{ ... }}`"));
                    None
                }
            }
        } else {
            let args: Vec<Ty> = targs.iter().map(|t| self.resolve_type(t, &tenv)).collect();
            self.get_struct(name, args, span)
        };
        let Some(sid) = sid else { return Expr::new(ExprKind::Zero, Ty::Never) };
        let sfields = self.prog.structs[sid].fields.clone();
        let mut vals: Vec<Option<Expr>> = vec![None; sfields.len()];
        for (fname, fe, fsp) in fields {
            match sfields.iter().position(|f| &f.0 == fname) {
                Some(i) => {
                    if vals[i].is_some() {
                        self.err(*fsp, format!("field `{fname}` specified more than once"));
                    }
                    let ft = sfields[i].1.clone();
                    let v = self.expr(fe, Some(&ft));
                    vals[i] = Some(self.coerce(v, &ft, fe.span));
                }
                None => {
                    let h = did_you_mean(fname, sfields.iter().map(|f| f.0.as_str()));
                    let d = Diagnostic::error(*fsp, format!("struct `{name}` has no field `{fname}`"));
                    self.diags.push(match h {
                        Some(h) => d.with_help(h),
                        None => d,
                    });
                }
            }
        }
        let mut out = vec![];
        for (i, v) in vals.into_iter().enumerate() {
            let ft = sfields[i].1.clone();
            out.push(match v {
                Some(v) => v,
                None => match decl.fields[i].default.clone() {
                    Some(d) => {
                        let x = self.expr(&d, Some(&ft));
                        self.coerce(x, &ft, d.span)
                    }
                    None => Expr::new(ExprKind::Zero, ft),
                },
            });
        }
        Expr::new(ExprKind::StructLit(out), Ty::Struct(sid))
    }

    // ------------------------------------------------------------ binary

    pub(crate) fn binary(&mut self, op: BinOp, a: &ast::Expr, b: &ast::Expr, span: Span, expected: Option<&Ty>) -> Expr {
        match op {
            BinOp::And | BinOp::Or => {
                let x = self.cond(a);
                let y = self.cond(b);
                let k = if op == BinOp::And { ExprKind::LogicAnd(Box::new(x), Box::new(y)) } else { ExprKind::LogicOr(Box::new(x), Box::new(y)) };
                return Expr::new(k, Ty::Bool);
            }
            BinOp::Coalesce => {
                let x = self.expr(a, None);
                return match x.ty.clone() {
                    Ty::Optional(inner) => {
                        let y = self.expr(b, Some(&inner));
                        let y = self.coerce(y, &inner, b.span);
                        Expr::new(ExprKind::Coalesce(Box::new(x), Box::new(y)), *inner)
                    }
                    Ty::Never => x,
                    t => {
                        let ts = self.tys(&t);
                        self.err_help(a.span, format!("`??` expects an optional value on the left, found `{ts}`"), "declare the value as optional, e.g. `string?`");
                        self.expr(b, None)
                    }
                };
            }
            _ => {}
        }
        // nil comparisons
        if matches!(op, BinOp::Eq | BinOp::Ne) && (matches!(b.kind, AK::Nil) || matches!(a.kind, AK::Nil)) {
            let other = if matches!(b.kind, AK::Nil) { a } else { b };
            let x = self.expr(other, None);
            let test = match &x.ty {
                Ty::Optional(_) => Expr::new(ExprKind::IsSome(Box::new(x)), Ty::Bool),
                Ty::Error | Ty::Chan(_) | Ty::Map(..) | Ty::Tensor | Ty::Func(..) | Ty::Future(_) => {
                    let isnull = Expr::new(ExprKind::IsNull(Box::new(x)), Ty::Bool);
                    Expr::new(ExprKind::Unary(UnaryOp::Not, Box::new(isnull)), Ty::Bool)
                }
                Ty::Nil | Ty::Never => Expr::new(ExprKind::Bool(false), Ty::Bool),
                t => {
                    let ts = self.tys(t);
                    self.err_help(span, format!("a value of type `{ts}` can never be nil"), "only optionals (`T?`), errors and handles can be compared with nil");
                    Expr::new(ExprKind::Bool(false), Ty::Bool)
                }
            };
            return if op == BinOp::Ne { test } else { Expr::new(ExprKind::Unary(UnaryOp::Not, Box::new(test)), Ty::Bool) };
        }
        let arith_expect = match op {
            BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Rem | BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor => expected.filter(|t| t.is_numeric()),
            _ => None,
        };
        let (x, y) = if lit_like(a) && !lit_like(b) {
            let y = self.expr(b, arith_expect);
            let hint = if y.ty == Ty::Tensor { Some(Ty::F64) } else { Some(y.ty.clone()) };
            let x = self.expr(a, hint.as_ref().filter(|t| t.is_numeric()));
            (x, y)
        } else {
            let x = self.expr(a, arith_expect);
            let hint = if x.ty == Ty::Tensor { Some(Ty::F64) } else { Some(x.ty.clone()) };
            let y = self.expr(b, hint.as_ref().filter(|t| t.is_numeric() || **t == Ty::Str));
            (x, y)
        };
        self.binary_typed(op, x, y, span, b.span)
    }

    pub(crate) fn binary_typed(&mut self, op: BinOp, x: Expr, y: Expr, span: Span, rspan: Span) -> Expr {
        if x.ty == Ty::Never || y.ty == Ty::Never {
            return Expr::new(ExprKind::Zero, Ty::Never);
        }
        // tensors
        if x.ty == Ty::Tensor || y.ty == Ty::Tensor {
            let name = match op {
                BinOp::Add => "add",
                BinOp::Sub => "sub",
                BinOp::Mul => "mul",
                BinOp::Div => "div",
                BinOp::MatMul => "matmul",
                _ => {
                    self.err(span, format!("operator `{}` is not defined for tensors", op.as_str()));
                    return Expr::new(ExprKind::Zero, Ty::Never);
                }
            };
            if x.ty == Ty::Tensor && y.ty == Ty::Tensor {
                let b = if name == "matmul" { "matmul" } else { Box::leak(format!("binop:{name}").into_boxed_str()) };
                return builtin(Builtin::Tensor(b), vec![x, y], Ty::Tensor);
            }
            if name == "matmul" {
                self.err(span, "`@` needs tensors on both sides");
                return Expr::new(ExprKind::Zero, Ty::Never);
            }
            let (t, s, rev) = if x.ty == Ty::Tensor { (x, y, false) } else { (y, x, true) };
            let s = if s.ty.is_numeric() {
                if s.ty == Ty::F64 {
                    s
                } else {
                    Expr::new(ExprKind::Cast(Box::new(s)), Ty::F64)
                }
            } else {
                let ts = self.tys(&s.ty);
                self.err(span, format!("cannot combine a tensor with `{ts}`"));
                return Expr::new(ExprKind::Zero, Ty::Never);
            };
            let b: &'static str = Box::leak(format!("{}:{name}", if rev { "rscalar" } else { "scalar" }).into_boxed_str());
            return builtin(Builtin::Tensor(b), vec![t, s], Ty::Tensor);
        }
        if op == BinOp::MatMul {
            self.err_help(span, "`@` (matrix multiplication) is only defined for tensors", "create tensors with `tensor.from(...)` or `tensor.random(...)`");
            return Expr::new(ExprKind::Zero, Ty::Never);
        }
        let y = if x.ty != y.ty && (matches!(y.kind, ExprKind::Int(_) | ExprKind::Float(_))) && x.ty.is_numeric() { self.coerce(y, &x.ty.clone(), rspan) } else { y };
        let x = if x.ty != y.ty && (matches!(x.kind, ExprKind::Int(_) | ExprKind::Float(_))) && y.ty.is_numeric() { self.coerce(x, &y.ty.clone(), span) } else { x };
        let (tx, ty_) = (x.ty.clone(), y.ty.clone());
        let mismatch = |this: &mut Checker| {
            let (a, b) = (this.tys(&tx), this.tys(&ty_));
            let help = if tx.is_numeric() && ty_.is_numeric() {
                format!("convert one side explicitly, e.g. `{a}(...)` or `{b}(...)`")
            } else if tx == Ty::Str || ty_ == Ty::Str {
                "use a template literal to build strings: `${a}${b}`".to_string()
            } else {
                "both operands must have the same type".to_string()
            };
            this.err_help(span, format!("operator `{}` cannot be applied to `{a}` and `{b}`", op.as_str()), help);
            Expr::new(ExprKind::Zero, Ty::Never)
        };
        match op {
            BinOp::Add if tx == Ty::Str && ty_ == Ty::Str => builtin(Builtin::StrConcat, vec![x, y], Ty::Str),
            BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Rem => {
                if tx != ty_ || !tx.is_numeric() {
                    return mismatch(self);
                }
                if op == BinOp::Rem && tx.is_float() {
                    // allowed: fmod
                }
                let aop = match op {
                    BinOp::Add => ArithOp::Add,
                    BinOp::Sub => ArithOp::Sub,
                    BinOp::Mul => ArithOp::Mul,
                    BinOp::Div => ArithOp::Div,
                    _ => ArithOp::Rem,
                };
                Expr::new(ExprKind::Arith(aop, Box::new(x), Box::new(y)), tx)
            }
            BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor | BinOp::Shl | BinOp::Shr => {
                if !tx.is_int() || !(ty_.is_int()) || (tx != ty_ && !matches!(op, BinOp::Shl | BinOp::Shr)) {
                    return mismatch(self);
                }
                let y = if tx != ty_ { Expr::new(ExprKind::Cast(Box::new(y)), tx.clone()) } else { y };
                let aop = match op {
                    BinOp::BitAnd => ArithOp::And,
                    BinOp::BitOr => ArithOp::Or,
                    BinOp::BitXor => ArithOp::Xor,
                    BinOp::Shl => ArithOp::Shl,
                    _ => ArithOp::Shr,
                };
                Expr::new(ExprKind::Arith(aop, Box::new(x), Box::new(y)), tx)
            }
            BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                if tx != ty_ {
                    return mismatch(self);
                }
                let cop = match op {
                    BinOp::Eq => CmpOp::Eq,
                    BinOp::Ne => CmpOp::Ne,
                    BinOp::Lt => CmpOp::Lt,
                    BinOp::Le => CmpOp::Le,
                    BinOp::Gt => CmpOp::Gt,
                    _ => CmpOp::Ge,
                };
                let ordered = matches!(cop, CmpOp::Lt | CmpOp::Le | CmpOp::Gt | CmpOp::Ge);
                let ok = match &tx {
                    Ty::Int(_) | Ty::F32 | Ty::F64 | Ty::Str => true,
                    Ty::Bool | Ty::Enum(_) => !ordered,
                    _ => false,
                };
                if !ok {
                    let ts = self.tys(&tx);
                    self.err(span, format!("values of type `{ts}` cannot be compared with `{}`", op.as_str()));
                    return Expr::new(ExprKind::Bool(false), Ty::Bool);
                }
                Expr::new(ExprKind::Cmp(cop, Box::new(x), Box::new(y)), Ty::Bool)
            }
            _ => mismatch(self),
        }
    }
}

pub(super) fn contains_never(t: &Ty) -> bool {
    match t {
        Ty::Never => true,
        Ty::Array(t) | Ty::Optional(t) | Ty::Chan(t) | Ty::Future(t) => contains_never(t),
        Ty::Map(k, v) => contains_never(k) || contains_never(v),
        Ty::Tuple(ts) => ts.iter().any(contains_never),
        _ => false,
    }
}

fn coercible(from: &Ty, to: &Ty) -> bool {
    matches!((from, to), (Ty::Struct(_), Ty::Iface(_)))
}

impl Checker {
    pub(crate) fn place_ty(&self, p: &Place) -> Ty {
        match p {
            Place::Local(l) => self.fstack.last().unwrap().locals[*l].ty.clone(),
            Place::Global(g) => self.prog.globals[*g].ty.clone(),
            Place::Field(inner, i) => match self.place_ty(inner) {
                Ty::Struct(s) => self.prog.structs[s].fields[*i].1.clone(),
                _ => Ty::Never,
            },
            Place::Index(a, _) => match &a.ty {
                Ty::Array(t) => (**t).clone(),
                _ => Ty::Never,
            },
            Place::MapEntry(m, _) => match &m.ty {
                Ty::Map(_, v) => (**v).clone(),
                _ => Ty::Never,
            },
            Place::Deref(e) => e.ty.clone(),
        }
    }

    pub(crate) fn place_read(&self, p: &Place) -> Expr {
        let ty = self.place_ty(p);
        match p {
            Place::Local(l) => local(*l, ty),
            Place::Global(g) => Expr::new(ExprKind::Global(*g), ty),
            Place::Field(inner, i) => Expr::new(ExprKind::Field(Box::new(self.place_read(inner)), *i), ty),
            Place::Index(a, i) => Expr::new(ExprKind::Index(a.clone(), i.clone()), ty),
            Place::MapEntry(m, k) => builtin(Builtin::MapGet, vec![(**m).clone(), (**k).clone()], ty),
            Place::Deref(e) => (**e).clone(),
        }
    }
}

#[path = "check_call.rs"]
mod call;
