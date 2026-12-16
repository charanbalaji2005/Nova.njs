//! Calls, methods, fields, lambdas and match (child module of `check::expr`).

use super::super::*;
use super::{builtin, contains_never, int, local};

fn f64s(n: usize) -> Vec<Ty> {
    vec![Ty::F64; n]
}

const MATH1: &[&str] = &["sqrt", "sin", "cos", "tan", "asin", "acos", "atan", "exp", "log", "log2", "log10", "floor", "ceil", "round", "trunc", "tanh", "sinh", "cosh", "cbrt"];
const MATH2: &[&str] = &["pow", "atan2", "hypot", "fmod"];

impl Checker {
    pub(crate) fn check_args(&mut self, args: &[ast::Expr], ptys: &[Ty], variadic: bool, what: &str, span: Span) -> Vec<Expr> {
        let fixed = if variadic { ptys.len() - 1 } else { ptys.len() };
        let ok = if variadic { args.len() >= fixed } else { args.len() == fixed };
        if !ok {
            self.err(span, format!("{what} expects {}{} argument{}, found {}", if variadic { "at least " } else { "" }, fixed, if fixed == 1 { "" } else { "s" }, args.len()));
        }
        let mut out = vec![];
        let mut extra = vec![];
        for (i, a) in args.iter().enumerate() {
            let et = if i < fixed {
                ptys.get(i).cloned()
            } else if variadic {
                match ptys.last() {
                    Some(Ty::Array(t)) => Some((**t).clone()),
                    _ => None,
                }
            } else {
                None
            };
            let v = self.expr(a, et.as_ref());
            let v = match &et {
                Some(t) => self.coerce(v, t, a.span),
                None => v,
            };
            if i < fixed {
                out.push(v);
            } else {
                extra.push(v);
            }
        }
        if variadic {
            let at = ptys.last().cloned().unwrap_or(Ty::Never);
            out.push(Expr::new(ExprKind::ArrayLit(extra), at));
        }
        out
    }

    pub(crate) fn note_closure_call(&mut self, f: &Expr) {
        match &f.kind {
            ExprKind::MakeClosure { func, .. } | ExprKind::FuncRef(func) => self.ctx().callees.push(*func),
            _ => self.ctx().mark_impure("calls a function value"),
        }
    }

    pub(crate) fn call(&mut self, callee: &ast::Expr, targs: &[TypeExpr], args: &[ast::Expr], span: Span, expected: Option<&Ty>) -> Expr {
        match &callee.kind {
            AK::Ident(n) => {
                if let Some(b) = self.lookup(n, callee.span) {
                    let f = self.read_binding(b, callee.span, n);
                    return self.indirect_call(f, args, span, n);
                }
                if self.funcs.contains_key(n.as_str()) {
                    return self.user_call(n, targs, args, span, callee.span);
                }
                self.builtin_call(n, args, span, callee.span, expected)
            }
            AK::Field(obj, name, nsp) => {
                if let AK::Ident(m) = &obj.kind {
                    if STD_MODULES.contains(&m.as_str()) && self.lookup(m, obj.span).is_none() {
                        return self.module_call(m, name, args, span, *nsp, expected);
                    }
                }
                // nested modules: runtime.gc.collect(), runtime.memory.stats()
                if let AK::Field(inner, sub, _) = &obj.kind {
                    if let AK::Ident(m) = &inner.kind {
                        if m == "runtime" && self.lookup(m, inner.span).is_none() {
                            let full = format!("runtime.{sub}");
                            return self.module_call(&full, name, args, span, *nsp, expected);
                        }
                    }
                }
                self.method_call(obj, name, *nsp, args, span, expected)
            }
            _ => {
                let f = self.expr(callee, None);
                self.indirect_call(f, args, span, "this function value")
            }
        }
    }

    pub(crate) fn indirect_call(&mut self, f: Expr, args: &[ast::Expr], span: Span, what: &str) -> Expr {
        match f.ty.clone() {
            Ty::Func(ps, r) => {
                let a = self.check_args(args, &ps, false, &format!("`{what}`"), span);
                self.note_closure_call(&f);
                if let ExprKind::FuncRef(fid) = f.kind {
                    return Expr::new(ExprKind::Call(Callee::Direct(fid), a), *r);
                }
                Expr::new(ExprKind::Call(Callee::Indirect(Box::new(f)), a), *r)
            }
            Ty::Never => Expr::new(ExprKind::Zero, Ty::Never),
            t => {
                let ts = self.tys(&t);
                self.err(span, format!("`{what}` is not a function (it has type `{ts}`)"));
                Expr::new(ExprKind::Zero, Ty::Never)
            }
        }
    }

    pub(crate) fn user_call(&mut self, n: &str, targs: &[TypeExpr], args: &[ast::Expr], span: Span, nspan: Span) -> Expr {
        let decl = self.funcs[n].decl.clone();
        let tenv = self.tenv();
        let fid = if decl.tparams.is_empty() {
            if !targs.is_empty() {
                self.err(nspan, format!("function `{n}` is not generic"));
            }
            self.instantiate_func(n, vec![], nspan)
        } else if !targs.is_empty() {
            let ts = targs.iter().map(|t| self.resolve_type(t, &tenv)).collect();
            self.instantiate_func(n, ts, nspan)
        } else {
            // infer type arguments: check non-lambda arguments first
            let tps: Vec<String> = decl.tparams.iter().map(|t| t.0.clone()).collect();
            let mut binds: HashMap<String, Ty> = HashMap::new();
            let mut checked: Vec<Option<Expr>> = vec![None; args.len()];
            for pass in 0..2 {
                for (i, a) in args.iter().enumerate() {
                    let is_lambda = matches!(a.kind, AK::Lambda { .. });
                    if (pass == 0) == is_lambda || checked[i].is_some() {
                        continue;
                    }
                    let Some(p) = decl.params.get(i) else { break };
                    let Some(pt) = &p.ty else { continue };
                    let mut env = tenv.clone();
                    env.extend(binds.clone());
                    let unbound: Vec<String> = tps.iter().filter(|t| !binds.contains_key(*t)).cloned().collect();
                    let exp = if is_lambda {
                        // lambdas get a partial signature; unknown parts (Never) are inferred
                        for u in &unbound {
                            env.insert(u.clone(), Ty::Never);
                        }
                        let nd = self.diags.len();
                        let t = self.resolve_type(pt, &env);
                        self.diags.truncate(nd);
                        Some(t)
                    } else if Self::mentions(pt, &unbound) {
                        None
                    } else {
                        let nd = self.diags.len();
                        let t = self.resolve_type(pt, &env);
                        self.diags.truncate(nd);
                        Some(t)
                    };
                    let v = self.expr(a, exp.as_ref());
                    self.unify(pt, &v.ty, &tps, &mut binds);
                    checked[i] = Some(v);
                }
            }
            let missing: Vec<&String> = tps.iter().filter(|t| !binds.contains_key(*t)).collect();
            if !missing.is_empty() {
                self.err_help(nspan, format!("cannot infer type parameter `{}` for `{n}`", missing[0]), format!("pass it explicitly: `{n}<int>(...)`"));
                return Expr::new(ExprKind::Zero, Ty::Never);
            }
            // literal arguments default to int but should follow other args: prefer non-literal bindings
            let targs: Vec<Ty> = tps.iter().map(|t| binds[t].clone()).collect();
            let fid = self.instantiate_func(n, targs, nspan);
            if let Some(fid) = fid {
                let (ps, r) = self.func_sig(fid);
                if checked.len() != ps.len() {
                    self.err(span, format!("`{n}` expects {} arguments, found {}", ps.len(), checked.len()));
                    return Expr::new(ExprKind::Zero, r);
                }
                let mut out = vec![];
                for (i, c) in checked.into_iter().enumerate() {
                    let v = c.unwrap_or_else(|| Expr::new(ExprKind::Zero, ps[i].clone()));
                    out.push(self.coerce(v, &ps[i], args[i].span));
                }
                self.ctx().callees.push(fid);
                return self.finish_user_call(n, fid, out, r);
            }
            None
        };
        let Some(fid) = fid else { return Expr::new(ExprKind::Zero, Ty::Never) };
        let (ps, r) = self.func_sig(fid);
        let variadic = decl.params.last().is_some_and(|p| p.variadic);
        let a = self.check_args(args, &ps, variadic, &format!("function `{n}`"), span);
        self.ctx().callees.push(fid);
        self.finish_user_call(n, fid, a, r)
    }

    pub(crate) fn finish_user_call(&mut self, n: &str, fid: FuncId, args: Vec<Expr>, r: Ty) -> Expr {
        let call = Expr::new(ExprKind::Call(Callee::Direct(fid), args), r.clone());
        if self.async_funcs.contains(n) {
            // async call: run on a task, return a future
            let mut pre = vec![];
            let clo = self.wrap_call_in_closure(call, r.clone(), &mut pre);
            let fut = builtin(Builtin::FutureSpawn, vec![clo], Ty::Future(Box::new(r)));
            self.ctx().mark_impure("starts an async task");
            if pre.is_empty() {
                return fut;
            }
            let t = fut.ty.clone();
            return Expr::new(ExprKind::Seq(pre, Box::new(fut)), t);
        }
        call
    }

    pub(crate) fn builtin_call(&mut self, n: &str, args: &[ast::Expr], span: Span, nspan: Span, _expected: Option<&Ty>) -> Expr {
        let conv = match n {
            "int" | "int64" => Some(Ty::INT),
            "int8" => Some(Ty::Int(IntTy::I8)),
            "int16" => Some(Ty::Int(IntTy::I16)),
            "int32" => Some(Ty::Int(IntTy::I32)),
            "uint" | "uint64" => Some(Ty::Int(IntTy::U64)),
            "uint8" | "byte" => Some(Ty::Int(IntTy::U8)),
            "uint16" => Some(Ty::Int(IntTy::U16)),
            "uint32" => Some(Ty::Int(IntTy::U32)),
            "float64" | "float" => Some(Ty::F64),
            "float32" => Some(Ty::F32),
            _ => None,
        };
        if let Some(t) = conv {
            if args.len() != 1 {
                self.err(span, format!("`{n}(...)` takes exactly one argument"));
                return Expr::new(ExprKind::Zero, t);
            }
            let v = self.expr(&args[0], None);
            match (&v.kind, &t) {
                (ExprKind::Int(_), _) | (ExprKind::Float(_), Ty::F32 | Ty::F64) => return self.coerce(v, &t, args[0].span),
                _ => {}
            }
            if !(v.ty.is_numeric() || matches!(v.ty, Ty::Enum(_) | Ty::Never) || (v.ty == Ty::Bool && t.is_int())) {
                let ts = self.tys(&v.ty);
                let help = if v.ty == Ty::Str { "parse strings with `s.toInt()` / `s.toFloat()`" } else { "only numeric values can be converted" };
                self.err_help(args[0].span, format!("cannot convert `{ts}` to `{n}`"), help);
            }
            return Expr::new(ExprKind::Cast(Box::new(v)), t);
        }
        match n {
            "print" | "println" => {
                let mut xs = vec![];
                for a in args {
                    let v = self.expr(a, None);
                    if v.ty == Ty::Void {
                        self.err(a.span, "cannot print a `void` expression");
                    }
                    if v.ty == Ty::Nil {
                        xs.push(Expr::new(ExprKind::Str("nil".into()), Ty::Str));
                        continue;
                    }
                    xs.push(v);
                }
                self.ctx().mark_impure("prints output");
                builtin(Builtin::Print, xs, Ty::Void)
            }
            "len" => {
                let a = self.check_args(args, &[Ty::Never], false, "`len`", span);
                let Some(v) = a.into_iter().next() else { return int(0) };
                if !matches!(v.ty, Ty::Array(_) | Ty::Str | Ty::Map(..) | Ty::Chan(_) | Ty::Tensor | Ty::Never) {
                    let ts = self.tys(&v.ty);
                    self.err(span, format!("`len` is not defined for `{ts}`"));
                }
                builtin(Builtin::Len, vec![v], Ty::INT)
            }
            "error" => {
                let a = self.check_args(args, &[Ty::Never], false, "`error`", span);
                let v = a.into_iter().next().map(|v| self.to_str(v, span)).unwrap_or_else(|| Expr::new(ExprKind::Str(String::new()), Ty::Str));
                builtin(Builtin::ErrorNew, vec![v], Ty::Error)
            }
            "panic" => {
                let a = self.check_args(args, &[Ty::Never], false, "`panic`", span);
                let v = a.into_iter().next().map(|v| self.to_str(v, span)).unwrap_or_else(|| Expr::new(ExprKind::Str(String::new()), Ty::Str));
                self.ctx().mark_impure("may panic");
                builtin(Builtin::Panic, vec![v], Ty::Never)
            }
            "assert" => {
                if args.is_empty() || args.len() > 2 {
                    self.err(span, "`assert(condition, message?)` takes 1 or 2 arguments");
                    return Expr::void();
                }
                let c = self.cond(&args[0]);
                let m = if args.len() == 2 {
                    let v = self.expr(&args[1], Some(&Ty::Str));
                    self.to_str(v, args[1].span)
                } else {
                    Expr::new(ExprKind::Str("assertion failed".into()), Ty::Str)
                };
                builtin(Builtin::Assert, vec![c, m], Ty::Void)
            }
            "sync" => {
                self.check_args(args, &[], false, "`sync`", span);
                self.ctx().mark_impure("waits for tasks");
                builtin(Builtin::Sync, vec![], Ty::Void)
            }
            "string" => {
                let a = self.check_args(args, &[Ty::Never], false, "`string`", span);
                match a.into_iter().next() {
                    Some(v) => self.to_str(v, span),
                    None => Expr::new(ExprKind::Str(String::new()), Ty::Str),
                }
            }
            _ => {
                let mut cands: Vec<String> = self.funcs.keys().cloned().collect();
                cands.extend(["print", "len", "error", "panic", "sync", "assert", "string", "int", "float64"].iter().map(|s| s.to_string()));
                for c in &self.fstack {
                    for s in &c.scopes {
                        cands.extend(s.vars.keys().cloned());
                    }
                }
                let h = did_you_mean(n, cands.iter().map(|s| s.as_str()));
                let d = Diagnostic::error(nspan, format!("cannot find function `{n}` in this scope"));
                self.diags.push(match h {
                    Some(h) => d.with_help(h),
                    None => d,
                });
                for a in args {
                    self.expr(a, None);
                }
                Expr::new(ExprKind::Zero, Ty::Never)
            }
        }
    }

    pub(crate) fn shape_args(&mut self, args: &[ast::Expr], span: Span) -> Expr {
        // tensor.zeros(2, 3) or tensor.zeros([2, 3])
        if args.len() == 1 {
            let v = self.expr(&args[0], Some(&Ty::Array(Box::new(Ty::INT))));
            if v.ty == Ty::Array(Box::new(Ty::INT)) {
                return v;
            }
            let v = self.coerce(v, &Ty::INT, args[0].span);
            return Expr::new(ExprKind::ArrayLit(vec![v]), Ty::Array(Box::new(Ty::INT)));
        }
        if args.is_empty() {
            self.err(span, "expected tensor dimensions, e.g. `(1024, 1024)` or `([1024, 1024])`");
        }
        let xs = args
            .iter()
            .map(|a| {
                let v = self.expr(a, Some(&Ty::INT));
                self.coerce(v, &Ty::INT, a.span)
            })
            .collect();
        Expr::new(ExprKind::ArrayLit(xs), Ty::Array(Box::new(Ty::INT)))
    }

    pub(crate) fn module_call(&mut self, m: &str, name: &str, args: &[ast::Expr], span: Span, nspan: Span, _expected: Option<&Ty>) -> Expr {
        let what = format!("`{m}.{name}`");
        macro_rules! sig {
            ($ps:expr, $b:expr, $r:expr) => {{
                let a = self.check_args(args, &$ps, false, &what, span);
                return builtin($b, a, $r);
            }};
        }
        match (m, name) {
            ("math", "abs" | "min" | "max") => {
                let n = if name == "abs" { 1 } else { 2 };
                let first = args.first().map(|a| self.expr(a, None));
                if let Some(f) = &first {
                    if f.ty.is_int() && !matches!(f.kind, ExprKind::Int(_)) || (f.ty.is_int() && args.iter().all(|a| matches!(a.kind, AK::Int(_) | AK::Unary(..)))) {
                        let t = f.ty.clone();
                        let mut xs = vec![first.unwrap()];
                        for a in args.iter().skip(1) {
                            let v = self.expr(a, Some(&t));
                            xs.push(self.coerce(v, &t, a.span));
                        }
                        if xs.len() != n {
                            self.err(span, format!("{what} expects {n} argument(s)"));
                        }
                        let b = match name {
                            "abs" => "iabs",
                            "min" => "imin",
                            _ => "imax",
                        };
                        return builtin(Builtin::Math(b), xs, t);
                    }
                }
                let mut xs = vec![];
                for (i, a) in args.iter().enumerate() {
                    let v = if i == 0 { first.clone().unwrap() } else { self.expr(a, Some(&Ty::F64)) };
                    xs.push(self.coerce(v, &Ty::F64, a.span));
                }
                if xs.len() != n {
                    self.err(span, format!("{what} expects {n} argument(s)"));
                }
                let b: &'static str = match name {
                    "abs" => "fabs",
                    "min" => "fmin",
                    _ => "fmax",
                };
                builtin(Builtin::Math(b), xs, Ty::F64)
            }
            ("math", f) if MATH1.contains(&f) => {
                let b = MATH1.iter().find(|x| **x == f).unwrap();
                sig!(f64s(1), Builtin::Math(b), Ty::F64)
            }
            ("math", f) if MATH2.contains(&f) => {
                let b = MATH2.iter().find(|x| **x == f).unwrap();
                sig!(f64s(2), Builtin::Math(b), Ty::F64)
            }
            ("time", "now") => sig!([], Builtin::TimeNow, Ty::INT),
            ("time", "millis") => {
                let a = self.check_args(args, &[], false, &what, span);
                let _ = a;
                let now = builtin(Builtin::TimeNow, vec![], Ty::INT);
                Expr::new(ExprKind::Arith(ArithOp::Div, Box::new(now), Box::new(int(1_000_000))), Ty::INT)
            }
            ("time", "sleep") => {
                self.ctx().mark_impure("sleeps");
                sig!([Ty::INT], Builtin::TimeSleep, Ty::Void)
            }
            ("random", "float") => {
                self.ctx().mark_impure("uses the random generator");
                sig!([], Builtin::RandomFloat, Ty::F64)
            }
            ("random", "int") => {
                self.ctx().mark_impure("uses the random generator");
                sig!([Ty::INT, Ty::INT], Builtin::RandomInt, Ty::INT)
            }
            ("random", "seed") => {
                self.ctx().mark_impure("uses the random generator");
                sig!([Ty::INT], Builtin::RandomSeed, Ty::Void)
            }
            ("fs", "read") => {
                self.ctx().mark_impure("reads files");
                sig!([Ty::Str], Builtin::FsRead, Ty::Tuple(vec![Ty::Str, Ty::Error]))
            }
            ("fs", "write") => {
                self.ctx().mark_impure("writes files");
                sig!([Ty::Str, Ty::Str], Builtin::FsWrite, Ty::Error)
            }
            ("fs", "exists") => {
                self.ctx().mark_impure("reads files");
                sig!([Ty::Str], Builtin::FsExists, Ty::Bool)
            }
            ("os", "args") => sig!([], Builtin::OsArgs, Ty::Array(Box::new(Ty::Str))),
            ("os", "exit") => {
                self.ctx().mark_impure("exits");
                sig!([Ty::INT], Builtin::OsExit, Ty::Never)
            }
            ("os", "env") => sig!([Ty::Str], Builtin::OsEnv, Ty::Str),
            ("json", "encode" | "stringify") => {
                let a = self.check_args(args, &[Ty::Never], false, &what, span);
                builtin(Builtin::JsonEncode, a, Ty::Str)
            }
            ("tensor", "random" | "zeros" | "ones" | "randn") => {
                if matches!(name, "random" | "randn") {
                    self.ctx().mark_impure("uses the random generator");
                }
                let shape = self.shape_args(args, span);
                let b: &'static str = match name {
                    "random" => "random",
                    "randn" => "randn",
                    "zeros" => "zeros",
                    _ => "ones",
                };
                builtin(Builtin::Tensor(b), vec![shape], Ty::Tensor)
            }
            ("tensor", "from") => sig!([Ty::Array(Box::new(Ty::F64)), Ty::Array(Box::new(Ty::INT))], Builtin::Tensor("from"), Ty::Tensor),
            ("tensor", "arange") => sig!([Ty::INT], Builtin::Tensor("arange"), Ty::Tensor),
            ("tensor", "eye") => sig!([Ty::INT], Builtin::Tensor("eye"), Ty::Tensor),
            ("tensor", "full") => {
                if args.is_empty() {
                    self.err(span, "`tensor.full(value, dims...)` needs a value");
                    return Expr::new(ExprKind::Zero, Ty::Tensor);
                }
                let v = self.expr(&args[0], Some(&Ty::F64));
                let v = self.coerce(v, &Ty::F64, args[0].span);
                let shape = self.shape_args(&args[1..], span);
                builtin(Builtin::Tensor("full"), vec![v, shape], Ty::Tensor)
            }
            ("gpu", "available") => sig!([], Builtin::Tensor("gpu_available"), Ty::Bool),
            ("device", "cpu") => sig!([], Builtin::Tensor("device_cpu"), Ty::Opaque("Device")),
            ("device", "cuda" | "gpux") => {
                self.ctx().mark_impure("selects a device");
                let b: &'static str = if name == "cuda" { "device_cuda" } else { "device_gpux" };
                if args.is_empty() {
                    let z = Expr::new(ExprKind::Int(0), Ty::INT);
                    builtin(Builtin::Tensor(b), vec![z], Ty::Opaque("Device"))
                } else {
                    sig!([Ty::INT], Builtin::Tensor(b), Ty::Opaque("Device"))
                }
            }
            ("device", "count") => sig!([Ty::Str], Builtin::Tensor("device_count"), Ty::INT),
            ("device", "available") => sig!([Ty::Str], Builtin::Tensor("device_available"), Ty::Bool),
            ("device", "info") => sig!([], Builtin::Tensor("device_info"), Ty::Str),
            ("gpu", "info") => sig!([], Builtin::AccelInfo, Ty::Str),
            ("http", "server") => sig!([], Builtin::Http("server"), Ty::Opaque("Server")),
            ("fs", "open") => {
                self.ctx().mark_impure("opens files");
                sig!([Ty::Str], Builtin::File("open"), Ty::Opaque("File"))
            }
            ("runtime.gc", "collect") => {
                self.ctx().mark_impure("runs the garbage collector");
                sig!([], Builtin::Gc("collect"), Ty::Void)
            }
            ("runtime.gc" | "runtime.memory", "stats") => sig!([], Builtin::Gc("stats"), Ty::Str),
            ("runtime.memory", "heapBytes") => sig!([], Builtin::Gc("heapBytes"), Ty::INT),
            ("runtime.memory", "liveBytes") => sig!([], Builtin::Gc("liveBytes"), Ty::INT),
            ("runtime.gc" | "runtime.memory", "collections") => sig!([], Builtin::Gc("collections"), Ty::INT),
            _ => {
                let known: &[&str] = match m {
                    "math" => &["sqrt", "pow", "abs", "min", "max", "sin", "cos", "exp", "log", "floor", "ceil", "round", "PI", "E"],
                    "time" => &["now", "millis", "sleep"],
                    "random" => &["float", "int", "seed"],
                    "fs" => &["read", "write", "exists", "open"],
                    "runtime.gc" => &["collect", "stats", "collections"],
                    "runtime.memory" => &["stats", "heapBytes", "liveBytes", "collections"],
                    "os" => &["args", "exit", "env"],
                    "json" => &["encode", "stringify"],
                    "tensor" => &["random", "randn", "zeros", "ones", "full", "from", "arange", "eye"],
                    "gpu" => &["available", "info"],
                    "http" => &["server"],
                    _ => &[],
                };
                let h = did_you_mean(name, known.iter().copied()).unwrap_or_else(|| {
                    if known.is_empty() {
                        format!("module `{m}` is reserved but has no functions yet")
                    } else {
                        format!("available: {}", known.join(", "))
                    }
                });
                self.err_help(nspan, format!("module `{m}` has no function `{name}`"), h);
                for a in args {
                    self.expr(a, None);
                }
                Expr::new(ExprKind::Zero, Ty::Never)
            }
        }
    }

    /// Turn an already-checked expression into an assignable place if possible.
    pub(crate) fn expr_to_place(&mut self, e: &Expr) -> Option<Place> {
        match &e.kind {
            ExprKind::Local(l) => {
                if self.ctx().consts.contains(l) {
                    None
                } else {
                    Some(Place::Local(*l))
                }
            }
            ExprKind::Global(g) => {
                if self.const_globals.contains(g) {
                    None
                } else {
                    Some(Place::Global(*g))
                }
            }
            ExprKind::Field(inner, i) => Some(Place::Field(Box::new(self.expr_to_place(inner)?), *i)),
            ExprKind::Index(a, i) if matches!(a.ty, Ty::Array(_)) => Some(Place::Index(a.clone(), i.clone())),
            _ => None,
        }
    }

    pub(crate) fn method_call(&mut self, obj: &ast::Expr, name: &str, nspan: Span, args: &[ast::Expr], span: Span, expected: Option<&Ty>) -> Expr {
        let recv = self.expr(obj, None);
        let what = format!("`{name}`");
        macro_rules! m {
            ($ps:expr, $b:expr, $r:expr) => {{
                let mut a = self.check_args(args, &$ps, false, &what, span);
                a.insert(0, recv);
                return builtin($b, a, $r);
            }};
        }
        match recv.ty.clone() {
            Ty::Never => {
                for a in args {
                    self.expr(a, None);
                }
                Expr::new(ExprKind::Zero, Ty::Never)
            }
            Ty::Struct(sid) => {
                if let Some(fid) = self.method_func(sid, name) {
                    let (ps, r) = self.func_sig(fid);
                    let variadic = false;
                    let a = self.check_args(args, &ps[1..], variadic, &format!("method `{name}`"), span);
                    self.ctx().callees.push(fid);
                    let place = match self.expr_to_place(&recv) {
                        Some(p) => p,
                        None => {
                            let t = recv.ty.clone();
                            let tmp = self.temp(t.clone());
                            self.ctx().consts.remove(&tmp);
                            let call = Expr::new(ExprKind::MethodCall(fid, Place::Local(tmp), a), r.clone());
                            return Expr::new(ExprKind::Seq(vec![Stmt::Let(tmp, recv)], Box::new(call)), r);
                        }
                    };
                    return Expr::new(ExprKind::MethodCall(fid, place, a), r);
                }
                let fields = self.prog.structs[sid].fields.clone();
                if let Some(i) = fields.iter().position(|f| f.0 == name) {
                    let f = Expr::new(ExprKind::Field(Box::new(recv), i), fields[i].1.clone());
                    return self.indirect_call(f, args, span, name);
                }
                let sname = self.prog.structs[sid].name.clone();
                let mut cands: Vec<String> = fields.iter().map(|f| f.0.clone()).collect();
                if let Some((base, _)) = self.struct_decl_of(sid) {
                    if let Some(t) = self.methods.get(&base) {
                        cands.extend(t.keys().cloned());
                    }
                }
                let h = did_you_mean(name, cands.iter().map(|s| s.as_str()));
                let d = Diagnostic::error(nspan, format!("struct `{sname}` has no method `{name}`"));
                self.diags.push(match h {
                    Some(h) => d.with_help(h),
                    None => d,
                });
                Expr::new(ExprKind::Zero, Ty::Never)
            }
            Ty::Iface(iid) => {
                let ms = self.prog.ifaces[iid].methods.clone();
                match ms.iter().position(|m| m.0 == name) {
                    Some(i) => {
                        let (_, ps, r) = ms[i].clone();
                        let a = self.check_args(args, &ps, false, &format!("method `{name}`"), span);
                        self.ctx().mark_impure("dynamic dispatch");
                        Expr::new(ExprKind::Call(Callee::Dynamic(Box::new(recv), i), a), r)
                    }
                    None => {
                        let iname = self.prog.ifaces[iid].name.clone();
                        self.err(nspan, format!("interface `{iname}` has no method `{name}`"));
                        Expr::new(ExprKind::Zero, Ty::Never)
                    }
                }
            }
            Ty::Str => {
                let s = Ty::Str;
                let sa = Ty::Array(Box::new(Ty::Str));
                match name {
                    "contains" => m!([s.clone()], Builtin::StrMethod("contains"), Ty::Bool),
                    "startsWith" => m!([s.clone()], Builtin::StrMethod("startsWith"), Ty::Bool),
                    "endsWith" => m!([s.clone()], Builtin::StrMethod("endsWith"), Ty::Bool),
                    "indexOf" => m!([s.clone()], Builtin::StrMethod("indexOf"), Ty::INT),
                    "toUpper" | "toUpperCase" => m!([], Builtin::StrMethod("toUpper"), s),
                    "toLower" | "toLowerCase" => m!([], Builtin::StrMethod("toLower"), s),
                    "trim" => m!([], Builtin::StrMethod("trim"), s),
                    "split" => m!([s.clone()], Builtin::StrMethod("split"), sa),
                    "replace" | "replaceAll" => m!([s.clone(), s.clone()], Builtin::StrMethod("replace"), s),
                    "substring" | "slice" => m!([Ty::INT, Ty::INT], Builtin::StrMethod("substring"), s),
                    "charAt" => m!([Ty::INT], Builtin::StrMethod("charAt"), s),
                    "repeat" => m!([Ty::INT], Builtin::StrMethod("repeat"), s),
                    "chars" => m!([], Builtin::StrMethod("chars"), sa),
                    "toInt" => m!([], Builtin::ParseInt, Ty::Tuple(vec![Ty::INT, Ty::Error])),
                    "toFloat" => m!([], Builtin::ParseFloat, Ty::Tuple(vec![Ty::F64, Ty::Error])),
                    _ => {
                        let h = did_you_mean(
                            name,
                            [
                                "contains",
                                "startsWith",
                                "endsWith",
                                "indexOf",
                                "toUpper",
                                "toLower",
                                "trim",
                                "split",
                                "replace",
                                "substring",
                                "charAt",
                                "repeat",
                                "chars",
                                "toInt",
                                "toFloat",
                            ]
                            .into_iter(),
                        );
                        self.err_help(nspan, format!("`string` has no method `{name}`"), h.unwrap_or_else(|| "see the std.string reference".into()));
                        Expr::new(ExprKind::Zero, Ty::Never)
                    }
                }
            }
            Ty::Array(el) => self.array_method(recv, *el, name, nspan, args, span, expected),
            Ty::Map(k, v) => {
                let mt = recv.ty.clone();
                let _ = mt;
                match name {
                    "has" => m!([(*k).clone()], Builtin::MapHas, Ty::Bool),
                    "delete" => {
                        self.ctx().mark_impure("mutates a map");
                        m!([(*k).clone()], Builtin::MapDelete, Ty::Void)
                    }
                    "keys" => m!([], Builtin::MapKeys, Ty::Array(k)),
                    "values" => m!([], Builtin::MapValues, Ty::Array(v)),
                    "get" => m!([(*k).clone()], Builtin::MapGet, *v),
                    _ => {
                        self.err_help(nspan, format!("`map` has no method `{name}`"), "available: has, delete, keys, values, get; use m[key] = value to insert");
                        Expr::new(ExprKind::Zero, Ty::Never)
                    }
                }
            }
            Ty::Chan(el) => {
                self.ctx().mark_impure("uses a channel");
                match name {
                    "send" => m!([(*el).clone()], Builtin::ChanSend, Ty::Void),
                    "receive" | "recv" => m!([], Builtin::ChanRecv, *el),
                    "close" => m!([], Builtin::ChanClose, Ty::Void),
                    "len" => m!([], Builtin::ChanLen, Ty::INT),
                    _ => {
                        self.err_help(nspan, format!("`chan` has no method `{name}`"), "available: send, receive, close, len");
                        Expr::new(ExprKind::Zero, Ty::Never)
                    }
                }
            }
            Ty::Future(t) => match name {
                "wait" | "await" => {
                    self.ctx().mark_impure("awaits a future");
                    m!([], Builtin::FutureAwait, *t)
                }
                _ => {
                    self.err_help(nspan, format!("futures have no method `{name}`"), "use `await f` to get the value");
                    Expr::new(ExprKind::Zero, Ty::Never)
                }
            },
            Ty::Tensor => self.tensor_method(recv, name, nspan, args, span),
            Ty::Error => match name {
                "message" | "toString" => m!([], Builtin::ErrorMessage, Ty::Str),
                _ => {
                    self.err_help(nspan, format!("`error` has no method `{name}`"), "use `err.message()`");
                    Expr::new(ExprKind::Zero, Ty::Never)
                }
            },
            Ty::Opaque(kind) => {
                self.ctx().mark_impure("uses http");
                let handler = Ty::Func(vec![Ty::Opaque("Request"), Ty::Opaque("Response")], Box::new(Ty::Void));
                match (kind, name) {
                    ("Server", "get" | "post" | "put" | "delete" | "patch") => {
                        let b: &'static str = match name {
                            "get" => "route:GET",
                            "post" => "route:POST",
                            "put" => "route:PUT",
                            "delete" => "route:DELETE",
                            _ => "route:PATCH",
                        };
                        m!([Ty::Str, handler], Builtin::Http(b), Ty::Void)
                    }
                    ("Server", "use") => {
                        let mw = Ty::Func(vec![Ty::Opaque("Request"), Ty::Opaque("Response")], Box::new(Ty::Bool));
                        m!([mw], Builtin::Http("use"), Ty::Void)
                    }
                    ("Server", "listen") => m!([Ty::INT], Builtin::Http("listen"), Ty::Void),
                    ("Request", "query") => m!([Ty::Str], Builtin::Http("req.query"), Ty::Str),
                    ("Request", "header") => m!([Ty::Str], Builtin::Http("req.header"), Ty::Str),
                    ("Request", "param") => m!([Ty::Str], Builtin::Http("req.param"), Ty::Str),
                    ("Response", "send") => m!([Ty::Str], Builtin::Http("res.send"), Ty::Void),
                    ("Response", "status") => m!([Ty::INT], Builtin::Http("res.status"), Ty::Void),
                    ("Response", "header") => m!([Ty::Str, Ty::Str], Builtin::Http("res.header"), Ty::Void),
                    ("Device", "name" | "toString") => m!([], Builtin::Tensor("device_name"), Ty::Str),
                    ("File", "read") => m!([], Builtin::File("read"), Ty::Str),
                    ("File", "write") => m!([Ty::Str], Builtin::File("write"), Ty::Error),
                    ("File", "close") => m!([], Builtin::File("close"), Ty::Void),
                    ("File", "error") => m!([], Builtin::File("error"), Ty::Error),
                    ("Response", "json") => {
                        let a = self.check_args(args, &[Ty::Never], false, &what, span);
                        let body = builtin(Builtin::JsonEncode, a, Ty::Str);
                        builtin(Builtin::Http("res.json"), vec![recv, body], Ty::Void)
                    }
                    _ => {
                        self.err(nspan, format!("`{kind}` has no method `{name}`"));
                        Expr::new(ExprKind::Zero, Ty::Never)
                    }
                }
            }
            Ty::Optional(_) => {
                self.err_help(nspan, format!("cannot call `{name}` on an optional value"), "check it first (`if x != nil { ... }`) or provide a default with `??`");
                Expr::new(ExprKind::Zero, Ty::Never)
            }
            t => {
                let ts = self.tys(&t);
                self.err(nspan, format!("type `{ts}` has no method `{name}`"));
                Expr::new(ExprKind::Zero, Ty::Never)
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn array_method(&mut self, recv: Expr, el: Ty, name: &str, nspan: Span, args: &[ast::Expr], span: Span, _expected: Option<&Ty>) -> Expr {
        let at = recv.ty.clone();
        let what = format!("`{name}`");
        macro_rules! m {
            ($ps:expr, $b:expr, $r:expr) => {{
                let mut a = self.check_args(args, &$ps, false, &what, span);
                a.insert(0, recv);
                return builtin($b, a, $r);
            }};
        }
        let closure_arg = |this: &mut Checker, ps: Vec<Ty>, r: Ty| -> Option<Expr> {
            if args.is_empty() {
                this.err(span, format!("{what} expects a function argument"));
                return None;
            }
            let ft = Ty::Func(ps, Box::new(r));
            let f = this.expr(&args[0], Some(&ft));
            if !matches!(f.ty, Ty::Func(..)) {
                let ts = this.tys(&f.ty);
                this.err(args[0].span, format!("{what} expects a function, found `{ts}`"));
                return None;
            }
            this.note_closure_call(&f);
            Some(f)
        };
        match name {
            "push" | "append" => {
                self.ctx().mark_impure("mutates an array");
                m!([el.clone()], Builtin::ArrayPush, Ty::Void)
            }
            "pop" => {
                self.ctx().mark_impure("mutates an array");
                m!([], Builtin::ArrayPop, el)
            }
            "slice" => {
                let mut a = vec![recv];
                let xs = args
                    .iter()
                    .map(|x| {
                        let v = self.expr(x, Some(&Ty::INT));
                        self.coerce(v, &Ty::INT, x.span)
                    })
                    .collect::<Vec<_>>();
                if xs.len() > 2 {
                    self.err(span, "`slice` takes at most 2 arguments");
                }
                let mut it = xs.into_iter();
                a.push(it.next().unwrap_or_else(|| int(0)));
                a.push(it.next().unwrap_or_else(|| int(-1)));
                builtin(Builtin::ArraySlice, a, at)
            }
            "copy" => builtin(Builtin::ArraySlice, vec![recv, int(0), int(-1)], at),
            "map" => {
                let Some(f) = closure_arg(self, vec![el.clone()], Ty::Never) else { return Expr::new(ExprKind::Zero, Ty::Never) };
                let Ty::Func(_, r) = f.ty.clone() else { unreachable!() };
                if *r == Ty::Void {
                    self.err_help(args[0].span, "the function passed to `map` must return a value", "use `forEach` for side effects");
                }
                let rt = Ty::Array(r.clone());
                let mode = self.ctx().accel.last().copied();
                if let (Some(mode), ExprKind::MakeClosure { func, .. }) = (mode, &f.kind) {
                    let num = |t: &Ty| matches!(t, Ty::Int(IntTy::I64) | Ty::F64);
                    if mode != ACCEL_CPU && num(&el) && num(&r) {
                        self.par_sites.push((*func, args[0].span, mode != ACCEL_AUTO));
                        return builtin(Builtin::ArrayParMap, vec![recv, f, int(mode as i128)], rt);
                    }
                }
                builtin(Builtin::ArrayMap, vec![recv, f], rt)
            }
            "filter" => {
                let Some(f) = closure_arg(self, vec![el.clone()], Ty::Bool) else { return Expr::new(ExprKind::Zero, Ty::Never) };
                builtin(Builtin::ArrayFilter, vec![recv, f], at)
            }
            "forEach" => {
                let Some(f) = closure_arg(self, vec![el.clone()], Ty::Void) else { return Expr::new(ExprKind::Zero, Ty::Never) };
                builtin(Builtin::ArrayForEach, vec![recv, f], Ty::Void)
            }
            "reduce" => {
                if args.len() != 2 {
                    self.err(span, "`reduce(fn, initial)` takes 2 arguments");
                    return Expr::new(ExprKind::Zero, Ty::Never);
                }
                let init = self.expr(&args[1], None);
                let acc = if matches!(init.kind, ExprKind::Int(_) | ExprKind::Float(_)) && el.is_numeric() { el.clone() } else { init.ty.clone() };
                let init = self.coerce(init, &acc, args[1].span);
                let ft = Ty::Func(vec![acc.clone(), el.clone()], Box::new(acc.clone()));
                let f = self.expr(&args[0], Some(&ft));
                let f = self.coerce(f, &ft, args[0].span);
                self.note_closure_call(&f);
                builtin(Builtin::ArrayReduce, vec![recv, f, init], acc)
            }
            "sort" => {
                if !(el.is_numeric() || el == Ty::Str) {
                    let ts = self.tys(&el);
                    self.err(nspan, format!("`sort()` needs numbers or strings, not `{ts}`"));
                }
                self.ctx().mark_impure("mutates an array");
                m!([], Builtin::ArraySort, Ty::Void)
            }
            "reverse" => {
                self.ctx().mark_impure("mutates an array");
                m!([], Builtin::ArrayReverse, Ty::Void)
            }
            "join" => {
                if el != Ty::Str {
                    let ts = self.tys(&el);
                    self.err_help(nspan, format!("`join` needs a `string[]`, not `{ts}[]`"), "convert first: `xs.map(x => string(x)).join(\", \")`");
                }
                m!([Ty::Str], Builtin::ArrayJoin, Ty::Str)
            }
            "contains" | "includes" => {
                if !(el.is_numeric() || matches!(el, Ty::Str | Ty::Bool | Ty::Enum(_))) {
                    self.err(nspan, "`contains` needs an array of numbers, strings, bools or enums");
                }
                m!([el.clone()], Builtin::ArrayContains, Ty::Bool)
            }
            "indexOf" => {
                if !(el.is_numeric() || matches!(el, Ty::Str | Ty::Bool | Ty::Enum(_))) {
                    self.err(nspan, "`indexOf` needs an array of numbers, strings, bools or enums");
                }
                m!([el.clone()], Builtin::ArrayIndexOf, Ty::INT)
            }
            "sum" => {
                if !el.is_numeric() {
                    self.err(nspan, "`sum` needs a numeric array");
                }
                m!([], Builtin::ArraySum, el)
            }
            _ => {
                let h =
                    did_you_mean(name, ["push", "pop", "slice", "copy", "map", "filter", "forEach", "reduce", "sort", "reverse", "join", "contains", "indexOf", "sum"].into_iter());
                self.err_help(nspan, format!("arrays have no method `{name}`"), h.unwrap_or_else(|| "see the std.collections reference".into()));
                Expr::new(ExprKind::Zero, Ty::Never)
            }
        }
    }

    pub(crate) fn tensor_method(&mut self, recv: Expr, name: &str, nspan: Span, args: &[ast::Expr], span: Span) -> Expr {
        let what = format!("`{name}`");
        macro_rules! m {
            ($ps:expr, $b:expr, $r:expr) => {{
                let mut a = self.check_args(args, &$ps, false, &what, span);
                a.insert(0, recv);
                return builtin(Builtin::Tensor($b), a, $r);
            }};
        }
        match name {
            "sum" => m!([], "sum", Ty::F64),
            "mean" => m!([], "mean", Ty::F64),
            "max" => m!([], "max", Ty::F64),
            "min" => m!([], "min", Ty::F64),
            "argmax" => m!([], "argmax", Ty::INT),
            "transpose" | "T" => m!([], "transpose", Ty::Tensor),
            "copy" | "clone" => m!([], "copy", Ty::Tensor),
            "relu" => m!([], "relu", Ty::Tensor),
            "sigmoid" => m!([], "sigmoid", Ty::Tensor),
            "tanh" => m!([], "tanh", Ty::Tensor),
            "exp" => m!([], "exp", Ty::Tensor),
            "sqrt" => m!([], "sqrt", Ty::Tensor),
            "abs" => m!([], "abs", Ty::Tensor),
            "softmax" => m!([], "softmax", Ty::Tensor),
            "toArray" => m!([], "toArray", Ty::Array(Box::new(Ty::F64))),
            "dispose" => m!([], "dispose", Ty::Void),
            "to" => {
                self.ctx().mark_impure("moves data between devices");
                m!([Ty::Opaque("Device")], "to", Ty::Tensor)
            }
            "device" => m!([], "device", Ty::Str),
            "matmul" => m!([Ty::Tensor], "matmul", Ty::Tensor),
            "dot" => m!([Ty::Tensor], "dot", Ty::F64),
            "reshape" => {
                let shape = self.shape_args(args, span);
                builtin(Builtin::Tensor("reshape"), vec![recv, shape], Ty::Tensor)
            }
            "get" => {
                let idx = self.shape_args(args, span);
                builtin(Builtin::Tensor("get"), vec![recv, idx], Ty::F64)
            }
            "set" => {
                if args.is_empty() {
                    self.err(span, "`set(value, indices...)` needs a value");
                    return Expr::void();
                }
                let v = self.expr(&args[0], Some(&Ty::F64));
                let v = self.coerce(v, &Ty::F64, args[0].span);
                let idx = self.shape_args(&args[1..], span);
                self.ctx().mark_impure("mutates a tensor");
                builtin(Builtin::Tensor("set"), vec![recv, v, idx], Ty::Void)
            }
            "map" => {
                let ft = Ty::Func(vec![Ty::F64], Box::new(Ty::F64));
                if args.len() != 1 {
                    self.err(span, "`map` expects one function argument");
                    return Expr::new(ExprKind::Zero, Ty::Tensor);
                }
                let f = self.expr(&args[0], Some(&ft));
                let f = self.coerce(f, &ft, args[0].span);
                self.note_closure_call(&f);
                let mode = self.ctx().accel.last().copied();
                if let (Some(m), ExprKind::MakeClosure { func, .. }) = (mode, &f.kind) {
                    if m != ACCEL_CPU && m != ACCEL_AUTO {
                        self.par_sites.push((*func, args[0].span, true));
                    }
                }
                builtin(Builtin::Tensor("map"), vec![recv, f], Ty::Tensor)
            }
            _ => {
                let h = did_you_mean(
                    name,
                    [
                        "sum",
                        "mean",
                        "max",
                        "min",
                        "argmax",
                        "transpose",
                        "copy",
                        "relu",
                        "sigmoid",
                        "tanh",
                        "exp",
                        "sqrt",
                        "abs",
                        "softmax",
                        "toArray",
                        "matmul",
                        "dot",
                        "reshape",
                        "get",
                        "set",
                        "map",
                    ]
                    .into_iter(),
                );
                self.err_help(nspan, format!("tensors have no method `{name}`"), h.unwrap_or_else(|| "see the std.tensor reference".into()));
                Expr::new(ExprKind::Zero, Ty::Never)
            }
        }
    }

    // ------------------------------------------------------------ fields

    pub(crate) fn field(&mut self, obj: &ast::Expr, name: &str, nspan: Span, span: Span) -> Expr {
        if let AK::Ident(m) = &obj.kind {
            if self.lookup(m, obj.span).is_none() {
                if m == "math" {
                    let v = match name {
                        "PI" | "Pi" => Some(std::f64::consts::PI),
                        "E" => Some(std::f64::consts::E),
                        "Inf" | "Infinity" => Some(f64::INFINITY),
                        "NaN" => Some(f64::NAN),
                        _ => None,
                    };
                    if let Some(v) = v {
                        return Expr::new(ExprKind::Float(v), Ty::F64);
                    }
                }
                if let Some(eid) = self.enum_by_name.get(m).copied() {
                    let vs = &self.prog.enums[eid].variants;
                    return match vs.iter().position(|v| v == name) {
                        Some(i) => Expr::new(ExprKind::EnumVal(i), Ty::Enum(eid)),
                        None => {
                            let h = did_you_mean(name, vs.iter().map(|s| s.as_str()));
                            let d = Diagnostic::error(nspan, format!("enum `{m}` has no variant `{name}`"));
                            self.diags.push(match h {
                                Some(h) => d.with_help(h),
                                None => d,
                            });
                            Expr::new(ExprKind::Zero, Ty::Never)
                        }
                    };
                }
                if STD_MODULES.contains(&m.as_str()) {
                    self.err_help(nspan, format!("`{m}.{name}` is not a value"), format!("did you mean to call it: `{m}.{name}(...)`?"));
                    return Expr::new(ExprKind::Zero, Ty::Never);
                }
            }
        }
        let recv = self.expr(obj, None);
        match recv.ty.clone() {
            Ty::Never => recv,
            Ty::Struct(sid) => {
                let fields = self.prog.structs[sid].fields.clone();
                match fields.iter().position(|f| f.0 == name) {
                    Some(i) => Expr::new(ExprKind::Field(Box::new(recv), i), fields[i].1.clone()),
                    None => {
                        let is_method = self.struct_decl_of(sid).and_then(|(b, _)| self.methods.get(&b).map(|t| t.contains_key(name))).unwrap_or(false);
                        let sname = self.prog.structs[sid].name.clone();
                        if is_method {
                            self.err_help(nspan, format!("`{name}` is a method of `{sname}`"), format!("call it: `.{name}()`"));
                        } else {
                            let h = did_you_mean(name, fields.iter().map(|f| f.0.as_str()));
                            let d = Diagnostic::error(nspan, format!("struct `{sname}` has no field `{name}`"));
                            self.diags.push(match h {
                                Some(h) => d.with_help(h),
                                None => d,
                            });
                        }
                        Expr::new(ExprKind::Zero, Ty::Never)
                    }
                }
            }
            Ty::Tuple(ts) => match name.parse::<usize>() {
                Ok(i) if i < ts.len() => Expr::new(ExprKind::TupleGet(Box::new(recv), i), ts[i].clone()),
                _ => {
                    self.err(nspan, format!("tuple has no field `{name}`"));
                    Expr::new(ExprKind::Zero, Ty::Never)
                }
            },
            Ty::Str | Ty::Array(_) | Ty::Map(..) if matches!(name, "length" | "size" | "len") => builtin(Builtin::Len, vec![recv], Ty::INT),
            Ty::Tensor => match name {
                "shape" => builtin(Builtin::Tensor("shape"), vec![recv], Ty::Array(Box::new(Ty::INT))),
                "size" | "length" => builtin(Builtin::Len, vec![recv], Ty::INT),
                "rank" | "ndim" => builtin(Builtin::Tensor("rank"), vec![recv], Ty::INT),
                "T" => builtin(Builtin::Tensor("transpose"), vec![recv], Ty::Tensor),
                _ => {
                    self.err_help(nspan, format!("tensors have no property `{name}`"), "properties: shape, size, rank, T");
                    Expr::new(ExprKind::Zero, Ty::Never)
                }
            },
            Ty::Opaque("Request") if matches!(name, "path" | "method" | "body") => {
                let b: &'static str = match name {
                    "path" => "req.path",
                    "method" => "req.method",
                    _ => "req.body",
                };
                builtin(Builtin::Http(b), vec![recv], Ty::Str)
            }
            Ty::Error if name == "message" => builtin(Builtin::ErrorMessage, vec![recv], Ty::Str),
            t => {
                let ts = self.tys(&t);
                let _ = span;
                self.err(nspan, format!("type `{ts}` has no field `{name}`"));
                Expr::new(ExprKind::Zero, Ty::Never)
            }
        }
    }

    // ------------------------------------------------------------ lambdas

    pub(crate) fn lambda(&mut self, params: &[ast::Param], ret: Option<&TypeExpr>, body: &Body, expected: Option<&Ty>, span: Span) -> Expr {
        let (eps, eret) = match expected {
            Some(Ty::Func(ps, r)) => (Some(ps.clone()), if super::contains_never(r) { None } else { Some((**r).clone()) }),
            _ => (None, None),
        };
        if let Some(eps) = &eps {
            if eps.len() != params.len() {
                self.err(span, format!("expected a function with {} parameter(s), this one has {}", eps.len(), params.len()));
            }
        }
        let tenv = self.tenv();
        let mut ptys = vec![];
        for (i, p) in params.iter().enumerate() {
            let t = match (&p.ty, eps.as_ref().and_then(|e| e.get(i)).filter(|t| !super::contains_never(t))) {
                (Some(t), _) => self.resolve_type(t, &tenv),
                (None, Some(t)) => t.clone(),
                (None, None) => {
                    self.err_help(p.span, format!("cannot infer the type of parameter `{}`", p.name), format!("annotate it: `({}: int) => ...`", p.name));
                    Ty::Never
                }
            };
            ptys.push(if p.variadic { Ty::Array(Box::new(t)) } else { t });
        }
        let ann_ret = ret.map(|t| self.resolve_type(t, &tenv)).or(eret);
        let mut ctx = FnCtx::new(ann_ret.clone(), true);
        let mut plocals = vec![];
        for (p, t) in params.iter().zip(&ptys) {
            let l = ctx.add_local(&p.name, t.clone());
            ctx.scopes[0].vars.insert(p.name.clone(), Binding::Local(l));
            plocals.push(l);
        }
        self.fstack.push(ctx);
        let (stmts, rty) = match body {
            Body::Expr(e) => {
                let v = self.expr(e, ann_ret.as_ref().filter(|t| **t != Ty::Void));
                match &ann_ret {
                    Some(Ty::Void) => (vec![Stmt::Expr(v)], Ty::Void),
                    Some(t) => {
                        let t = t.clone();
                        let v = self.coerce(v, &t, e.span);
                        (vec![Stmt::Return(Some(v))], t)
                    }
                    None => {
                        let t = v.ty.clone();
                        if t == Ty::Void || t == Ty::Never {
                            (vec![Stmt::Expr(v)], if t == Ty::Never { Ty::Void } else { t })
                        } else {
                            (vec![Stmt::Return(Some(v))], t)
                        }
                    }
                }
            }
            Body::Block(b) => {
                let mut out = vec![];
                for s in &b.stmts {
                    self.stmt(s, &mut out);
                }
                let r = self.ctx().ret.clone().unwrap_or(Ty::Void);
                let blk = Block { stmts: out };
                if r != Ty::Void && r != Ty::Never && !block_returns(&blk) {
                    let rs = self.tys(&r);
                    self.err_help(span, format!("this function may finish without returning a value of type `{rs}`"), "add a `return` at the end");
                }
                (blk.stmts, r)
            }
        };
        let ctx = self.fstack.pop().unwrap();
        let outer_caps: Vec<LocalId> = ctx.captures.iter().map(|c| c.1).collect();
        self.lambda_count += 1;
        let fid = self.new_func_slot(format!("$lambda{}", self.lambda_count));
        self.prog.funcs[fid].span = span;
        self.finish_func(fid, ctx, plocals, rty.clone(), Block { stmts }, false, true);
        let _ = contains_never;
        Expr::new(ExprKind::MakeClosure { func: fid, captures: outer_caps }, Ty::Func(ptys, Box::new(rty)))
    }

    // ------------------------------------------------------------ match

    pub(crate) fn match_expr(&mut self, scrutinee: &ast::Expr, arms: &[ast::MatchArm], span: Span, expected: Option<&Ty>) -> Expr {
        let s = self.expr(scrutinee, None);
        let st = s.ty.clone();
        if !matches!(st, Ty::Int(_) | Ty::Str | Ty::Bool | Ty::Enum(_) | Ty::F64 | Ty::F32 | Ty::Never) {
            let ts = self.tys(&st);
            self.err(scrutinee.span, format!("cannot match on a value of type `{ts}`"));
        }
        let tmp = self.temp(st.clone());
        let mut conds = vec![];
        let mut bodies = vec![];
        let mut exhaustive = false;
        let mut covered: HashSet<String> = HashSet::new();
        let mut result_ty: Option<Ty> = expected.filter(|t| **t != Ty::Void).cloned();
        for arm in arms {
            if exhaustive {
                self.diags.push(Diagnostic::warning(arm.span, "unreachable match arm: an earlier arm already matches everything"));
            }
            self.push_scope();
            let mut irrefutable = false;
            let c = self.pattern_cond_top(&arm.pat, tmp, &st, &mut covered, &mut irrefutable);
            let c = match (&c, &arm.guard) {
                (_, Some(g)) => {
                    let g = self.cond(g);
                    Some(match c {
                        Some(c) => Expr::new(ExprKind::LogicAnd(Box::new(c), Box::new(g)), Ty::Bool),
                        None => g,
                    })
                }
                _ => c,
            };
            if c.is_none() || (irrefutable && arm.guard.is_none()) {
                exhaustive = true;
            }
            let b = match &arm.body {
                Body::Expr(e) => self.expr(e, result_ty.as_ref()),
                Body::Block(b) => self.block_value(b, result_ty.as_ref()),
            };
            self.pop_scope();
            if result_ty.is_none() && b.ty != Ty::Never && b.ty != Ty::Nil {
                result_ty = Some(b.ty.clone());
            }
            conds.push(c);
            bodies.push((b, arm.span));
        }
        match &st {
            Ty::Enum(e) => {
                if self.prog.enums[*e].variants.iter().all(|v| covered.contains(v)) {
                    exhaustive = true;
                }
            }
            Ty::Bool if covered.contains("true") && covered.contains("false") => {
                exhaustive = true;
            }
            _ => {}
        }
        let rt = result_ty.unwrap_or(Ty::Void);
        // statement-like match: any arm with a void/mismatched value makes it void
        let all_typed = bodies.iter().all(|(b, _)| b.ty == rt || b.ty == Ty::Never || coerce_ok(&b.ty, &rt));
        let rt = if all_typed { rt } else { Ty::Void };
        if !exhaustive && (rt != Ty::Void || matches!(st, Ty::Enum(_) | Ty::Bool)) {
            let what = match &st {
                Ty::Enum(e) => {
                    let missing: Vec<String> = self.prog.enums[*e].variants.iter().filter(|v| !covered.contains(*v)).cloned().collect();
                    format!("missing variant(s): {}", missing.join(", "))
                }
                _ => "add a `_ => ...` arm".into(),
            };
            self.err_help(span, "non-exhaustive match", what);
        }
        let mut acc = Expr::new(ExprKind::Zero, rt.clone());
        for (c, (b, bsp)) in conds.into_iter().zip(bodies).rev() {
            let b = if rt == Ty::Void {
                if b.ty == Ty::Void {
                    b
                } else {
                    Expr::new(ExprKind::Seq(vec![Stmt::Expr(b)], Box::new(Expr::void())), Ty::Void)
                }
            } else {
                self.coerce(b, &rt, bsp)
            };
            acc = match c {
                None => b,
                Some(c) => Expr::new(ExprKind::If(Box::new(c), Box::new(b), Box::new(acc)), rt.clone()),
            };
        }
        Expr::new(ExprKind::Seq(vec![Stmt::Let(tmp, s)], Box::new(acc)), rt)
    }

    /// Like pattern_cond, but a lone identifier that is not an enum variant
    /// and not a known name binds the scrutinee (irrefutable pattern).
    pub(crate) fn pattern_cond_top(&mut self, p: &ast::Pattern, tmp: LocalId, st: &Ty, covered: &mut HashSet<String>, irrefutable: &mut bool) -> Option<Expr> {
        if let ast::Pattern::Path(path, sp) = p {
            let is_variant = matches!(st, Ty::Enum(e) if self.prog.enums[*e].variants.contains(&path[0]));
            if path.len() == 1 && !is_variant && self.lookup(&path[0], *sp).is_none() && !self.funcs.contains_key(&path[0]) {
                let l = self.ctx().add_local(&path[0], st.clone());
                self.ctx().consts.insert(l);
                self.ctx().scopes.last_mut().unwrap().vars.insert(path[0].clone(), Binding::Local(l));
                *irrefutable = true;
                let bind = Stmt::Let(l, local(tmp, st.clone()));
                return Some(Expr::new(ExprKind::Seq(vec![bind], Box::new(Expr::new(ExprKind::Bool(true), Ty::Bool))), Ty::Bool));
            }
        }
        self.pattern_cond(p, tmp, st, covered)
    }

    pub(crate) fn pattern_cond(&mut self, p: &ast::Pattern, tmp: LocalId, st: &Ty, covered: &mut HashSet<String>) -> Option<Expr> {
        let sv = local(tmp, st.clone());
        let eq = |this: &mut Checker, v: Expr| -> Expr { this.binary_typed(BinOp::Eq, sv.clone(), v, Span::default(), Span::default()) };
        match p {
            ast::Pattern::Wildcard(_) => None,
            ast::Pattern::Lit(e) => {
                let v = self.expr(e, Some(st));
                let v = self.coerce(v, st, e.span);
                if let ExprKind::Bool(b) = v.kind {
                    covered.insert(b.to_string());
                }
                Some(eq(self, v))
            }
            ast::Pattern::Range(lo, hi) => {
                let l = self.expr(lo, Some(st));
                let l = self.coerce(l, st, lo.span);
                let h = self.expr(hi, Some(st));
                let h = self.coerce(h, st, hi.span);
                let a = self.binary_typed(BinOp::Ge, sv.clone(), l, lo.span, lo.span);
                let b = self.binary_typed(BinOp::Lt, sv.clone(), h, hi.span, hi.span);
                Some(Expr::new(ExprKind::LogicAnd(Box::new(a), Box::new(b)), Ty::Bool))
            }
            ast::Pattern::Path(path, sp) => {
                if let Ty::Enum(eid) = st {
                    let vname = path.last().unwrap();
                    if path.len() == 2 && self.prog.enums[*eid].name != path[0] {
                        let en = self.prog.enums[*eid].name.clone();
                        self.err(*sp, format!("pattern `{}` does not belong to enum `{en}`", path.join(".")));
                        return Some(Expr::new(ExprKind::Bool(false), Ty::Bool));
                    }
                    match self.prog.enums[*eid].variants.iter().position(|v| v == vname) {
                        Some(i) => {
                            covered.insert(vname.clone());
                            Some(eq(self, Expr::new(ExprKind::EnumVal(i), st.clone())))
                        }
                        None => {
                            let en = self.prog.enums[*eid].name.clone();
                            self.err(*sp, format!("enum `{en}` has no variant `{vname}`"));
                            Some(Expr::new(ExprKind::Bool(false), Ty::Bool))
                        }
                    }
                } else {
                    // a named constant / variable compared by value
                    let e = ast::Expr { id: u32::MAX, kind: AK::Ident(path[0].clone()), span: *sp };
                    let mut v = self.expr(&e, Some(st));
                    for f in &path[1..] {
                        let fe = ast::Expr { id: u32::MAX, kind: AK::Field(Box::new(e.clone()), f.clone(), *sp), span: *sp };
                        v = self.expr(&fe, Some(st));
                    }
                    let v = self.coerce(v, st, *sp);
                    Some(eq(self, v))
                }
            }
            ast::Pattern::Or(alts) => {
                let mut acc: Option<Expr> = Some(Expr::new(ExprKind::Bool(false), Ty::Bool));
                for a in alts {
                    match self.pattern_cond(a, tmp, st, covered) {
                        None => acc = None,
                        Some(c) => {
                            if let Some(prev) = acc {
                                acc = Some(Expr::new(ExprKind::LogicOr(Box::new(prev), Box::new(c)), Ty::Bool));
                            }
                        }
                    }
                }
                acc
            }
        }
    }
}

fn coerce_ok(from: &Ty, to: &Ty) -> bool {
    matches!((from, to), (Ty::Nil, Ty::Optional(_)) | (Ty::Nil, Ty::Error)) || matches!(to, Ty::Optional(i) if **i == *from)
}
