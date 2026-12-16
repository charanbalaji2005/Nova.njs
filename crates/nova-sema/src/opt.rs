//! NovaJS-level HIR optimisation passes.
//!
//! `promote_globals`: top-level variables are globals so functions can see
//! them. Globals referenced only by top-level code (the entry function) are
//! rewritten into locals of the entry function, which lets LLVM keep them in
//! registers (mem2reg) instead of reloading memory on every loop iteration.
//! Semantics are preserved: promoted locals are zero-initialised first, as
//! globals are.

use crate::hir::*;
use std::collections::{HashMap, HashSet};

fn visit_expr(e: &mut Expr, f: &mut dyn FnMut(&mut ExprKind)) {
    f(&mut e.kind);
    match &mut e.kind {
        ExprKind::MakeClosure { .. }
        | ExprKind::Int(_)
        | ExprKind::Float(_)
        | ExprKind::Bool(_)
        | ExprKind::Str(_)
        | ExprKind::Zero
        | ExprKind::Local(_)
        | ExprKind::Global(_)
        | ExprKind::FuncRef(_)
        | ExprKind::EnumVal(_) => {}
        ExprKind::Call(c, args) => {
            match c {
                Callee::Indirect(x) | Callee::Dynamic(x, _) => visit_expr(x, f),
                _ => {}
            }
            args.iter_mut().for_each(|a| visit_expr(a, f));
        }
        ExprKind::MethodCall(_, p, args) => {
            visit_place(p, f);
            args.iter_mut().for_each(|a| visit_expr(a, f));
        }
        ExprKind::Unary(_, x)
        | ExprKind::Field(x, _)
        | ExprKind::TupleGet(x, _)
        | ExprKind::Cast(x)
        | ExprKind::Some(x)
        | ExprKind::IsSome(x)
        | ExprKind::Unwrap(x)
        | ExprKind::IsNull(x)
        | ExprKind::ToIface(x, _) => visit_expr(x, f),
        ExprKind::Arith(_, a, b) | ExprKind::Cmp(_, a, b) | ExprKind::LogicAnd(a, b) | ExprKind::LogicOr(a, b) | ExprKind::Index(a, b) | ExprKind::Coalesce(a, b) => {
            visit_expr(a, f);
            visit_expr(b, f);
        }
        ExprKind::If(c, a, b) => {
            visit_expr(c, f);
            visit_expr(a, f);
            visit_expr(b, f);
        }
        ExprKind::Seq(ss, r) => {
            ss.iter_mut().for_each(|s| visit_stmt(s, f));
            visit_expr(r, f);
        }
        ExprKind::StructLit(xs) | ExprKind::TupleLit(xs) | ExprKind::ArrayLit(xs) => xs.iter_mut().for_each(|x| visit_expr(x, f)),
        ExprKind::ChanNew(c) => {
            if let Some(c) = c {
                visit_expr(c, f)
            }
        }
        ExprKind::Accelerate { body, .. } => visit_expr(body, f),
    }
}

/// Places are reported to `f` as a pseudo-expression: Global(g)/Local(l).
fn visit_place(p: &mut Place, f: &mut dyn FnMut(&mut ExprKind)) {
    match p {
        Place::Global(g) => {
            let mut k = ExprKind::Global(*g);
            f(&mut k);
            if let ExprKind::Local(l) = k {
                *p = Place::Local(l);
            }
        }
        Place::Local(_) => {}
        Place::Field(inner, _) => visit_place(inner, f),
        Place::Index(a, i) | Place::MapEntry(a, i) => {
            visit_expr(a, f);
            visit_expr(i, f);
        }
        Place::Deref(e) => visit_expr(e, f),
    }
}

fn visit_stmt(s: &mut Stmt, f: &mut dyn FnMut(&mut ExprKind)) {
    match s {
        Stmt::Let(_, e) | Stmt::Expr(e) | Stmt::Defer(e) | Stmt::Spawn(e) => visit_expr(e, f),
        Stmt::Assign(p, e) => {
            visit_expr(e, f);
            visit_place(p, f);
        }
        Stmt::If(c, a, b) => {
            visit_expr(c, f);
            visit_block(a, f);
            if let Some(b) = b {
                visit_block(b, f);
            }
        }
        Stmt::Loop { cond, body, post } => {
            if let Some(c) = cond {
                visit_expr(c, f);
            }
            visit_block(body, f);
            if let Some(p) = post {
                visit_block(p, f);
            }
        }
        Stmt::ChanLoop { chan, body, .. } => {
            visit_expr(chan, f);
            visit_block(body, f);
        }
        Stmt::Return(e) => {
            if let Some(e) = e {
                visit_expr(e, f)
            }
        }
        Stmt::Group(b) | Stmt::Block(b) => visit_block(b, f),
        Stmt::Using { close, body } => {
            visit_expr(close, f);
            visit_block(body, f);
        }
        Stmt::Break | Stmt::Continue | Stmt::Loc(_) => {}
    }
}

fn visit_block(b: &mut Block, f: &mut dyn FnMut(&mut ExprKind)) {
    b.stmts.iter_mut().for_each(|s| visit_stmt(s, f));
}

pub fn promote_globals(p: &mut Program) -> usize {
    let entry = p.entry;
    let mut used_elsewhere: HashSet<GlobalId> = HashSet::new();
    for (i, f) in p.funcs.iter_mut().enumerate() {
        if i == entry {
            continue;
        }
        visit_block(&mut f.body, &mut |k| {
            if let ExprKind::Global(g) = k {
                used_elsewhere.insert(*g);
            }
        });
    }
    let mut map: HashMap<GlobalId, LocalId> = HashMap::new();
    let ef = &mut p.funcs[entry];
    for (g, gl) in p.globals.iter().enumerate() {
        if used_elsewhere.contains(&g) || gl.ty == Ty::Never {
            continue;
        }
        ef.locals.push(LocalDecl { name: gl.name.clone(), ty: gl.ty.clone(), boxed: false, by_ref: false });
        map.insert(g, ef.locals.len() - 1);
    }
    if map.is_empty() {
        return 0;
    }
    visit_block(&mut ef.body, &mut |k| {
        if let ExprKind::Global(g) = k {
            if let Some(l) = map.get(g) {
                *k = ExprKind::Local(*l);
            }
        }
    });
    let mut inits: Vec<Stmt> = map.values().map(|l| Stmt::Let(*l, Expr::new(ExprKind::Zero, ef.locals[*l].ty.clone()))).collect();
    inits.sort_by_key(|s| if let Stmt::Let(l, _) = s { *l } else { 0 });
    inits.append(&mut ef.body.stmts);
    ef.body.stmts = inits;
    map.len()
}

/// True if executing `b` may call a function or the runtime (and therefore
/// reach an allocation safepoint). Loops whose bodies make no calls do not
/// need a safepoint poll on their back-edge.
pub fn block_has_call(b: &Block) -> bool {
    let mut b = b.clone();
    let mut found = false;
    visit_block(&mut b, &mut |k| {
        if matches!(
            k,
            ExprKind::Call(..) | ExprKind::MethodCall(..) | ExprKind::MakeClosure { .. } | ExprKind::ArrayLit(_) | ExprKind::ToIface(..) | ExprKind::ChanNew(_) | ExprKind::Zero
        ) {
            found = true;
        }
    });
    found
}

/// Features unavailable on the wasm32 (JavaScript host) target: threads,
/// blocking, files, sockets, tensors. Returns (statement span, feature).
pub fn wasm_violations(p: &Program) -> Vec<(nova_syntax::Span, String)> {
    let mut out = vec![];
    for f in &p.funcs {
        let mut loc = f.span;
        let mut b = f.body.clone();
        walk_with_loc(&mut b, &mut loc, &mut out);
    }
    out.sort_by_key(|(s, _)| (s.file, s.start));
    out.dedup_by(|a, b| a.0 == b.0);
    out
}

fn walk_with_loc(b: &mut Block, loc: &mut nova_syntax::Span, out: &mut Vec<(nova_syntax::Span, String)>) {
    for s in b.stmts.iter_mut() {
        if let Stmt::Loc(sp) = s {
            *loc = *sp;
            continue;
        }
        let here = *loc;
        let mut bad: Option<String> = match s {
            Stmt::Spawn(_) => Some("`spawn` (no threads in browser WebAssembly)".into()),
            Stmt::Group(_) => Some("`group` (no threads in browser WebAssembly)".into()),
            Stmt::ChanLoop { .. } => Some("channels".into()),
            _ => None,
        };
        let shallow_copy = shallow(s);
        let mut inner: Vec<&mut Block> = vec![];
        match s {
            Stmt::If(_, a, b2) => {
                inner.push(a);
                if let Some(b2) = b2 {
                    inner.push(b2);
                }
            }
            Stmt::Loop { body, post, .. } => {
                inner.push(body);
                if let Some(p) = post {
                    inner.push(p);
                }
            }
            Stmt::ChanLoop { body, .. } | Stmt::Group(body) | Stmt::Block(body) | Stmt::Using { body, .. } => inner.push(body),
            _ => {}
        }
        if bad.is_none() {
            let mut probe = Block { stmts: vec![shallow_copy] };
            visit_block(&mut probe, &mut |k| {
                if bad.is_some() {
                    return;
                }
                bad = match k {
                    ExprKind::ChanNew(_) => Some("channels".into()),
                    ExprKind::Call(Callee::Builtin(b), _) => match b {
                        Builtin::ChanSend | Builtin::ChanRecv | Builtin::ChanClose | Builtin::ChanLen => Some("channels".into()),
                        Builtin::FutureSpawn | Builtin::FutureAwait => Some("`async`/`await` tasks".into()),
                        Builtin::Sync => Some("`sync()`".into()),
                        Builtin::TimeSleep => Some("`time.sleep` (blocking is not allowed in the browser)".into()),
                        Builtin::FsRead | Builtin::FsWrite | Builtin::FsExists | Builtin::File(_) => Some("the `fs` module (no file system in browser WebAssembly)".into()),
                        Builtin::Http(_) => Some("the `http` module (use JavaScript fetch through an imported function)".into()),
                        Builtin::Tensor(t) if *t != "gpu_available" => Some("tensors (not yet available on wasm32)".into()),
                        _ => None,
                    },
                    _ => None,
                };
            });
        }
        if let Some(what) = bad {
            out.push((here, what));
        }
        for b in inner {
            walk_with_loc(b, loc, out);
        }
    }
}

/// statement without nested blocks (nested statements are walked separately)
fn shallow(s: &Stmt) -> Stmt {
    match s {
        Stmt::If(c, _, _) => Stmt::Expr(c.clone()),
        Stmt::Loop { cond: Some(c), .. } => Stmt::Expr(c.clone()),
        Stmt::Loop { .. } | Stmt::Group(_) | Stmt::Block(_) | Stmt::Loc(_) | Stmt::Break | Stmt::Continue => Stmt::Block(Block { stmts: vec![] }),
        Stmt::ChanLoop { chan, .. } => Stmt::Expr(chan.clone()),
        Stmt::Using { close, .. } => Stmt::Expr(close.clone()),
        other => other.clone(),
    }
}
