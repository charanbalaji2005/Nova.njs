//! LLVM backend: lowers HIR to textual LLVM IR (consumed by clang/LLVM for
//! optimisation and machine-code generation).
//!
//! Value representation (see docs/ABI.md):
//! - integers → iN, floats → float/double, bool → i1, enum → i64
//! - string, array, map, chan, future, tensor, error, closures, http handles → ptr
//! - struct → named LLVM struct (by value), tuple → literal struct
//! - optional T → { i1, T }, interface → { ptr data, ptr vtable }
//! - closure object → ptr to { ptr fn, ptr env }; closure fn = R (ptr env, args...)
#![allow(
    clippy::result_unit_err,
    clippy::needless_range_loop,
    clippy::too_many_arguments,
    clippy::type_complexity,
    clippy::cloned_ref_to_slice_refs,
    clippy::wrong_self_convention,
    clippy::new_without_default,
    clippy::large_enum_variant
)]

mod debuginfo;
mod runtime_abi;

pub use debuginfo::DebugSources;

use nova_sema::hir::*;
use std::collections::{HashMap, HashSet};
use std::fmt::Write;

pub use runtime_abi::RUNTIME_DECLS;

#[derive(Clone, Debug)]
struct V {
    op: String,
    ty: String,
}

impl V {
    fn new(op: impl Into<String>, ty: impl Into<String>) -> V {
        V { op: op.into(), ty: ty.into() }
    }
    fn s(&self) -> String {
        format!("{} {}", self.ty, self.op)
    }
}

#[derive(Clone)]
struct Slot {
    /// alloca (or, for by-ref receivers, the incoming pointer)
    ptr: String,
    boxed: bool,
    by_ref: bool,
    ty: Ty,
}

struct FnState {
    body: String,
    allocas: String,
    tmp: usize,
    label: usize,
    terminated: bool,
    slots: Vec<Slot>,
    loops: Vec<(String, String, usize)>,
    defer_depth: Option<String>,
    ret: Ty,
    ovf_label: Option<String>,
    fid: usize,
    cur: String,
    /// defer depths of enclosing `using` blocks
    usings: Vec<String>,
    /// debug: subprogram and current location metadata ids
    sp: Option<usize>,
    loc: Option<usize>,
}

pub struct Options {
    /// insert integer-overflow checks
    pub checked_arith: bool,
    /// emit DWARF debug metadata (sources are needed for line numbers)
    pub debug: Option<DebugSources>,
    /// wasm32 target: export `nova_start` and `export func` wrappers
    pub wasm: bool,
}

impl Default for Options {
    fn default() -> Options {
        Options { checked_arith: true, debug: None, wasm: false }
    }
}

pub struct Gen<'p> {
    p: &'p Program,
    opts: Options,
    globals: String,
    funcs: String,
    strings: HashMap<String, String>,
    decls: HashSet<&'static str>,
    extra_decls: HashSet<String>,
    helpers_done: HashSet<String>,
    helper_queue: Vec<(String, Ty, &'static str)>,
    clo_globals: HashSet<usize>,
    f: Option<FnState>,
    string_count: usize,
    dbg: Option<debuginfo::Dbg>,
}

fn float_hex(v: f64) -> String {
    format!("0x{:016X}", v.to_bits())
}

fn mangle(t: &Ty, p: &Program) -> String {
    TyDisplay(t, p).to_string().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect::<String>() + &format!("_{:x}", fxhash(&format!("{t:?}")))
}

fn fxhash(s: &str) -> u32 {
    let mut h: u32 = 2166136261;
    for b in s.bytes() {
        h ^= b as u32;
        h = h.wrapping_mul(16777619);
    }
    h
}

pub fn generate(p: &Program, mut opts: Options) -> String {
    let dbg = opts.debug.take().map(debuginfo::Dbg::new);
    let mut g = Gen {
        dbg,
        p,
        opts,
        globals: String::new(),
        funcs: String::new(),
        strings: HashMap::new(),
        decls: HashSet::new(),
        extra_decls: HashSet::new(),
        helpers_done: HashSet::new(),
        helper_queue: vec![],
        clo_globals: HashSet::new(),
        f: None,
        string_count: 0,
    };
    g.run()
}

impl<'p> Gen<'p> {
    // ================================================================ types

    fn llty(&self, t: &Ty) -> String {
        match t {
            Ty::Int(k) => format!("i{}", k.bits()),
            Ty::F32 => "float".into(),
            Ty::F64 => "double".into(),
            Ty::Bool => "i1".into(),
            Ty::Void | Ty::Never => "void".into(),
            Ty::Str | Ty::Array(_) | Ty::Map(..) | Ty::Func(..) | Ty::Error | Ty::Chan(_) | Ty::Future(_) | Ty::Tensor | Ty::Opaque(_) | Ty::Nil => "ptr".into(),
            Ty::Struct(s) => format!("%S{s}"),
            Ty::Tuple(ts) => format!("{{ {} }}", ts.iter().map(|t| self.llty_val(t)).collect::<Vec<_>>().join(", ")),
            Ty::Optional(t) => format!("{{ i1, {} }}", self.llty_val(t)),
            Ty::Enum(_) => "i64".into(),
            Ty::Iface(_) => "{ ptr, ptr }".into(),
        }
    }
    /// type usable as a stored value (void-like → i8)
    fn llty_val(&self, t: &Ty) -> String {
        match t {
            Ty::Void | Ty::Never => "i8".into(),
            _ => self.llty(t),
        }
    }
    fn sizeof(&self, t: &Ty) -> String {
        format!("ptrtoint (ptr getelementptr ({}, ptr null, i32 1) to i64)", self.llty_val(t))
    }

    // ================================================================ module

    fn run(&mut self) -> String {
        let mut types = String::new();
        for (i, s) in self.p.structs.iter().enumerate() {
            let fs: Vec<String> = s.fields.iter().map(|(_, t)| self.llty_val(t)).collect();
            let _ = writeln!(types, "%S{i} = type {{ {} }}", fs.join(", "));
        }
        for (i, g) in self.p.globals.iter().enumerate() {
            let t = self.llty_val(&g.ty);
            let _ = writeln!(self.globals, "@g{i} = internal global {t} zeroinitializer ; {}", g.name);
        }
        // enum name tables
        for (i, e) in self.p.enums.iter().enumerate() {
            let names: Vec<String> = e.variants.iter().map(|v| format!("ptr {}", self.str_const(v))).collect();
            let _ = writeln!(self.globals, "@enum{i}.names = private constant [{} x ptr] [{}]", names.len(), names.join(", "));
        }
        for fid in 0..self.p.funcs.len() {
            self.gen_func(fid);
        }
        // vtables (after functions so helpers get queued)
        for (i, vt) in self.p.vtables.iter().enumerate() {
            let st = Ty::Struct(vt.sid);
            let ts = self.helper(&st, "tostrp");
            let mut entries = vec![format!("ptr @{ts}")];
            for m in &vt.methods {
                entries.push(format!("ptr @f{m}"));
            }
            let _ = writeln!(self.globals, "@vt{i} = private constant [{} x ptr] [{}]", entries.len(), entries.join(", "));
        }
        while let Some((name, ty, kind)) = self.helper_queue.pop() {
            self.gen_helper(&name, &ty, kind);
        }
        // C entry point
        let entry = self.p.entry;
        let mut roots = String::new();
        for (i, gl) in self.p.globals.iter().enumerate() {
            if !no_refs(&gl.ty, self.p) {
                let sz = self.sizeof(&gl.ty);
                let _ = writeln!(roots, "  call void @nova_gc_add_root(ptr @g{i}, i64 {sz})");
            }
        }
        if !roots.is_empty() {
            self.decls.insert("nova_gc_add_root");
        }
        if self.opts.wasm {
            let _ = writeln!(
                self.funcs,
                "define void @nova_start() #100 {{\n  call void @nova_rt_init(i32 0, ptr null)\n{roots}  call void @f{entry}()\n  call void @nova_rt_shutdown()\n  ret void\n}}\nattributes #100 = {{ \"wasm-export-name\"=\"nova_start\" }}"
            );
            for (fid, f) in self.p.funcs.iter().enumerate() {
                if !f.exported {
                    continue;
                }
                let name = f.name.clone();
                let ret = self.llty(&f.ret);
                let ps: Vec<String> = f.params.iter().enumerate().map(|(i, l)| format!("{} %a{i}", self.llty_val(&f.locals[*l].ty))).collect();
                let call = format!("call {ret} @f{fid}({})", ps.join(", "));
                let body = if ret == "void" { format!("  {call}\n  ret void") } else { format!("  %r = {call}\n  ret {ret} %r") };
                let _ = writeln!(
                    self.funcs,
                    "define {ret} @nova_export_{name}({}) #{} {{\n{body}\n}}\nattributes #{} = {{ \"wasm-export-name\"=\"{name}\" }}",
                    ps.join(", "),
                    101 + fid,
                    101 + fid
                );
            }
        } else {
            let _ = writeln!(
                self.funcs,
                "define i32 @main(i32 %argc, ptr %argv) {{\n  call void @nova_rt_init(i32 %argc, ptr %argv)\n{roots}  call void @f{entry}()\n  call void @nova_rt_shutdown()\n  ret i32 0\n}}"
            );
        }
        self.decls.insert("nova_rt_init");
        self.decls.insert("nova_rt_shutdown");
        let mut out = String::new();
        out.push_str("; NovaJS generated LLVM IR\n");
        out.push_str(&types);
        out.push('\n');
        out.push_str(&self.globals);
        out.push_str("@nova_gc_flag = external global i32\n");
        out.push('\n');
        let mut decls: Vec<&&str> = self.decls.iter().collect();
        decls.sort();
        for d in decls {
            let sig = runtime_abi::decl(d);
            let _ = writeln!(out, "{sig}");
        }
        let mut extra: Vec<&String> = self.extra_decls.iter().collect();
        extra.sort();
        for d in extra {
            let _ = writeln!(out, "{d}");
        }
        out.push('\n');
        out.push_str(&self.funcs);
        out.push_str("\n!0 = !{!\"branch_weights\", i32 2000, i32 1}\n!1 = !{!\"branch_weights\", i32 1, i32 2000}\n");
        // TBAA: array headers and array element storage never alias
        out.push_str(
            "!10 = !{!\"nova tbaa\"}\n!11 = !{!\"array.header\", !10, i64 0}\n!12 = !{!11, !11, i64 0}\n!13 = !{!\"array.element\", !10, i64 0}\n!14 = !{!13, !13, i64 0}\n",
        );
        if let Some(d) = self.dbg.as_mut() {
            d.finish(&mut out);
        }
        out
    }

    fn rt(&mut self, name: &'static str) -> &'static str {
        self.decls.insert(name);
        name
    }

    fn str_const(&mut self, s: &str) -> String {
        if let Some(n) = self.strings.get(s) {
            return n.clone();
        }
        let id = self.string_count;
        self.string_count += 1;
        let mut esc = String::new();
        for b in s.bytes() {
            if (0x20..0x7f).contains(&b) && b != b'"' && b != b'\\' {
                esc.push(b as char);
            } else {
                let _ = write!(esc, "\\{b:02X}");
            }
        }
        let _ = writeln!(self.globals, "@.str{id} = private unnamed_addr constant [{} x i8] c\"{esc}\", align 1", s.len());
        let _ = writeln!(self.globals, "@.s{id} = private unnamed_addr constant {{ i64, ptr }} {{ i64 {}, ptr @.str{id} }}", s.len());
        let name = format!("@.s{id}");
        self.strings.insert(s.to_string(), name.clone());
        name
    }

    // ================================================================ fn state helpers

    fn fs(&mut self) -> &mut FnState {
        self.f.as_mut().unwrap()
    }
    fn tmp(&mut self) -> String {
        let f = self.fs();
        f.tmp += 1;
        format!("%t{}", f.tmp)
    }
    fn label(&mut self, hint: &str) -> String {
        let f = self.fs();
        f.label += 1;
        format!("{hint}{}", f.label)
    }
    fn emit(&mut self, s: impl AsRef<str>) {
        if self.fs().terminated {
            let l = self.label("dead");
            let f = self.fs();
            let _ = writeln!(f.body, "{l}:");
            f.terminated = false;
            f.cur = l;
        }
        let f = self.fs();
        f.body.push_str("  ");
        f.body.push_str(s.as_ref());
        if let Some(l) = f.loc {
            let _ = write!(f.body, ", !dbg !{l}");
        }
        f.body.push('\n');
    }
    fn term(&mut self, s: impl AsRef<str>) {
        self.emit(s);
        self.fs().terminated = true;
    }
    fn start_block(&mut self, l: &str) {
        let f = self.fs();
        if !f.terminated {
            let _ = writeln!(f.body, "  br label %{l}");
        }
        let _ = writeln!(f.body, "{l}:");
        f.terminated = false;
        f.cur = l.to_string();
    }
    fn assign(&mut self, rhs: impl AsRef<str>, ty: impl Into<String>) -> V {
        let t = self.tmp();
        self.emit(format!("{t} = {}", rhs.as_ref()));
        V::new(t, ty)
    }
    fn alloca(&mut self, ty: &str) -> String {
        let t = self.tmp();
        let f = self.fs();
        let _ = writeln!(f.allocas, "  {t} = alloca {ty}");
        t
    }
    fn call(&mut self, name: &'static str, ret: &str, args: &[String]) -> V {
        self.rt(name);
        if ret == "void" {
            self.emit(format!("call void @{name}({})", args.join(", ")));
            V::new("", "void")
        } else {
            self.assign(format!("call {ret} @{name}({})", args.join(", ")), ret)
        }
    }
    /// GC safepoint poll (loop back-edges): cheap flag test, cold call.
    pub(crate) fn safepoint(&mut self) {
        if self.fs().terminated {
            return;
        }
        let f = self.assign("load atomic i32, ptr @nova_gc_flag monotonic, align 4", "i32");
        let c = self.assign(format!("icmp ne i32 {}, 0", f.op), "i1");
        let (ls, lc) = (self.label("gc.poll"), self.label("gc.cont"));
        self.term(format!("br i1 {}, label %{ls}, label %{lc}, !prof !1", c.op));
        self.start_block(&ls);
        self.call("nova_gc_safepoint", "void", &[]);
        self.term(format!("br label %{lc}"));
        self.start_block(&lc);
    }

    fn noreturn(&mut self, name: &'static str, args: &[String]) {
        self.rt(name);
        self.emit(format!("call void @{name}({})", args.join(", ")));
        self.term("unreachable");
    }

    // ================================================================ functions

    fn fn_sig(&self, fid: usize) -> (String, Vec<String>) {
        let f = &self.p.funcs[fid];
        let ret = self.llty(&f.ret);
        let mut ps = vec![];
        if f.is_closure {
            ps.push("ptr %env".to_string());
        }
        for (i, p) in f.params.iter().enumerate() {
            let l = &f.locals[*p];
            if l.by_ref {
                ps.push(format!("ptr %p{i}"));
            } else {
                ps.push(format!("{} %p{i}", self.llty_val(&l.ty)));
            }
        }
        (ret, ps)
    }

    fn gen_func(&mut self, fid: usize) {
        let func = &self.p.funcs[fid];
        if fid != self.p.entry && func.locals.is_empty() && func.params.is_empty() && func.body.stmts.is_empty() && func.name == "__placeholder" {
            return;
        }
        let (ret, ps) = self.fn_sig(fid);
        let mut st = FnState {
            body: String::new(),
            allocas: String::new(),
            tmp: 0,
            label: 0,
            terminated: false,
            slots: vec![],
            loops: vec![],
            defer_depth: None,
            ret: func.ret.clone(),
            ovf_label: None,
            fid,
            cur: "start".into(),
            usings: vec![],
            sp: None,
            loc: None,
        };
        // slots
        for (i, l) in func.locals.iter().enumerate() {
            let _ = i;
            st.slots.push(Slot { ptr: String::new(), boxed: l.boxed, by_ref: l.by_ref, ty: l.ty.clone() });
        }
        self.f = Some(st);
        if let Some(d) = self.dbg.as_mut() {
            let shown = if fid == self.p.entry { "main".to_string() } else { func.name.clone() };
            let sp = d.subprogram(&shown, &format!("f{fid}"), func.span);
            let loc = d.location(func.span, sp);
            let f = self.f.as_mut().unwrap();
            f.sp = Some(sp);
            f.loc = Some(loc);
        }
        for i in 0..func.locals.len() {
            let l = &func.locals[i];
            if l.by_ref {
                continue;
            }
            let ty = if l.boxed { "ptr".to_string() } else { self.llty_val(&l.ty) };
            let a = self.alloca(&ty);
            self.fs().slots[i].ptr = a;
        }
        if let (Some(sp), Some(loc)) = (self.fs().sp, self.fs().loc) {
            self.extra_decls.insert("declare void @llvm.dbg.declare(metadata, metadata, metadata)".into());
            for i in 0..func.locals.len() {
                let l = &func.locals[i];
                if l.by_ref || l.name.starts_with('$') || l.ty == Ty::Void {
                    continue;
                }
                let arg = func.params.iter().position(|p| *p == i);
                let d = self.dbg.as_mut().unwrap();
                let ty = d.ty(&l.ty, self.p);
                let var = d.variable(&l.name, sp, func.span, ty, arg);
                let ptr = self.fs().slots[i].ptr.clone();
                let expr = if l.boxed { "!DIExpression(DW_OP_deref)" } else { "!DIExpression()" };
                let f = self.fs();
                let _ = writeln!(f.body, "  call void @llvm.dbg.declare(metadata ptr {ptr}, metadata !{var}, metadata {expr}), !dbg !{loc}");
            }
        }
        // parameters
        for (i, p) in func.params.iter().enumerate() {
            let l = &func.locals[*p];
            if l.by_ref {
                self.fs().slots[*p].ptr = format!("%p{i}");
                continue;
            }
            let v = V::new(format!("%p{i}"), self.llty_val(&l.ty));
            self.init_local(*p, v);
        }
        // captures from environment
        if func.is_closure && !func.captures.is_empty() {
            let env_ty = self.env_type(fid);
            for (i, c) in func.captures.iter().enumerate() {
                let l = &func.locals[*c];
                let gep = self.assign(format!("getelementptr inbounds {env_ty}, ptr %env, i32 0, i32 {i}"), "ptr");
                if l.boxed {
                    let cell = self.assign(format!("load ptr, ptr {}", gep.op), "ptr");
                    let slot = self.fs().slots[*c].ptr.clone();
                    self.emit(format!("store ptr {}, ptr {slot}", cell.op));
                } else {
                    let t = self.llty_val(&l.ty);
                    let v = self.assign(format!("load {t}, ptr {}", gep.op), t.clone());
                    let slot = self.fs().slots[*c].ptr.clone();
                    self.emit(format!("store {}, ptr {slot}", v.s()));
                }
            }
        }
        if func.has_defer {
            let d = self.call("nova_defer_depth", "i64", &[]);
            self.fs().defer_depth = Some(d.op);
        }
        let body = func.body.clone();
        self.block(&body);
        // implicit return
        if !self.fs().terminated {
            if func.ret == Ty::Void || func.ret == Ty::Never {
                self.ret(None);
            } else {
                self.term("unreachable");
            }
        }
        if let Some(l) = self.fs().ovf_label.clone() {
            let f = self.fs();
            let _ = writeln!(f.body, "{l}:");
            f.terminated = false;
            self.noreturn("nova_overflow_fail", &[]);
        }
        let st = self.f.take().unwrap();
        let linkage = if fid == self.p.entry { "" } else { "internal " };
        let dbg = st.sp.map(|s| format!(" !dbg !{s}")).unwrap_or_default();
        let br = st.loc.map(|l| format!(", !dbg !{l}")).unwrap_or_default();
        let _ =
            writeln!(self.funcs, "; {}\ndefine {linkage}{ret} @f{fid}({}){dbg} {{\nentry:\n{}  br label %start{br}\nstart:\n{}}}\n", func.name, ps.join(", "), st.allocas, st.body);
    }

    fn env_type(&self, fid: usize) -> String {
        let f = &self.p.funcs[fid];
        let ts: Vec<String> = f.captures.iter().map(|c| if f.locals[*c].boxed { "ptr".into() } else { self.llty_val(&f.locals[*c].ty) }).collect();
        format!("{{ {} }}", ts.join(", "))
    }

    fn init_local(&mut self, l: usize, v: V) {
        let slot = self.fs().slots[l].clone();
        if slot.boxed {
            let size = self.sizeof(&slot.ty);
            let cell = self.call("nova_alloc", "ptr", &[format!("i64 {size}")]);
            self.emit(format!("store {}, ptr {}", v.s(), cell.op));
            self.emit(format!("store ptr {}, ptr {}", cell.op, slot.ptr));
        } else {
            self.emit(format!("store {}, ptr {}", v.s(), slot.ptr));
        }
    }

    fn local_addr(&mut self, l: usize) -> String {
        let slot = self.fs().slots[l].clone();
        if slot.by_ref {
            slot.ptr
        } else if slot.boxed {
            self.assign(format!("load ptr, ptr {}", slot.ptr), "ptr").op
        } else {
            slot.ptr
        }
    }

    fn ret(&mut self, v: Option<V>) {
        if let Some(d) = self.fs().defer_depth.clone() {
            self.call("nova_defer_run", "void", &[format!("i64 {d}")]);
        }
        match v {
            Some(v) if v.ty != "void" => self.term(format!("ret {}", v.s())),
            _ => {
                let r = self.fs().ret.clone();
                if r == Ty::Void || r == Ty::Never {
                    self.term("ret void");
                } else {
                    let z = self.zero(&r);
                    self.term(format!("ret {}", z.s()));
                }
            }
        }
    }

    // ================================================================ statements

    fn block(&mut self, b: &Block) {
        for s in &b.stmts {
            self.stmt(s);
        }
    }

    fn stmt(&mut self, s: &Stmt) {
        match s {
            Stmt::Let(l, e) => {
                let v = self.expr(e);
                let v = self.materialize(v, &e.ty);
                self.init_local(*l, v);
            }
            Stmt::Assign(p, e) => {
                let v = self.expr(e);
                let v = self.materialize(v, &e.ty);
                let (addr, _) = self.place_addr(p);
                let tag = if rooted_in_element(p) { ", !tbaa !14" } else { "" };
                self.emit(format!("store {}, ptr {addr}{tag}", v.s()));
            }
            Stmt::Expr(e) => {
                self.expr(e);
            }
            Stmt::If(c, a, b) => {
                let cv = self.expr(c);
                let (lt, le, lend) = (self.label("then"), self.label("else"), self.label("endif"));
                self.term(format!("br i1 {}, label %{lt}, label %{}", cv.op, if b.is_some() { &le } else { &lend }));
                self.start_block(&lt);
                self.block(a);
                if !self.fs().terminated {
                    self.term(format!("br label %{lend}"));
                }
                if let Some(b) = b {
                    self.start_block(&le);
                    self.block(b);
                    if !self.fs().terminated {
                        self.term(format!("br label %{lend}"));
                    }
                }
                self.start_block(&lend);
            }
            Stmt::Loop { cond, body, post } => {
                let (lc, lb, lp, le) = (self.label("loop.cond"), self.label("loop.body"), self.label("loop.post"), self.label("loop.end"));
                self.start_block(&lc);
                match cond {
                    Some(c) => {
                        let cv = self.expr(c);
                        self.term(format!("br i1 {}, label %{lb}, label %{le}", cv.op));
                    }
                    None => self.term(format!("br label %{lb}")),
                }
                self.start_block(&lb);
                let ud = self.fs().usings.len();
                self.fs().loops.push((le.clone(), lp.clone(), ud));
                self.block(body);
                self.fs().loops.pop();
                self.start_block(&lp);
                if let Some(p) = post {
                    self.block(p);
                }
                // loops that make no calls cannot allocate: skip the poll
                if nova_sema::opt::block_has_call(body) || post.as_ref().is_some_and(nova_sema::opt::block_has_call) {
                    self.safepoint();
                }
                self.term(format!("br label %{lc}"));
                self.start_block(&le);
            }
            Stmt::ChanLoop { chan, var, body } => {
                let ch = self.expr(chan);
                let okp = self.alloca("i8");
                let (lc, lb, le) = (self.label("chan.cond"), self.label("chan.body"), self.label("chan.end"));
                self.start_block(&lc);
                let raw = self.call("nova_chan_recv2", "i64", &[format!("ptr {}", ch.op), format!("ptr {okp}")]);
                let ok = self.assign(format!("load i8, ptr {okp}"), "i8");
                let okb = self.assign(format!("icmp ne i8 {}, 0", ok.op), "i1");
                self.term(format!("br i1 {}, label %{lb}, label %{le}", okb.op));
                self.start_block(&lb);
                let et = self.p.funcs[self.fs().fid].locals[*var].ty.clone();
                let v = self.from_i64(raw, &et);
                self.init_local(*var, v);
                let ud = self.fs().usings.len();
                self.fs().loops.push((le.clone(), lc.clone(), ud));
                self.block(body);
                self.fs().loops.pop();
                self.safepoint();
                self.term(format!("br label %{lc}"));
                self.start_block(&le);
            }
            Stmt::Return(e) => {
                let v = e.as_ref().map(|e| {
                    let v = self.expr(e);
                    self.materialize(v, &e.ty)
                });
                self.ret(v);
            }
            Stmt::Break | Stmt::Continue => {
                let (lb, lc, depth) = self.fs().loops.last().unwrap().clone();
                // leaving `using` blocks opened inside the loop: run their cleanups
                if self.fs().usings.len() > depth {
                    let d = self.fs().usings[depth].clone();
                    self.call("nova_defer_run", "void", &[format!("i64 {d}")]);
                }
                let l = if matches!(s, Stmt::Break) { lb } else { lc };
                self.term(format!("br label %{l}"));
            }
            Stmt::Defer(e) => {
                let c = self.expr(e);
                self.call("nova_defer_push", "void", &[format!("ptr {}", c.op)]);
            }
            Stmt::Spawn(e) => {
                let c = self.expr(e);
                self.call("nova_spawn", "void", &[format!("ptr {}", c.op)]);
            }
            Stmt::Group(b) => {
                let g = self.call("nova_group_begin", "i64", &[]);
                self.block(b);
                self.call("nova_group_end", "void", &[format!("i64 {}", g.op)]);
            }
            Stmt::Block(b) => self.block(b),
            Stmt::Loc(span) => {
                if let Some(sp) = self.fs().sp {
                    let l = self.dbg.as_mut().unwrap().location(*span, sp);
                    self.fs().loc = Some(l);
                }
            }
            Stmt::Using { close, body } => {
                let d = self.call("nova_defer_depth", "i64", &[]);
                let c = self.expr(close);
                self.call("nova_defer_push", "void", &[format!("ptr {}", c.op)]);
                self.fs().usings.push(d.op.clone());
                self.block(body);
                self.fs().usings.pop();
                if !self.fs().terminated {
                    self.call("nova_defer_run", "void", &[format!("i64 {}", d.op)]);
                }
            }
        }
    }

    /// Never/void-typed expression values used where a value is required.
    fn materialize(&mut self, v: V, ty: &Ty) -> V {
        if v.ty == "void" && *ty != Ty::Void {
            return self.zero(ty);
        }
        if v.ty == "void" {
            return V::new("0", "i8");
        }
        v
    }

    // ================================================================ places

    fn place_ty(&self, p: &Place) -> Ty {
        let f = &self.p.funcs[self.f.as_ref().unwrap().fid];
        match p {
            Place::Local(l) => f.locals[*l].ty.clone(),
            Place::Global(g) => self.p.globals[*g].ty.clone(),
            Place::Field(inner, i) => match self.place_ty(inner) {
                Ty::Struct(s) => self.p.structs[s].fields[*i].1.clone(),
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

    fn place_addr(&mut self, p: &Place) -> (String, Ty) {
        let ty = self.place_ty(p);
        let a = match p {
            Place::Local(l) => self.local_addr(*l),
            Place::Global(g) => format!("@g{g}"),
            Place::Field(inner, i) => {
                let it = self.place_ty(inner);
                let (ia, _) = self.place_addr(inner);
                let st = self.llty(&it);
                self.assign(format!("getelementptr inbounds {st}, ptr {ia}, i32 0, i32 {i}"), "ptr").op
            }
            Place::Index(a, i) => {
                let av = self.expr(a);
                let iv = self.expr(i);
                self.elem_addr(&av, &iv, &ty)
            }
            Place::MapEntry(m, k) => {
                let mv = self.expr(m);
                let kv = self.expr(k);
                self.map_slot(&mv, &kv, &k.ty)
            }
            Place::Deref(e) => {
                let v = self.expr(e);
                let t = self.llty_val(&e.ty);
                let a = self.alloca(&t);
                self.emit(format!("store {}, ptr {a}", v.s()));
                a
            }
        };
        (a, ty)
    }

    /// bounds-checked element address
    fn elem_addr(&mut self, arr: &V, idx: &V, et: &Ty) -> String {
        let lenp = arr.op.clone();
        let len = self.assign(format!("load i64, ptr {lenp}, !tbaa !12"), "i64");
        let ok = self.assign(format!("icmp ult i64 {}, {}", idx.op, len.op), "i1");
        let (lok, lbad) = (self.label("inb"), self.label("oob"));
        self.term(format!("br i1 {}, label %{lok}, label %{lbad}, !prof !0", ok.op));
        self.start_block(&lbad);
        self.noreturn("nova_bounds_fail", &[format!("i64 {}", idx.op), format!("i64 {}", len.op)]);
        self.start_block(&lok);
        let dp = self.assign(format!("getelementptr inbounds {{ i64, i64, ptr, i64 }}, ptr {}, i32 0, i32 2", arr.op), "ptr");
        let data = self.assign(format!("load ptr, ptr {}, !tbaa !12", dp.op), "ptr");
        let t = self.llty_val(et);
        self.assign(format!("getelementptr inbounds {t}, ptr {}, i64 {}", data.op, idx.op), "ptr").op
    }

    fn map_key_kind(t: &Ty) -> u32 {
        if *t == Ty::Str {
            1
        } else {
            0
        }
    }

    fn key_i64(&mut self, k: &V, t: &Ty) -> String {
        match t {
            Ty::Int(i) if i.bits() < 64 => {
                let ext = if i.signed() { "sext" } else { "zext" };
                self.assign(format!("{ext} {} to i64", k.s()), "i64").op
            }
            Ty::Bool => self.assign(format!("zext i1 {} to i64", k.op), "i64").op,
            _ => k.op.clone(),
        }
    }

    fn map_slot(&mut self, m: &V, k: &V, kt: &Ty) -> String {
        if Self::map_key_kind(kt) == 1 {
            self.call("nova_map_slot_s", "ptr", &[format!("ptr {}", m.op), format!("ptr {}", k.op)]).op
        } else {
            let ki = self.key_i64(k, kt);
            self.call("nova_map_slot_i", "ptr", &[format!("ptr {}", m.op), format!("i64 {ki}")]).op
        }
    }

    // ================================================================ values

    fn zero(&mut self, t: &Ty) -> V {
        let lt = self.llty_val(t);
        match t {
            Ty::Int(_) | Ty::Enum(_) => V::new("0", lt),
            Ty::F32 | Ty::F64 => V::new("0.0", lt),
            Ty::Bool => V::new("false", "i1"),
            Ty::Array(et) => {
                let sz = self.sizeof(et);
                let ns = no_refs(et, self.p) as i32;
                self.call("nova_array_new", "ptr", &[format!("i64 {sz}"), "i64 0".into(), format!("i32 {ns}")])
            }
            Ty::Map(k, v) => {
                let sz = self.sizeof(v);
                let kk = Self::map_key_kind(k);
                self.call("nova_map_new", "ptr", &[format!("i32 {kk}"), format!("i64 {sz}")])
            }
            Ty::Struct(s) => {
                let fields = self.p.structs[*s].fields.clone();
                if fields.iter().all(|(_, t)| !needs_alloc_zero(t, self.p)) {
                    return V::new("zeroinitializer", lt);
                }
                let mut cur = V::new("undef", lt.clone());
                for (i, (_, ft)) in fields.iter().enumerate() {
                    let z = self.zero(ft);
                    cur = self.assign(format!("insertvalue {} {}, {}, {i}", lt, cur.op, z.s()), lt.clone());
                }
                cur
            }
            Ty::Tuple(ts) => {
                if ts.iter().all(|t| !needs_alloc_zero(t, self.p)) {
                    return V::new("zeroinitializer", lt);
                }
                let mut cur = V::new("undef", lt.clone());
                for (i, ft) in ts.clone().iter().enumerate() {
                    let z = self.zero(ft);
                    cur = self.assign(format!("insertvalue {} {}, {}, {i}", lt, cur.op, z.s()), lt.clone());
                }
                cur
            }
            Ty::Optional(_) | Ty::Iface(_) => V::new("zeroinitializer", lt),
            Ty::Void | Ty::Never => V::new("0", "i8"),
            _ => V::new("null", lt),
        }
    }

    fn expr(&mut self, e: &Expr) -> V {
        let lt = self.llty_val(&e.ty);
        match &e.kind {
            ExprKind::Int(v) => {
                if let Ty::Int(k) = &e.ty {
                    let bits = k.bits();
                    let masked = if bits == 64 { *v as i64 as i128 } else { *v };
                    V::new(format!("{masked}"), format!("i{bits}"))
                } else if e.ty.is_float() {
                    V::new(float_hex(*v as f64), lt)
                } else {
                    V::new(format!("{}", *v as i64), "i64")
                }
            }
            ExprKind::Float(v) => {
                let v = if e.ty == Ty::F32 { (*v as f32) as f64 } else { *v };
                V::new(float_hex(v), lt)
            }
            ExprKind::Bool(b) => V::new(if *b { "true" } else { "false" }, "i1"),
            ExprKind::Str(s) => V::new(self.str_const(s), "ptr"),
            ExprKind::Zero => self.zero(&e.ty),
            ExprKind::Local(l) => {
                let a = self.local_addr(*l);
                if e.ty == Ty::Void {
                    return V::new("0", "i8");
                }
                self.assign(format!("load {lt}, ptr {a}"), lt.clone())
            }
            ExprKind::Global(g) => self.assign(format!("load {lt}, ptr @g{g}"), lt.clone()),
            ExprKind::FuncRef(fid) => V::new(self.static_closure(*fid), "ptr"),
            ExprKind::MakeClosure { func, captures } => self.make_closure(*func, captures),
            ExprKind::Call(c, args) => self.call_expr(c, args, &e.ty),
            ExprKind::MethodCall(fid, place, args) => {
                let (addr, _) = self.place_addr(place);
                let mut a = vec![format!("ptr {addr}")];
                for x in args {
                    let v = self.expr(x);
                    let v = self.materialize(v, &x.ty);
                    a.push(v.s());
                }
                let rt = self.llty(&e.ty);
                self.direct_call(*fid, &rt, a, &e.ty)
            }
            ExprKind::Unary(op, x) => {
                let v = self.expr(x);
                match op {
                    UnaryOp::Not => self.assign(format!("xor i1 {}, true", v.op), "i1"),
                    UnaryOp::BitNot => self.assign(format!("xor {}, -1", v.s()), v.ty.clone()),
                    UnaryOp::Neg => {
                        if x.ty.is_float() {
                            self.assign(format!("fneg {}", v.s()), v.ty.clone())
                        } else {
                            let z = V::new("0", v.ty.clone());
                            self.int_arith(ArithOp::Sub, z, v, &x.ty)
                        }
                    }
                }
            }
            ExprKind::Arith(op, a, b) => {
                let x = self.expr(a);
                let y = self.expr(b);
                if a.ty.is_float() {
                    let ins = match op {
                        ArithOp::Add => "fadd",
                        ArithOp::Sub => "fsub",
                        ArithOp::Mul => "fmul",
                        ArithOp::Div => "fdiv",
                        ArithOp::Rem => "frem",
                        _ => "fadd",
                    };
                    self.assign(format!("{ins} {}, {}", x.s(), y.op), x.ty.clone())
                } else {
                    self.int_arith(*op, x, y, &a.ty)
                }
            }
            ExprKind::Cmp(op, a, b) => {
                let x = self.expr(a);
                let y = self.expr(b);
                self.compare(*op, x, y, &a.ty)
            }
            ExprKind::LogicAnd(a, b) | ExprKind::LogicOr(a, b) => {
                let is_and = matches!(e.kind, ExprKind::LogicAnd(..));
                let x = self.expr(a);
                let from = self.cur_label();
                let (lr, lend) = (self.label("sc.rhs"), self.label("sc.end"));
                if is_and {
                    self.term(format!("br i1 {}, label %{lr}, label %{lend}", x.op));
                } else {
                    self.term(format!("br i1 {}, label %{lend}, label %{lr}", x.op));
                }
                self.start_block(&lr);
                let y = self.expr(b);
                let from_r = self.cur_label();
                self.term(format!("br label %{lend}"));
                self.start_block(&lend);
                let short = if is_and { "false" } else { "true" };
                self.assign(format!("phi i1 [ {short}, %{from} ], [ {}, %{from_r} ]", y.op), "i1")
            }
            ExprKind::If(c, a, b) => {
                let cv = self.expr(c);
                let (lt_, le, lend) = (self.label("ift"), self.label("iff"), self.label("ifend"));
                self.term(format!("br i1 {}, label %{lt_}, label %{le}", cv.op));
                self.start_block(&lt_);
                let x = self.expr(a);
                let x = self.materialize(x, &e.ty);
                let fa = self.cur_label();
                let ta = self.fs().terminated;
                if !ta {
                    self.term(format!("br label %{lend}"));
                }
                self.start_block(&le);
                let y = self.expr(b);
                let y = self.materialize(y, &e.ty);
                let fb = self.cur_label();
                let tb = self.fs().terminated;
                if !tb {
                    self.term(format!("br label %{lend}"));
                }
                self.start_block(&lend);
                if e.ty == Ty::Void || e.ty == Ty::Never {
                    return V::new("", "void");
                }
                let mut incoming = vec![];
                if !ta {
                    incoming.push(format!("[ {}, %{fa} ]", x.op));
                }
                if !tb {
                    incoming.push(format!("[ {}, %{fb} ]", y.op));
                }
                if incoming.is_empty() {
                    self.term("unreachable");
                    return self.zero(&e.ty);
                }
                self.assign(format!("phi {lt} {}", incoming.join(", ")), lt.clone())
            }
            ExprKind::Seq(stmts, r) => {
                for s in stmts {
                    self.stmt(s);
                }
                self.expr(r)
            }
            ExprKind::StructLit(fields) | ExprKind::TupleLit(fields) => {
                let mut cur = V::new("undef", lt.clone());
                for (i, f) in fields.iter().enumerate() {
                    let v = self.expr(f);
                    let v = self.materialize(v, &f.ty);
                    cur = self.assign(format!("insertvalue {lt} {}, {}, {i}", cur.op, v.s()), lt.clone());
                }
                cur
            }
            ExprKind::Field(x, i) | ExprKind::TupleGet(x, i) => {
                let v = self.expr(x);
                self.assign(format!("extractvalue {}, {i}", v.s()), lt.clone())
            }
            ExprKind::ArrayLit(items) => {
                let et = match &e.ty {
                    Ty::Array(t) => (**t).clone(),
                    _ => Ty::Never,
                };
                let sz = self.sizeof(&et);
                let ns = no_refs(&et, self.p) as i32;
                let arr = self.call("nova_array_new", "ptr", &[format!("i64 {sz}"), format!("i64 {}", items.len()), format!("i32 {ns}")]);
                if !items.is_empty() {
                    let dp = self.assign(format!("getelementptr inbounds {{ i64, i64, ptr, i64 }}, ptr {}, i32 0, i32 2", arr.op), "ptr");
                    let data = self.assign(format!("load ptr, ptr {}", dp.op), "ptr");
                    let elt = self.llty_val(&et);
                    for (i, it) in items.iter().enumerate() {
                        let v = self.expr(it);
                        let v = self.materialize(v, &it.ty);
                        let p = self.assign(format!("getelementptr inbounds {elt}, ptr {}, i64 {i}", data.op), "ptr");
                        self.emit(format!("store {}, ptr {}", v.s(), p.op));
                    }
                }
                arr
            }
            ExprKind::Index(a, i) => {
                let av = self.expr(a);
                let iv = self.expr(i);
                let addr = self.elem_addr(&av, &iv, &e.ty);
                self.assign(format!("load {lt}, ptr {addr}, !tbaa !14"), lt.clone())
            }
            ExprKind::Cast(x) => {
                let v = self.expr(x);
                self.cast(v, &x.ty, &e.ty)
            }
            ExprKind::Some(x) => {
                let v = self.expr(x);
                let v = self.materialize(v, &x.ty);
                let a = self.assign(format!("insertvalue {lt} undef, i1 true, 0"), lt.clone());
                self.assign(format!("insertvalue {lt} {}, {}, 1", a.op, v.s()), lt.clone())
            }
            ExprKind::IsSome(x) => {
                let v = self.expr(x);
                self.assign(format!("extractvalue {}, 0", v.s()), "i1")
            }
            ExprKind::Unwrap(x) => {
                let v = self.expr(x);
                let has = self.assign(format!("extractvalue {}, 0", v.s()), "i1");
                let (lok, lbad) = (self.label("unw.ok"), self.label("unw.nil"));
                self.term(format!("br i1 {}, label %{lok}, label %{lbad}", has.op));
                self.start_block(&lbad);
                self.noreturn("nova_unwrap_fail", &[]);
                self.start_block(&lok);
                self.assign(format!("extractvalue {}, 1", v.s()), lt.clone())
            }
            ExprKind::Coalesce(a, b) => {
                let v = self.expr(a);
                let has = self.assign(format!("extractvalue {}, 0", v.s()), "i1");
                let inner = self.assign(format!("extractvalue {}, 1", v.s()), lt.clone());
                let from = self.cur_label();
                let (lb, lend) = (self.label("coal.b"), self.label("coal.end"));
                self.term(format!("br i1 {}, label %{lend}, label %{lb}", has.op));
                self.start_block(&lb);
                let y = self.expr(b);
                let fb = self.cur_label();
                self.term(format!("br label %{lend}"));
                self.start_block(&lend);
                self.assign(format!("phi {lt} [ {}, %{from} ], [ {}, %{fb} ]", inner.op, y.op), lt.clone())
            }
            ExprKind::IsNull(x) => {
                let v = self.expr(x);
                self.assign(format!("icmp eq ptr {}, null", v.op), "i1")
            }
            ExprKind::ToIface(x, vt) => {
                let v = self.expr(x);
                let size = self.sizeof(&x.ty);
                let data = self.call("nova_alloc", "ptr", &[format!("i64 {size}")]);
                self.emit(format!("store {}, ptr {}", v.s(), data.op));
                let a = self.assign(format!("insertvalue {{ ptr, ptr }} undef, ptr {}, 0", data.op), "{ ptr, ptr }");
                self.assign(format!("insertvalue {{ ptr, ptr }} {}, ptr @vt{vt}, 1", a.op), "{ ptr, ptr }")
            }
            ExprKind::ChanNew(cap) => {
                let c = match cap {
                    Some(c) => self.expr(c).op,
                    None => "0".into(),
                };
                self.call("nova_chan_new", "ptr", &[format!("i64 {c}")])
            }
            ExprKind::Accelerate { mode, body } => {
                self.call("nova_accel_push", "void", &[format!("i32 {mode}")]);
                let v = self.expr(body);
                self.call("nova_accel_pop", "void", &[]);
                v
            }
            ExprKind::EnumVal(i) => V::new(format!("{i}"), "i64"),
        }
    }

    fn cur_label(&mut self) -> String {
        let f = self.fs();
        if f.terminated {
            return "unreachable".into();
        }
        f.cur.clone()
    }

    fn int_arith(&mut self, op: ArithOp, x: V, y: V, t: &Ty) -> V {
        let (signed, bits) = match t {
            Ty::Int(k) => (k.signed(), k.bits()),
            _ => (true, 64),
        };
        let ity = format!("i{bits}");
        match op {
            ArithOp::Add | ArithOp::Sub | ArithOp::Mul if self.opts.checked_arith => {
                let n = match op {
                    ArithOp::Add => "add",
                    ArithOp::Sub => "sub",
                    _ => "mul",
                };
                let intr = format!("llvm.{}{n}.with.overflow.{ity}", if signed { "s" } else { "u" });
                self.extra_decls.insert(format!("declare {{ {ity}, i1 }} @{intr}({ity}, {ity})"));
                let r = self.assign(format!("call {{ {ity}, i1 }} @{intr}({ity} {}, {ity} {})", x.op, y.op), format!("{{ {ity}, i1 }}"));
                let v = self.assign(format!("extractvalue {{ {ity}, i1 }} {}, 0", r.op), ity.clone());
                let o = self.assign(format!("extractvalue {{ {ity}, i1 }} {}, 1", r.op), "i1");
                let ovf = match self.fs().ovf_label.clone() {
                    Some(l) => l,
                    None => {
                        let l = self.label("overflow");
                        self.fs().ovf_label = Some(l.clone());
                        l
                    }
                };
                let ok = self.label("noovf");
                self.term(format!("br i1 {}, label %{ovf}, label %{ok}, !prof !1", o.op));
                self.start_block(&ok);
                v
            }
            ArithOp::Add => self.assign(format!("add {ity} {}, {}", x.op, y.op), ity),
            ArithOp::Sub => self.assign(format!("sub {ity} {}, {}", x.op, y.op), ity),
            ArithOp::Mul => self.assign(format!("mul {ity} {}, {}", x.op, y.op), ity),
            ArithOp::Div | ArithOp::Rem => {
                let z = self.assign(format!("icmp eq {ity} {}, 0", y.op), "i1");
                let (lok, lbad) = (self.label("div.ok"), self.label("div.zero"));
                self.term(format!("br i1 {}, label %{lbad}, label %{lok}, !prof !1", z.op));
                self.start_block(&lbad);
                self.noreturn("nova_divzero_fail", &[]);
                self.start_block(&lok);
                if signed {
                    // MIN / -1 overflows
                    let min = -(1i128 << (bits - 1));
                    let a = self.assign(format!("icmp eq {ity} {}, {min}", x.op), "i1");
                    let b = self.assign(format!("icmp eq {ity} {}, -1", y.op), "i1");
                    let both = self.assign(format!("and i1 {}, {}", a.op, b.op), "i1");
                    if op == ArithOp::Div {
                        let ovf = match self.fs().ovf_label.clone() {
                            Some(l) => l,
                            None => {
                                let l = self.label("overflow");
                                self.fs().ovf_label = Some(l.clone());
                                l
                            }
                        };
                        let ok2 = self.label("div.ok");
                        self.term(format!("br i1 {}, label %{ovf}, label %{ok2}, !prof !1", both.op));
                        self.start_block(&ok2);
                        self.assign(format!("sdiv {ity} {}, {}", x.op, y.op), ity)
                    } else {
                        // MIN % -1 == 0; avoid UB by substituting divisor 1
                        let d = self.assign(format!("select i1 {}, {ity} 1, {ity} {}", both.op, y.op), ity.clone());
                        self.assign(format!("srem {ity} {}, {}", x.op, d.op), ity)
                    }
                } else {
                    let ins = if op == ArithOp::Div { "udiv" } else { "urem" };
                    self.assign(format!("{ins} {ity} {}, {}", x.op, y.op), ity)
                }
            }
            ArithOp::And => self.assign(format!("and {ity} {}, {}", x.op, y.op), ity),
            ArithOp::Or => self.assign(format!("or {ity} {}, {}", x.op, y.op), ity),
            ArithOp::Xor => self.assign(format!("xor {ity} {}, {}", x.op, y.op), ity),
            ArithOp::Shl | ArithOp::Shr => {
                // Go semantics: shifting by >= width yields 0 (or sign fill)
                let big = self.assign(format!("icmp uge {ity} {}, {bits}", y.op), "i1");
                let amt = self.assign(format!("select i1 {}, {ity} {}, {ity} {}", big.op, bits - 1, y.op), ity.clone());
                if op == ArithOp::Shl {
                    let s = self.assign(format!("shl {ity} {}, {}", x.op, amt.op), ity.clone());
                    self.assign(format!("select i1 {}, {ity} 0, {ity} {}", big.op, s.op), ity)
                } else if signed {
                    self.assign(format!("ashr {ity} {}, {}", x.op, amt.op), ity)
                } else {
                    let s = self.assign(format!("lshr {ity} {}, {}", x.op, amt.op), ity.clone());
                    self.assign(format!("select i1 {}, {ity} 0, {ity} {}", big.op, s.op), ity)
                }
            }
        }
    }

    fn compare(&mut self, op: CmpOp, x: V, y: V, t: &Ty) -> V {
        match t {
            Ty::F32 | Ty::F64 => {
                let p = match op {
                    CmpOp::Eq => "oeq",
                    CmpOp::Ne => "une",
                    CmpOp::Lt => "olt",
                    CmpOp::Le => "ole",
                    CmpOp::Gt => "ogt",
                    CmpOp::Ge => "oge",
                };
                self.assign(format!("fcmp {p} {}, {}", x.s(), y.op), "i1")
            }
            Ty::Str => {
                if matches!(op, CmpOp::Eq | CmpOp::Ne) {
                    let r = self.call("nova_str_eq", "i1", &[format!("ptr {}", x.op), format!("ptr {}", y.op)]);
                    if op == CmpOp::Ne {
                        return self.assign(format!("xor i1 {}, true", r.op), "i1");
                    }
                    return r;
                }
                let c = self.call("nova_str_cmp", "i32", &[format!("ptr {}", x.op), format!("ptr {}", y.op)]);
                let p = match op {
                    CmpOp::Lt => "slt",
                    CmpOp::Le => "sle",
                    CmpOp::Gt => "sgt",
                    _ => "sge",
                };
                self.assign(format!("icmp {p} i32 {}, 0", c.op), "i1")
            }
            _ => {
                let signed = match t {
                    Ty::Int(k) => k.signed(),
                    _ => true,
                };
                let p = match (op, signed) {
                    (CmpOp::Eq, _) => "eq",
                    (CmpOp::Ne, _) => "ne",
                    (CmpOp::Lt, true) => "slt",
                    (CmpOp::Le, true) => "sle",
                    (CmpOp::Gt, true) => "sgt",
                    (CmpOp::Ge, true) => "sge",
                    (CmpOp::Lt, false) => "ult",
                    (CmpOp::Le, false) => "ule",
                    (CmpOp::Gt, false) => "ugt",
                    (CmpOp::Ge, false) => "uge",
                };
                self.assign(format!("icmp {p} {}, {}", x.s(), y.op), "i1")
            }
        }
    }

    fn cast(&mut self, v: V, from: &Ty, to: &Ty) -> V {
        let lt = self.llty_val(to);
        if from == to {
            return v;
        }
        match (from, to) {
            (Ty::Int(a), Ty::Int(b)) => {
                if a.bits() == b.bits() {
                    V::new(v.op, lt)
                } else if a.bits() > b.bits() {
                    self.assign(format!("trunc {} to {lt}", v.s()), lt.clone())
                } else {
                    let ext = if a.signed() { "sext" } else { "zext" };
                    self.assign(format!("{ext} {} to {lt}", v.s()), lt.clone())
                }
            }
            (Ty::Enum(_), Ty::Int(b)) => {
                if b.bits() == 64 {
                    V::new(v.op, lt)
                } else {
                    self.assign(format!("trunc {} to {lt}", v.s()), lt.clone())
                }
            }
            (Ty::Bool, Ty::Int(_)) => self.assign(format!("zext {} to {lt}", v.s()), lt.clone()),
            (Ty::Int(a), Ty::F32 | Ty::F64) => {
                let ins = if a.signed() { "sitofp" } else { "uitofp" };
                self.assign(format!("{ins} {} to {lt}", v.s()), lt.clone())
            }
            (Ty::F32 | Ty::F64, Ty::Int(b)) => {
                let s = if b.signed() { "s" } else { "u" };
                let ft = &v.ty;
                let fname = if ft == "double" { "f64" } else { "f32" };
                let intr = format!("llvm.fpto{s}i.sat.{lt}.{fname}");
                self.extra_decls.insert(format!("declare {lt} @{intr}({ft})"));
                self.assign(format!("call {lt} @{intr}({})", v.s()), lt.clone())
            }
            (Ty::F32, Ty::F64) => self.assign(format!("fpext {} to double", v.s()), lt.clone()),
            (Ty::F64, Ty::F32) => self.assign(format!("fptrunc {} to float", v.s()), lt.clone()),
            _ => v,
        }
    }

    // ================================================================ closures & calls

    fn static_closure(&mut self, fid: usize) -> String {
        if self.clo_globals.insert(fid) {
            let f = &self.p.funcs[fid];
            let ret = self.llty(&f.ret);
            let mut ps = vec!["ptr %env".to_string()];
            let mut args = vec![];
            for (i, p) in f.params.iter().enumerate() {
                let t = self.llty_val(&f.locals[*p].ty);
                ps.push(format!("{t} %a{i}"));
                args.push(format!("{t} %a{i}"));
            }
            let call = format!("call {ret} @f{fid}({})", args.join(", "));
            let body = if ret == "void" { format!("  {call}\n  ret void") } else { format!("  %r = {call}\n  ret {ret} %r") };
            let _ = writeln!(self.funcs, "define internal {ret} @f{fid}.thunk({}) {{\n{body}\n}}\n", ps.join(", "));
            let _ = writeln!(self.globals, "@f{fid}.clo = private constant {{ ptr, ptr }} {{ ptr @f{fid}.thunk, ptr null }}");
        }
        format!("@f{fid}.clo")
    }

    fn make_closure(&mut self, fid: usize, caps: &[usize]) -> V {
        if caps.is_empty() {
            if self.clo_globals.insert(usize::MAX - fid) {
                let _ = writeln!(self.globals, "@f{fid}.sclo = private constant {{ ptr, ptr }} {{ ptr @f{fid}, ptr null }}");
            }
            return V::new(format!("@f{fid}.sclo"), "ptr");
        }
        let env_ty = self.env_type(fid);
        let size = format!("ptrtoint (ptr getelementptr ({env_ty}, ptr null, i32 1) to i64)");
        let env = self.call("nova_alloc", "ptr", &[format!("i64 {size}")]);
        let inner = &self.p.funcs[fid];
        for (i, outer) in caps.iter().enumerate() {
            let inner_local = inner.captures[i];
            let boxed = inner.locals[inner_local].boxed;
            let slot = self.fs().slots[*outer].clone();
            let gep = self.assign(format!("getelementptr inbounds {env_ty}, ptr {}, i32 0, i32 {i}", env.op), "ptr");
            if boxed {
                // pass the heap cell
                let cell = if slot.boxed { self.assign(format!("load ptr, ptr {}", slot.ptr), "ptr").op } else { slot.ptr.clone() };
                self.emit(format!("store ptr {cell}, ptr {}", gep.op));
            } else {
                let t = self.llty_val(&slot.ty);
                let a = self.local_addr(*outer);
                let v = self.assign(format!("load {t}, ptr {a}"), t.clone());
                self.emit(format!("store {}, ptr {}", v.s(), gep.op));
            }
        }
        let clo = self.call("nova_alloc", "ptr", &["i64 16".into()]);
        self.emit(format!("store ptr @f{fid}, ptr {}", clo.op));
        let ep = self.assign(format!("getelementptr inbounds {{ ptr, ptr }}, ptr {}, i32 0, i32 1", clo.op), "ptr");
        self.emit(format!("store ptr {}, ptr {}", env.op, ep.op));
        clo
    }

    fn direct_call(&mut self, fid: usize, rt: &str, args: Vec<String>, ty: &Ty) -> V {
        let c = format!("call {rt} @f{fid}({})", args.join(", "));
        if rt == "void" {
            self.emit(c);
            if *ty == Ty::Never {
                self.term("unreachable");
            }
            V::new("", "void")
        } else {
            self.assign(c, rt.to_string())
        }
    }

    fn call_closure(&mut self, clo: &V, args: Vec<String>, ret: &Ty) -> V {
        let fp = self.assign(format!("load ptr, ptr {}", clo.op), "ptr");
        let ep = self.assign(format!("getelementptr inbounds {{ ptr, ptr }}, ptr {}, i32 0, i32 1", clo.op), "ptr");
        let env = self.assign(format!("load ptr, ptr {}", ep.op), "ptr");
        let rt = self.llty(ret);
        let mut a = vec![format!("ptr {}", env.op)];
        a.extend(args);
        let c = format!("call {rt} {}({})", fp.op, a.join(", "));
        if rt == "void" {
            self.emit(c);
            V::new("", "void")
        } else {
            self.assign(c, rt)
        }
    }

    fn call_expr(&mut self, c: &Callee, args: &[Expr], ty: &Ty) -> V {
        match c {
            Callee::Direct(fid) => {
                let mut a = vec![];
                for x in args {
                    let v = self.expr(x);
                    let v = self.materialize(v, &x.ty);
                    a.push(v.s());
                }
                let rt = self.llty(ty);
                self.direct_call(*fid, &rt, a, ty)
            }
            Callee::Indirect(f) => {
                let clo = self.expr(f);
                let mut a = vec![];
                for x in args {
                    let v = self.expr(x);
                    let v = self.materialize(v, &x.ty);
                    a.push(v.s());
                }
                self.call_closure(&clo, a, ty)
            }
            Callee::Dynamic(iface, idx) => {
                let iv = self.expr(iface);
                let data = self.assign(format!("extractvalue {}, 0", iv.s()), "ptr");
                let vt = self.assign(format!("extractvalue {}, 1", iv.s()), "ptr");
                let isnull = self.assign(format!("icmp eq ptr {}, null", vt.op), "i1");
                let (lok, lbad) = (self.label("dyn.ok"), self.label("dyn.nil"));
                self.term(format!("br i1 {}, label %{lbad}, label %{lok}", isnull.op));
                self.start_block(&lbad);
                let msg = self.str_const("method call on a nil interface value");
                self.noreturn("nova_panic", &[format!("ptr {msg}")]);
                self.start_block(&lok);
                let slot = self.assign(format!("getelementptr inbounds ptr, ptr {}, i64 {}", vt.op, idx + 1), "ptr");
                let fp = self.assign(format!("load ptr, ptr {}", slot.op), "ptr");
                let mut a = vec![format!("ptr {}", data.op)];
                for x in args {
                    let v = self.expr(x);
                    let v = self.materialize(v, &x.ty);
                    a.push(v.s());
                }
                let rt = self.llty(ty);
                let call = format!("call {rt} {}({})", fp.op, a.join(", "));
                if rt == "void" {
                    self.emit(call);
                    V::new("", "void")
                } else {
                    self.assign(call, rt)
                }
            }
            Callee::Builtin(b) => self.builtin(b, args, ty),
        }
    }
}

/// place whose storage lives inside an array's element buffer
fn rooted_in_element(p: &Place) -> bool {
    match p {
        Place::Index(..) => true,
        Place::Field(inner, _) => rooted_in_element(inner),
        _ => false,
    }
}

/// values of this type never contain GC references
pub(crate) fn no_refs(t: &Ty, p: &Program) -> bool {
    match t {
        Ty::Int(_) | Ty::F32 | Ty::F64 | Ty::Bool | Ty::Enum(_) | Ty::Void | Ty::Never => true,
        Ty::Struct(s) => p.structs[*s].fields.iter().all(|(_, t)| no_refs(t, p)),
        Ty::Tuple(ts) => ts.iter().all(|t| no_refs(t, p)),
        Ty::Optional(t) => no_refs(t, p),
        _ => false,
    }
}

fn needs_alloc_zero(t: &Ty, p: &Program) -> bool {
    match t {
        Ty::Array(_) | Ty::Map(..) => true,
        Ty::Struct(s) => p.structs[*s].fields.iter().any(|(_, t)| needs_alloc_zero(t, p)),
        Ty::Tuple(ts) => ts.iter().any(|t| needs_alloc_zero(t, p)),
        _ => false,
    }
}

mod builtins;
mod helpers;
