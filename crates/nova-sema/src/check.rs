//! Name resolution, type inference/checking and lowering AST → HIR.

use crate::hir::*;
use nova_syntax::ast::{self, BinOp, Body, ExprKind as AK, StmtKind as SK, TypeExpr};
use nova_syntax::{Diagnostic, Span};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, Debug)]
pub(crate) enum Binding {
    Local(LocalId),
    Global(GlobalId),
}

pub(crate) struct Scope {
    vars: HashMap<String, Binding>,
}

pub(crate) struct FnCtx {
    locals: Vec<LocalDecl>,
    consts: HashSet<LocalId>,
    scopes: Vec<Scope>,
    /// None = infer from first return (lambdas)
    ret: Option<Ty>,
    /// (inner capture local, local in parent ctx)
    captures: Vec<(LocalId, LocalId)>,
    capture_of: HashMap<LocalId, LocalId>,
    #[allow(dead_code)]
    is_closure: bool,
    is_entry: bool,
    loop_depth: u32,
    impure: Option<String>,
    callees: Vec<FuncId>,
    has_defer: bool,
    accel: Vec<u32>,
}

impl FnCtx {
    fn new(ret: Option<Ty>, is_closure: bool) -> FnCtx {
        FnCtx {
            locals: vec![],
            consts: HashSet::new(),
            scopes: vec![Scope { vars: HashMap::new() }],
            ret,
            captures: vec![],
            capture_of: HashMap::new(),
            is_closure,
            is_entry: false,
            loop_depth: 0,
            impure: None,
            callees: vec![],
            has_defer: false,
            accel: vec![],
        }
    }
    fn add_local(&mut self, name: &str, ty: Ty) -> LocalId {
        self.locals.push(LocalDecl { name: name.to_string(), ty, boxed: false, by_ref: false });
        self.locals.len() - 1
    }
    fn mark_impure(&mut self, why: impl Into<String>) {
        if self.impure.is_none() {
            self.impure = Some(why.into());
        }
    }
}

struct GenericFunc {
    decl: ast::FuncDecl,
}

struct MethodDecl {
    decl: ast::FuncDecl,
    /// type params introduced by the receiver type (e.g. `Box<T>`)
    recv_tparams: Vec<String>,
}

struct Pending {
    fid: FuncId,
    decl: ast::FuncDecl,
    tenv: HashMap<String, Ty>,
    recv: Option<Ty>,
}

pub struct Checker {
    pub diags: Vec<Diagnostic>,
    prog: Program,
    struct_decls: HashMap<String, ast::StructDecl>,
    struct_inst: HashMap<(String, Vec<Ty>), StructId>,
    anon_structs: HashMap<Vec<(String, Ty)>, StructId>,
    enum_by_name: HashMap<String, EnumId>,
    iface_by_name: HashMap<String, IfaceId>,
    funcs: HashMap<String, GenericFunc>,
    func_inst: HashMap<(String, Vec<Ty>), FuncId>,
    methods: HashMap<String, HashMap<String, MethodDecl>>,
    method_inst: HashMap<(StructId, String), FuncId>,
    async_funcs: HashSet<String>,
    globals_by_name: HashMap<String, GlobalId>,
    const_globals: HashSet<GlobalId>,
    pending: Vec<Pending>,
    fstack: Vec<FnCtx>,
    func_info: Vec<(Option<String>, Vec<FuncId>)>,
    par_sites: Vec<(FuncId, Span, bool)>,
    vtable_ids: HashMap<(StructId, IfaceId), usize>,
    cur_tenv: Vec<HashMap<String, Ty>>,
    lambda_count: usize,
}

pub const STD_MODULES: &[&str] = &["math", "tensor", "fs", "time", "json", "http", "random", "os", "gpu", "strings", "sync", "io", "runtime", "device"];

fn did_you_mean<'a>(name: &str, cands: impl Iterator<Item = &'a str>) -> Option<String> {
    fn lev(a: &str, b: &str) -> usize {
        let a: Vec<char> = a.chars().collect();
        let b: Vec<char> = b.chars().collect();
        let mut prev: Vec<usize> = (0..=b.len()).collect();
        for i in 1..=a.len() {
            let mut cur = vec![i; b.len() + 1];
            for j in 1..=b.len() {
                cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + usize::from(a[i - 1] != b[j - 1]));
            }
            prev = cur;
        }
        prev[b.len()]
    }
    let mut best: Option<(usize, &str)> = None;
    for c in cands {
        let d = lev(name, c);
        if d <= 2.max(name.len() / 3) && best.is_none_or(|(bd, _)| d < bd) {
            best = Some((d, c));
        }
    }
    best.map(|(_, c)| format!("did you mean `{c}`?"))
}

impl Default for Checker {
    fn default() -> Self {
        Self::new()
    }
}

impl Checker {
    pub fn new() -> Checker {
        Checker {
            diags: vec![],
            prog: Program::default(),
            struct_decls: HashMap::new(),
            struct_inst: HashMap::new(),
            anon_structs: HashMap::new(),
            enum_by_name: HashMap::new(),
            iface_by_name: HashMap::new(),
            funcs: HashMap::new(),
            func_inst: HashMap::new(),
            methods: HashMap::new(),
            method_inst: HashMap::new(),
            async_funcs: HashSet::new(),
            globals_by_name: HashMap::new(),
            const_globals: HashSet::new(),
            pending: vec![],
            fstack: vec![],
            func_info: vec![],
            par_sites: vec![],
            vtable_ids: HashMap::new(),
            cur_tenv: vec![],
            lambda_count: 0,
        }
    }

    fn err(&mut self, span: Span, msg: impl Into<String>) {
        self.diags.push(Diagnostic::error(span, msg));
    }
    fn err_help(&mut self, span: Span, msg: impl Into<String>, help: impl Into<String>) {
        self.diags.push(Diagnostic::error(span, msg).with_help(help));
    }
    fn tys(&self, t: &Ty) -> String {
        TyDisplay(t, &self.prog).to_string()
    }
    fn ctx(&mut self) -> &mut FnCtx {
        self.fstack.last_mut().unwrap()
    }

    fn new_func_slot(&mut self, name: String) -> FuncId {
        self.prog.funcs.push(Func {
            name,
            params: vec![],
            ret: Ty::Void,
            locals: vec![],
            body: Block { stmts: vec![] },
            captures: vec![],
            is_closure: false,
            is_method: false,
            pure_: false,
            has_defer: false,
            exported: false,
            span: Span::default(),
        });
        self.func_info.push((Some("not yet checked".into()), vec![]));
        self.prog.funcs.len() - 1
    }

    // =================================================================== entry

    pub fn check_module(mut self, m: &ast::Module) -> (Program, Vec<Diagnostic>) {
        // ---- collect declarations
        for it in &m.items {
            match it {
                ast::Item::Struct(s) => {
                    if self.struct_decls.contains_key(&s.name) {
                        self.err(s.span, format!("struct `{}` is declared more than once", s.name));
                    }
                    self.struct_decls.insert(s.name.clone(), s.clone());
                }
                ast::Item::Enum(e) => {
                    let id = self.prog.enums.len();
                    self.prog.enums.push(EnumDef { name: e.name.clone(), variants: e.variants.iter().map(|v| v.0.clone()).collect() });
                    self.enum_by_name.insert(e.name.clone(), id);
                }
                ast::Item::Interface(i) => {
                    let id = self.prog.ifaces.len();
                    self.prog.ifaces.push(IfaceDef { name: i.name.clone(), methods: vec![] });
                    self.iface_by_name.insert(i.name.clone(), id);
                }
                ast::Item::Func(f) => {
                    if let Some(r) = &f.receiver {
                        let (base, tps) = match &r.ty {
                            Some(TypeExpr::Named { name, args, .. }) => (
                                name.clone(),
                                args.iter()
                                    .filter_map(|a| match a {
                                        TypeExpr::Named { name, args, .. } if args.is_empty() => Some(name.clone()),
                                        _ => None,
                                    })
                                    .collect(),
                            ),
                            _ => {
                                self.err(r.span, "method receiver must be a struct type, e.g. `(u: User)`");
                                continue;
                            }
                        };
                        if self.methods.get(&base).is_some_and(|t| t.contains_key(&f.name)) {
                            self.err(f.name_span, format!("method `{}` is declared more than once on `{base}`", f.name));
                        }
                        self.methods.entry(base.clone()).or_default().insert(f.name.clone(), MethodDecl { decl: f.clone(), recv_tparams: tps });
                    } else {
                        if self.funcs.contains_key(&f.name) {
                            self.err(f.name_span, format!("function `{}` is declared more than once", f.name));
                        }
                        if f.is_async {
                            self.async_funcs.insert(f.name.clone());
                        }
                        self.funcs.insert(f.name.clone(), GenericFunc { decl: f.clone() });
                    }
                }
                ast::Item::Import(path, _, span) => {
                    let p = path.trim_start_matches("std/").trim_start_matches("std.");
                    if !path.ends_with(".njs") && !STD_MODULES.contains(&p) {
                        let h = did_you_mean(p, STD_MODULES.iter().copied()).unwrap_or_else(|| format!("available modules: {}", STD_MODULES.join(", ")));
                        let h = if p.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') && !h.starts_with("did you mean") {
                            format!("{h}\n  if `{path}` is a package: `nova add {path}` then `nova install`")
                        } else {
                            h
                        };
                        self.err_help(*span, format!("unknown module or package `{path}`"), h);
                    }
                }
                ast::Item::Stmt(_) => {}
            }
        }
        // ---- interfaces
        let iface_decls: Vec<ast::InterfaceDecl> = m
            .items
            .iter()
            .filter_map(|i| match i {
                ast::Item::Interface(d) => Some(d.clone()),
                _ => None,
            })
            .collect();
        let empty = HashMap::new();
        for d in &iface_decls {
            let mut methods = vec![];
            for meth in &d.methods {
                let ps = meth.params.iter().map(|p| p.ty.as_ref().map(|t| self.resolve_type(t, &empty)).unwrap_or(Ty::Never)).collect();
                let r = meth.ret.as_ref().map(|t| self.resolve_type(t, &empty)).unwrap_or(Ty::Void);
                methods.push((meth.name.clone(), ps, r));
            }
            let id = self.iface_by_name[&d.name];
            self.prog.ifaces[id].methods = methods;
        }
        for d in &iface_decls {
            let id = self.iface_by_name[&d.name];
            for e in &d.embeds {
                match self.iface_by_name.get(e).copied() {
                    Some(eid) => {
                        let ms = self.prog.ifaces[eid].methods.clone();
                        self.prog.ifaces[id].methods.extend(ms);
                    }
                    None => self.err(d.span, format!("unknown interface `{e}` embedded in `{}`", d.name)),
                }
            }
        }
        // ---- entry function: top-level statements
        let entry = self.new_func_slot("__nova_main".into());
        self.prog.entry = entry;
        let mut ctx = FnCtx::new(Some(Ty::Void), false);
        ctx.is_entry = true;
        self.fstack.push(ctx);
        // pre-declare globals so functions can reference them regardless of order
        for it in &m.items {
            if let ast::Item::Stmt(ast::Stmt { kind: SK::Let { names, ty, init, is_const }, .. }) = it {
                for (n, _) in names {
                    let gid = self.prog.globals.len();
                    // type is filled in when the statement is checked
                    let t = match (ty, init) {
                        (Some(t), _) => self.resolve_type(t, &HashMap::new()),
                        _ => Ty::Never,
                    };
                    self.prog.globals.push(Global { name: n.clone(), ty: t });
                    self.globals_by_name.insert(n.clone(), gid);
                    if *is_const {
                        self.const_globals.insert(gid);
                    }
                }
            }
        }
        // infer global types eagerly for simple initialisers so that functions
        // checked later see them: we check the top-level code first.
        let mut stmts = vec![];
        for it in &m.items {
            if let ast::Item::Stmt(s) = it {
                self.stmt(s, &mut stmts);
            }
        }
        // call user `main` if present
        if let Some(gf) = self.funcs.get("main") {
            let d = gf.decl.clone();
            if !d.params.is_empty() || !d.tparams.is_empty() {
                self.err(d.name_span, "`main` must not take parameters");
            } else if let Some(fid) = self.instantiate_func("main", vec![], d.name_span) {
                self.ctx().callees.push(fid);
                stmts.push(Stmt::Expr(Expr::new(ExprKind::Call(Callee::Direct(fid), vec![]), Ty::Void)));
            }
        }
        // make sure every non-generic function is checked even if unused
        let names: Vec<String> = self.funcs.iter().filter(|(_, g)| g.decl.tparams.is_empty()).map(|(n, _)| n.clone()).collect();
        let mut names = names;
        names.sort();
        for n in names {
            let sp = self.funcs[&n].decl.name_span;
            self.instantiate_func(&n, vec![], sp);
        }
        // non-generic methods
        let mut mnames: Vec<(String, String)> = vec![];
        for (s, tbl) in &self.methods {
            for (mname, md) in tbl {
                if md.recv_tparams.is_empty() && self.struct_decls.get(s).is_some_and(|d| d.tparams.is_empty()) {
                    mnames.push((s.clone(), mname.clone()));
                }
            }
        }
        mnames.sort();
        for (s, mname) in mnames {
            let sid = self.get_struct(&s, vec![], Span::default());
            if let Some(sid) = sid {
                self.method_func(sid, &mname);
            }
        }
        for s in self.methods.keys() {
            if !self.struct_decls.contains_key(s) {
                let sp = self.methods[s].values().next().map(|m| m.decl.name_span).unwrap_or_default();
                self.diags.push(Diagnostic::error(sp, format!("methods can only be declared on structs; `{s}` is not a struct")));
            }
        }
        let ctx = self.fstack.pop().unwrap();
        self.finish_func(entry, ctx, vec![], Ty::Void, Block { stmts }, false, false);
        // drain pending bodies (may enqueue more)
        while let Some(p) = self.pending.pop() {
            self.check_body(p);
        }
        // ---- purity fixpoint
        let n = self.prog.funcs.len();
        let mut pure: Vec<bool> = self.func_info.iter().map(|(imp, _)| imp.is_none()).collect();
        loop {
            let mut changed = false;
            for i in 0..n {
                if pure[i] && self.func_info[i].1.iter().any(|c| !pure[*c]) {
                    pure[i] = false;
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        for (i, f) in self.prog.funcs.iter_mut().enumerate() {
            f.pure_ = pure[i];
        }
        for (fid, span, explicit) in std::mem::take(&mut self.par_sites) {
            if explicit && !pure[fid] {
                let why = self.impurity_reason(fid);
                self.err_help(
                    span,
                    format!("cannot run this closure in parallel: it has side effects ({why})"),
                    "only pure closures can be offloaded; remove the side effect or use `accelerate(cpu)`",
                );
            }
        }
        (self.prog, self.diags)
    }

    fn impurity_reason(&self, fid: FuncId) -> String {
        let mut seen = HashSet::new();
        let mut stack = vec![fid];
        while let Some(f) = stack.pop() {
            if !seen.insert(f) {
                continue;
            }
            if let Some(r) = &self.func_info[f].0 {
                return r.clone();
            }
            stack.extend(self.func_info[f].1.iter().copied());
        }
        "unknown".into()
    }

    fn finish_func(&mut self, fid: FuncId, ctx: FnCtx, params: Vec<LocalId>, ret: Ty, body: Block, is_method: bool, is_closure: bool) {
        let f = &mut self.prog.funcs[fid];
        f.params = params;
        f.ret = ret;
        f.locals = ctx.locals;
        f.body = body;
        f.captures = ctx.captures.iter().map(|c| c.0).collect();
        f.is_closure = is_closure;
        f.is_method = is_method;
        f.has_defer = ctx.has_defer;
        self.func_info[fid] = (ctx.impure, ctx.callees);
    }

    // =================================================================== types

    pub fn resolve_type(&mut self, t: &TypeExpr, tenv: &HashMap<String, Ty>) -> Ty {
        match t {
            TypeExpr::Named { name, args, span } => {
                if let Some(t) = tenv.get(name) {
                    return t.clone();
                }
                let prim = match name.as_str() {
                    "int" | "int64" | "i64" => Some(Ty::Int(IntTy::I64)),
                    "int8" | "i8" => Some(Ty::Int(IntTy::I8)),
                    "int16" | "i16" => Some(Ty::Int(IntTy::I16)),
                    "int32" | "i32" => Some(Ty::Int(IntTy::I32)),
                    "uint" | "uint64" | "u64" => Some(Ty::Int(IntTy::U64)),
                    "uint8" | "byte" | "u8" => Some(Ty::Int(IntTy::U8)),
                    "uint16" | "u16" => Some(Ty::Int(IntTy::U16)),
                    "uint32" | "u32" => Some(Ty::Int(IntTy::U32)),
                    "float" | "float64" | "f64" => Some(Ty::F64),
                    "float32" | "f32" => Some(Ty::F32),
                    "bool" => Some(Ty::Bool),
                    "string" => Some(Ty::Str),
                    "void" => Some(Ty::Void),
                    "error" => Some(Ty::Error),
                    "tensor" | "Tensor" => Some(Ty::Tensor),
                    _ => None,
                };
                if let Some(p) = prim {
                    if !args.is_empty() {
                        self.err(*span, format!("type `{name}` does not take type arguments"));
                    }
                    return p;
                }
                let rargs: Vec<Ty> = args.iter().map(|a| self.resolve_type(a, tenv)).collect();
                match name.as_str() {
                    "chan" | "future" | "Future" if rargs.len() == 1 => {
                        let a = rargs.into_iter().next().unwrap();
                        return if name == "chan" { Ty::Chan(Box::new(a)) } else { Ty::Future(Box::new(a)) };
                    }
                    "map" | "Map" if rargs.len() == 2 => {
                        let mut it = rargs.into_iter();
                        let k = it.next().unwrap();
                        if !matches!(k, Ty::Int(_) | Ty::Str | Ty::Bool | Ty::Enum(_)) {
                            let ks = self.tys(&k);
                            self.err(*span, format!("map keys must be integers, strings, bools or enums, not `{ks}`"));
                        }
                        return Ty::Map(Box::new(k), Box::new(it.next().unwrap()));
                    }
                    "Request" => return Ty::Opaque("Request"),
                    "File" => return Ty::Opaque("File"),
                    "Device" => return Ty::Opaque("Device"),
                    "Response" => return Ty::Opaque("Response"),
                    "Server" => return Ty::Opaque("Server"),
                    _ => {}
                }
                if let Some(e) = self.enum_by_name.get(name) {
                    return Ty::Enum(*e);
                }
                if let Some(i) = self.iface_by_name.get(name) {
                    return Ty::Iface(*i);
                }
                if self.struct_decls.contains_key(name) {
                    return self.get_struct(name, rargs, *span).map(Ty::Struct).unwrap_or(Ty::Never);
                }
                let mut cands: Vec<&str> = vec!["int", "float64", "string", "bool", "error", "tensor"];
                cands.extend(self.struct_decls.keys().map(|s| s.as_str()));
                let h = did_you_mean(name, cands.into_iter());
                let d = Diagnostic::error(*span, format!("unknown type `{name}`"));
                self.diags.push(match h {
                    Some(h) => d.with_help(h),
                    None => d,
                });
                Ty::Never
            }
            TypeExpr::Array(t, _) => Ty::Array(Box::new(self.resolve_type(t, tenv))),
            TypeExpr::Tuple(ts, _) => Ty::Tuple(ts.iter().map(|t| self.resolve_type(t, tenv)).collect()),
            TypeExpr::Func(ps, r, _) => {
                Ty::Func(ps.iter().map(|t| self.resolve_type(t, tenv)).collect(), Box::new(r.as_ref().map(|r| self.resolve_type(r, tenv)).unwrap_or(Ty::Void)))
            }
            TypeExpr::Optional(t, _) => {
                let inner = self.resolve_type(t, tenv);
                Ty::Optional(Box::new(inner))
            }
        }
    }

    fn get_struct(&mut self, name: &str, args: Vec<Ty>, span: Span) -> Option<StructId> {
        if let Some(id) = self.struct_inst.get(&(name.to_string(), args.clone())) {
            return Some(*id);
        }
        let decl = self.struct_decls.get(name)?.clone();
        if decl.tparams.len() != args.len() {
            self.err(span, format!("struct `{name}` expects {} type argument(s), found {}", decl.tparams.len(), args.len()));
            return None;
        }
        let id = self.prog.structs.len();
        let disp = if args.is_empty() { name.to_string() } else { format!("{name}<{}>", args.iter().map(|a| self.tys(a)).collect::<Vec<_>>().join(", ")) };
        self.prog.structs.push(StructDef { name: disp, fields: vec![], anonymous: false });
        self.struct_inst.insert((name.to_string(), args.clone()), id);
        let tenv: HashMap<String, Ty> = decl.tparams.iter().map(|t| t.0.clone()).zip(args).collect();
        let mut fields = vec![];
        let mut seen = HashSet::new();
        for f in &decl.fields {
            if !seen.insert(f.name.clone()) {
                self.err(f.span, format!("duplicate field `{}`", f.name));
            }
            let t = self.resolve_type(&f.ty, &tenv);
            if t == Ty::Struct(id) {
                self.err_help(f.span, format!("struct `{name}` cannot contain itself by value"), "use an array `T[]` or optional indirection");
            }
            fields.push((f.name.clone(), t));
        }
        self.prog.structs[id].fields = fields;
        Some(id)
    }

    fn struct_decl_of(&self, sid: StructId) -> Option<(String, Vec<Ty>)> {
        self.struct_inst.iter().find(|(_, v)| **v == sid).map(|(k, _)| k.clone())
    }

    /// unify a type pattern (possibly mentioning type params) with a concrete type
    fn unify(&mut self, pat: &TypeExpr, actual: &Ty, tparams: &[String], binds: &mut HashMap<String, Ty>) {
        match pat {
            TypeExpr::Named { name, args, .. } => {
                if tparams.contains(name) {
                    binds.entry(name.clone()).or_insert_with(|| actual.clone());
                    return;
                }
                match (name.as_str(), actual) {
                    ("chan", Ty::Chan(t)) | ("future", Ty::Future(t)) if args.len() == 1 => self.unify(&args[0], t, tparams, binds),
                    ("map", Ty::Map(k, v)) if args.len() == 2 => {
                        self.unify(&args[0], k, tparams, binds);
                        self.unify(&args[1], v, tparams, binds);
                    }
                    (_, Ty::Struct(sid)) if !args.is_empty() => {
                        if let Some((n, targs)) = self.struct_decl_of(*sid) {
                            if &n == name {
                                for (a, t) in args.iter().zip(targs.iter()) {
                                    self.unify(a, t, tparams, binds);
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
            TypeExpr::Array(p, _) => {
                if let Ty::Array(t) = actual {
                    self.unify(p, t, tparams, binds)
                }
            }
            TypeExpr::Optional(p, _) => match actual {
                Ty::Optional(t) => self.unify(p, t, tparams, binds),
                t => self.unify(p, t, tparams, binds),
            },
            TypeExpr::Tuple(ps, _) => {
                if let Ty::Tuple(ts) = actual {
                    for (p, t) in ps.iter().zip(ts) {
                        self.unify(p, t, tparams, binds);
                    }
                }
            }
            TypeExpr::Func(ps, r, _) => {
                if let Ty::Func(ts, rt) = actual {
                    for (p, t) in ps.iter().zip(ts) {
                        self.unify(p, t, tparams, binds);
                    }
                    if let Some(r) = r {
                        self.unify(r, rt, tparams, binds);
                    }
                }
            }
        }
    }

    fn mentions(t: &TypeExpr, tps: &[String]) -> bool {
        match t {
            TypeExpr::Named { name, args, .. } => tps.contains(name) || args.iter().any(|a| Self::mentions(a, tps)),
            TypeExpr::Array(a, _) | TypeExpr::Optional(a, _) => Self::mentions(a, tps),
            TypeExpr::Tuple(ts, _) => ts.iter().any(|a| Self::mentions(a, tps)),
            TypeExpr::Func(ps, r, _) => ps.iter().any(|a| Self::mentions(a, tps)) || r.as_ref().is_some_and(|r| Self::mentions(r, tps)),
        }
    }

    fn check_bound(&mut self, bound: &str, t: &Ty, span: Span) {
        let ok = match bound {
            "Comparable" | "Ordered" => t.is_numeric() || *t == Ty::Str,
            "Numeric" | "Number" => t.is_numeric(),
            "Integer" => t.is_int(),
            "Float" => t.is_float(),
            "Equatable" => t.is_numeric() || matches!(t, Ty::Str | Ty::Bool | Ty::Enum(_)),
            "any" | "Any" => true,
            other => {
                if let Some(i) = self.iface_by_name.get(other).copied() {
                    if let Ty::Struct(sid) = t {
                        self.vtable_for(*sid, i, span).is_some()
                    } else {
                        false
                    }
                } else {
                    self.err_help(span, format!("unknown constraint `{other}`"), "built-in constraints: Comparable, Numeric, Integer, Float, Equatable, any, or an interface");
                    return;
                }
            }
        };
        if !ok {
            let ts = self.tys(t);
            self.err(span, format!("type `{ts}` does not satisfy constraint `{bound}`"));
        }
    }

    // =================================================================== functions

    /// Get (instantiating if needed) the FuncId for a top-level function.
    fn instantiate_func(&mut self, name: &str, targs: Vec<Ty>, span: Span) -> Option<FuncId> {
        if let Some(f) = self.func_inst.get(&(name.to_string(), targs.clone())) {
            return Some(*f);
        }
        let decl = self.funcs.get(name)?.decl.clone();
        if decl.tparams.len() != targs.len() {
            self.err(span, format!("`{name}` expects {} type argument(s), found {}", decl.tparams.len(), targs.len()));
            return None;
        }
        for ((_, b), t) in decl.tparams.iter().zip(&targs) {
            if let Some(b) = b {
                self.check_bound(b, t, span);
            }
        }
        let mangled = if targs.is_empty() { name.to_string() } else { format!("{name}<{}>", targs.iter().map(|t| self.tys(t)).collect::<Vec<_>>().join(",")) };
        let fid = self.new_func_slot(mangled);
        self.func_inst.insert((name.to_string(), targs.clone()), fid);
        let tenv: HashMap<String, Ty> = decl.tparams.iter().map(|t| t.0.clone()).zip(targs).collect();
        // signature now (so recursive calls see it)
        self.set_signature(fid, &decl, &tenv, None);
        self.pending.push(Pending { fid, decl, tenv, recv: None });
        Some(fid)
    }

    fn set_signature(&mut self, fid: FuncId, decl: &ast::FuncDecl, tenv: &HashMap<String, Ty>, recv: Option<&Ty>) {
        let mut params = vec![];
        if let Some(r) = recv {
            params.push(r.clone());
        }
        for p in &decl.params {
            let t = match &p.ty {
                Some(t) => self.resolve_type(t, tenv),
                None => {
                    self.err_help(p.span, format!("parameter `{}` needs a type annotation", p.name), format!("write `{}: int` (or the intended type)", p.name));
                    Ty::Never
                }
            };
            params.push(if p.variadic { Ty::Array(Box::new(t)) } else { t });
        }
        let ret = decl.ret.as_ref().map(|t| self.resolve_type(t, tenv)).unwrap_or(Ty::Void);
        // stash in locals temporarily: signature is read via func_sig
        let f = &mut self.prog.funcs[fid];
        f.ret = ret;
        f.locals = params.iter().enumerate().map(|(i, t)| LocalDecl { name: format!("p{i}"), ty: t.clone(), boxed: false, by_ref: false }).collect();
        f.params = (0..params.len()).collect();
    }

    fn func_sig(&self, fid: FuncId) -> (Vec<Ty>, Ty) {
        let f = &self.prog.funcs[fid];
        (f.params.iter().map(|p| f.locals[*p].ty.clone()).collect(), f.ret.clone())
    }

    fn method_func(&mut self, sid: StructId, name: &str) -> Option<FuncId> {
        if let Some(f) = self.method_inst.get(&(sid, name.to_string())) {
            return Some(*f);
        }
        let (base, targs) = self.struct_decl_of(sid)?;
        let md = self.methods.get(&base)?.get(name)?;
        let decl = md.decl.clone();
        let tps = md.recv_tparams.clone();
        let tenv: HashMap<String, Ty> = tps.into_iter().zip(targs).collect();
        let fid = self.new_func_slot(format!("{}.{}", self.prog.structs[sid].name, name));
        self.method_inst.insert((sid, name.to_string()), fid);
        let recv = Ty::Struct(sid);
        self.set_signature(fid, &decl, &tenv, Some(&recv));
        self.prog.funcs[fid].is_method = true;
        self.pending.push(Pending { fid, decl, tenv, recv: Some(recv) });
        Some(fid)
    }

    fn check_body(&mut self, p: Pending) {
        let (ptys, ret) = self.func_sig(p.fid);
        let mut ctx = FnCtx::new(Some(ret.clone()), false);
        let mut params = vec![];
        let mut i = 0;
        let saved_stack = std::mem::take(&mut self.fstack);
        if let Some(r) = &p.decl.receiver {
            let l = ctx.add_local(&r.name, ptys[0].clone());
            ctx.locals[l].by_ref = true;
            ctx.scopes[0].vars.insert(r.name.clone(), Binding::Local(l));
            params.push(l);
            i = 1;
        }
        for prm in &p.decl.params {
            let l = ctx.add_local(&prm.name, ptys[i].clone());
            ctx.scopes[0].vars.insert(prm.name.clone(), Binding::Local(l));
            params.push(l);
            i += 1;
        }
        self.fstack.push(ctx);
        let _ = &p.tenv;
        self.cur_tenv.push(p.tenv.clone());
        let mut stmts = vec![];
        for s in &p.decl.body.stmts {
            self.stmt(s, &mut stmts);
        }
        self.cur_tenv.pop();
        let body = Block { stmts };
        if ret != Ty::Void && ret != Ty::Never && !block_returns(&body) {
            let rs = self.tys(&ret);
            self.diags.push(
                Diagnostic::error(p.decl.name_span, format!("function `{}` may finish without returning a value of type `{rs}`", p.decl.name))
                    .with_help("add a `return` statement at the end of the function"),
            );
        }
        let ctx = self.fstack.pop().unwrap();
        self.fstack = saved_stack;
        self.prog.funcs[p.fid].span = p.decl.span;
        if p.decl.exported {
            self.prog.funcs[p.fid].exported = true;
            let (ps, r) = self.func_sig(p.fid);
            let ok = |t: &Ty| matches!(t, Ty::Int(_) | Ty::F32 | Ty::F64 | Ty::Bool | Ty::Str);
            if !p.decl.tparams.is_empty() || ps.iter().any(|t| !ok(t)) || !(r == Ty::Void || ok(&r)) {
                self.err_help(
                    p.decl.name_span,
                    format!("exported function `{}` must be non-generic and use only numbers, bool and string in its signature", p.decl.name),
                    "these types can cross the JavaScript boundary; wrap richer data in JSON strings",
                );
            }
        }
        let is_method = p.recv.is_some();
        self.finish_func(p.fid, ctx, params, ret, body, is_method, false);
    }
}

// The checker keeps a stack of type environments for generic bodies.
impl Checker {
    fn tenv(&self) -> HashMap<String, Ty> {
        self.cur_tenv.last().cloned().unwrap_or_default()
    }
}

#[path = "check_expr.rs"]
mod expr;

pub(crate) fn block_returns(b: &Block) -> bool {
    // statements after one that always returns are dead code
    b.stmts.iter().any(stmt_returns)
}

fn stmt_returns(s: &Stmt) -> bool {
    match s {
        Stmt::Return(_) => true,
        Stmt::If(_, a, Some(b)) => block_returns(a) && block_returns(b),
        Stmt::Block(b) => block_returns(b),
        Stmt::Loop { cond: None, body, .. } => !contains_break(&body.stmts),
        Stmt::Expr(e) => matches!(e.ty, Ty::Never) || matches!(&e.kind, ExprKind::Call(Callee::Builtin(Builtin::Panic), _)),
        _ => false,
    }
}

fn contains_break(stmts: &[Stmt]) -> bool {
    stmts.iter().any(|s| match s {
        Stmt::Break => true,
        Stmt::If(_, a, b) => contains_break(&a.stmts) || b.as_ref().is_some_and(|b| contains_break(&b.stmts)),
        Stmt::Block(b) | Stmt::Group(b) => contains_break(&b.stmts),
        _ => false,
    })
}
