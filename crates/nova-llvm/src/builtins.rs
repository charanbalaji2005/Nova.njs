//! Lowering of builtin operations to runtime calls / inline IR.

use super::*;

pub(crate) fn sort_kind(t: &Ty) -> i32 {
    match t {
        Ty::Int(IntTy::I8) => 0,
        Ty::Int(IntTy::I16) => 1,
        Ty::Int(IntTy::I32) => 2,
        Ty::Int(IntTy::I64) => 3,
        Ty::Int(IntTy::U8) => 4,
        Ty::Int(IntTy::U16) => 5,
        Ty::Int(IntTy::U32) => 6,
        Ty::Int(IntTy::U64) => 7,
        Ty::F32 => 8,
        Ty::F64 => 9,
        Ty::Str => 10,
        _ => 3,
    }
}

const LLVM_MATH: &[&str] = &["sqrt", "sin", "cos", "exp", "log", "log2", "log10", "floor", "ceil", "round", "trunc", "pow"];

impl<'p> Gen<'p> {
    fn args(&mut self, args: &[Expr]) -> Vec<V> {
        args.iter()
            .map(|a| {
                let v = self.expr(a);
                self.materialize(v, &a.ty)
            })
            .collect()
    }

    pub(crate) fn arr_len(&mut self, arr: &V) -> V {
        self.assign(format!("load i64, ptr {}, !tbaa !12", arr.op), "i64")
    }

    pub(crate) fn arr_data(&mut self, arr: &V) -> V {
        let dp = self.assign(format!("getelementptr inbounds {{ i64, i64, ptr, i64 }}, ptr {}, i32 0, i32 2", arr.op), "ptr");
        self.assign(format!("load ptr, ptr {}, !tbaa !12", dp.op), "ptr")
    }

    /// Emit `for i in 0..n { body(i) }`; body receives the index value.
    pub(crate) fn counted_loop(&mut self, n: &V, mut body: impl FnMut(&mut Self, &V)) {
        let ip = self.alloca("i64");
        self.emit(format!("store i64 0, ptr {ip}"));
        let (lc, lb, le) = (self.label("cl.cond"), self.label("cl.body"), self.label("cl.end"));
        self.start_block(&lc);
        let i = self.assign(format!("load i64, ptr {ip}"), "i64");
        let c = self.assign(format!("icmp slt i64 {}, {}", i.op, n.op), "i1");
        self.term(format!("br i1 {}, label %{lb}, label %{le}", c.op));
        self.start_block(&lb);
        body(self, &i);
        let i2 = self.assign(format!("add i64 {}, 1", i.op), "i64");
        self.emit(format!("store i64 {}, ptr {ip}", i2.op));
        self.safepoint();
        self.term(format!("br label %{lc}"));
        self.start_block(&le);
    }

    pub(crate) fn to_i64(&mut self, v: &V, t: &Ty) -> V {
        match t {
            Ty::Int(k) if k.bits() < 64 => {
                let ext = if k.signed() { "sext" } else { "zext" };
                self.assign(format!("{ext} {} to i64", v.s()), "i64")
            }
            Ty::Int(_) | Ty::Enum(_) => V::new(v.op.clone(), "i64"),
            Ty::F64 => self.assign(format!("bitcast double {} to i64", v.op), "i64"),
            Ty::F32 => {
                let b = self.assign(format!("bitcast float {} to i32", v.op), "i32");
                self.assign(format!("zext i32 {} to i64", b.op), "i64")
            }
            Ty::Bool => self.assign(format!("zext i1 {} to i64", v.op), "i64"),
            t if self.llty(t) == "ptr" => self.assign(format!("ptrtoint ptr {} to i64", v.op), "i64"),
            _ => {
                // aggregate: box it
                let size = self.sizeof(t);
                let b = self.call("nova_alloc", "ptr", &[format!("i64 {size}")]);
                self.emit(format!("store {}, ptr {}", v.s(), b.op));
                self.assign(format!("ptrtoint ptr {} to i64", b.op), "i64")
            }
        }
    }

    pub(crate) fn from_i64(&mut self, v: V, t: &Ty) -> V {
        let lt = self.llty_val(t);
        match t {
            Ty::Int(k) if k.bits() < 64 => self.assign(format!("trunc i64 {} to {lt}", v.op), lt.clone()),
            Ty::Int(_) | Ty::Enum(_) => V::new(v.op, "i64"),
            Ty::F64 => self.assign(format!("bitcast i64 {} to double", v.op), "double"),
            Ty::F32 => {
                let b = self.assign(format!("trunc i64 {} to i32", v.op), "i32");
                self.assign(format!("bitcast i32 {} to float", b.op), "float")
            }
            Ty::Bool => self.assign(format!("trunc i64 {} to i1", v.op), "i1"),
            t if self.llty(t) == "ptr" => self.assign(format!("inttoptr i64 {} to ptr", v.op), "ptr"),
            _ => {
                let p = self.assign(format!("inttoptr i64 {} to ptr", v.op), "ptr");
                self.assign(format!("load {lt}, ptr {}", p.op), lt.clone())
            }
        }
    }

    fn tuple2(&mut self, a: V, b: V) -> V {
        let t = format!("{{ {}, {} }}", a.ty, b.ty);
        let x = self.assign(format!("insertvalue {t} undef, {}, 0", a.s()), t.clone());
        self.assign(format!("insertvalue {t} {}, {}, 1", x.op, b.s()), t)
    }

    fn with_err_out(&mut self, name: &'static str, ret: &str, args: Vec<String>) -> V {
        let errp = self.alloca("ptr");
        self.emit(format!("store ptr null, ptr {errp}"));
        let mut a = args;
        a.push(format!("ptr {errp}"));
        let v = self.call(name, ret, &a);
        let e = self.assign(format!("load ptr, ptr {errp}"), "ptr");
        self.tuple2(v, e)
    }

    pub(crate) fn builtin(&mut self, b: &Builtin, args: &[Expr], ty: &Ty) -> V {
        let lt = self.llty_val(ty);
        match b {
            Builtin::Print => {
                let n = args.len();
                let arr = self.alloca(&format!("[{} x ptr]", n.max(1)));
                for (i, a) in args.iter().enumerate() {
                    let v = self.expr(a);
                    let s = self.tostr(v, &a.ty);
                    let p = self.assign(format!("getelementptr inbounds [{} x ptr], ptr {arr}, i64 0, i64 {i}", n.max(1)), "ptr");
                    self.emit(format!("store ptr {}, ptr {}", s.op, p.op));
                }
                self.call("nova_println_arr", "void", &[format!("ptr {arr}"), format!("i64 {n}")])
            }
            Builtin::Panic => {
                let a = self.args(args);
                self.noreturn("nova_panic", &[format!("ptr {}", a[0].op)]);
                V::new("", "void")
            }
            Builtin::Assert => {
                let c = self.expr(&args[0]);
                let (lok, lbad) = (self.label("assert.ok"), self.label("assert.fail"));
                self.term(format!("br i1 {}, label %{lok}, label %{lbad}", c.op));
                self.start_block(&lbad);
                let m = self.expr(&args[1]);
                self.noreturn("nova_assert_fail", &[format!("ptr {}", m.op)]);
                self.start_block(&lok);
                V::new("", "void")
            }
            Builtin::Len => {
                let v = self.expr(&args[0]);
                match &args[0].ty {
                    Ty::Str => self.call("nova_str_len", "i64", &[format!("ptr {}", v.op)]),
                    Ty::Array(_) => self.arr_len(&v),
                    Ty::Map(..) => self.call("nova_map_len", "i64", &[format!("ptr {}", v.op)]),
                    Ty::Chan(_) => self.call("nova_chan_len", "i64", &[format!("ptr {}", v.op)]),
                    Ty::Tensor => self.call("nova_tensor_size", "i64", &[format!("ptr {}", v.op)]),
                    _ => V::new("0", "i64"),
                }
            }
            Builtin::ErrorNew => {
                let a = self.args(args);
                self.call("nova_error_new", "ptr", &[format!("ptr {}", a[0].op)])
            }
            Builtin::ErrorMessage => {
                let a = self.args(args);
                self.call("nova_error_message", "ptr", &[format!("ptr {}", a[0].op)])
            }
            Builtin::Sync => self.call("nova_sync", "void", &[]),
            Builtin::StrConcat => {
                let a = self.args(args);
                if a.len() == 2 {
                    return self.call("nova_str_concat", "ptr", &[format!("ptr {}", a[0].op), format!("ptr {}", a[1].op)]);
                }
                let n = a.len();
                let arr = self.alloca(&format!("[{n} x ptr]"));
                for (i, v) in a.iter().enumerate() {
                    let p = self.assign(format!("getelementptr inbounds [{n} x ptr], ptr {arr}, i64 0, i64 {i}"), "ptr");
                    self.emit(format!("store ptr {}, ptr {}", v.op, p.op));
                }
                self.call("nova_str_concat_arr", "ptr", &[format!("ptr {arr}"), format!("i64 {n}")])
            }
            Builtin::StrEq | Builtin::StrCmp => V::new("false", "i1"),
            Builtin::StrMethod(m) => {
                let a = self.args(args);
                let s: Vec<String> = a.iter().map(|v| v.s()).collect();
                let (name, ret): (&'static str, &str) = match *m {
                    "contains" => ("nova_str_contains", "i1"),
                    "startsWith" => ("nova_str_starts_with", "i1"),
                    "endsWith" => ("nova_str_ends_with", "i1"),
                    "indexOf" => ("nova_str_index_of", "i64"),
                    "toUpper" => ("nova_str_to_upper", "ptr"),
                    "toLower" => ("nova_str_to_lower", "ptr"),
                    "trim" => ("nova_str_trim", "ptr"),
                    "split" => ("nova_str_split", "ptr"),
                    "replace" => ("nova_str_replace", "ptr"),
                    "substring" => ("nova_str_substring", "ptr"),
                    "charAt" => ("nova_str_char_at", "ptr"),
                    "repeat" => ("nova_str_repeat", "ptr"),
                    "chars" => ("nova_str_chars", "ptr"),
                    "byteAt" => ("nova_str_byte_at", "i8"),
                    other => panic!("unknown string method {other}"),
                };
                self.call(name, ret, &s)
            }
            Builtin::ParseInt => {
                let a = self.args(args);
                self.with_err_out("nova_parse_int", "i64", vec![format!("ptr {}", a[0].op)])
            }
            Builtin::ParseFloat => {
                let a = self.args(args);
                self.with_err_out("nova_parse_float", "double", vec![format!("ptr {}", a[0].op)])
            }
            Builtin::ArrayPush => {
                // inline fast path: if len < cap, store in place; else grow in the runtime
                let a = self.args(args);
                let arr = a[0].op.clone();
                let et = elem_ty(&args[0].ty);
                let elt = self.llty_val(&et);
                let len = self.assign(format!("load i64, ptr {arr}, !tbaa !12"), "i64");
                let capp = self.assign(format!("getelementptr inbounds {{ i64, i64, ptr, i64 }}, ptr {arr}, i32 0, i32 1"), "ptr");
                let cap = self.assign(format!("load i64, ptr {}, !tbaa !12", capp.op), "i64");
                let room = self.assign(format!("icmp slt i64 {}, {}", len.op, cap.op), "i1");
                let (lf, ls, le) = (self.label("push.fast"), self.label("push.slow"), self.label("push.end"));
                self.term(format!("br i1 {}, label %{lf}, label %{ls}, !prof !0", room.op));
                self.start_block(&lf);
                let d = self.arr_data(&a[0]);
                let fp = self.assign(format!("getelementptr inbounds {elt}, ptr {}, i64 {}", d.op, len.op), "ptr");
                let nl = self.assign(format!("add i64 {}, 1", len.op), "i64");
                self.emit(format!("store i64 {}, ptr {arr}, !tbaa !12", nl.op));
                self.term(format!("br label %{le}"));
                self.start_block(&ls);
                let sp = self.call("nova_array_push_slot", "ptr", &[format!("ptr {arr}")]);
                self.term(format!("br label %{le}"));
                self.start_block(&le);
                let slot = self.assign(format!("phi ptr [ {}, %{lf} ], [ {}, %{ls} ]", fp.op, sp.op), "ptr");
                self.emit(format!("store {}, ptr {}, !tbaa !14", a[1].s(), slot.op));
                V::new("", "void")
            }
            Builtin::ArrayPop => {
                let a = self.args(args);
                let slot = self.call("nova_array_pop_slot", "ptr", &[format!("ptr {}", a[0].op)]);
                self.assign(format!("load {lt}, ptr {}", slot.op), lt.clone())
            }
            Builtin::ArraySlice => {
                let a = self.args(args);
                self.call("nova_array_slice", "ptr", &[a[0].s(), a[1].s(), a[2].s()])
            }
            Builtin::ArrayMap | Builtin::ArrayParMap => {
                let et = elem_ty(&args[0].ty);
                let rt = elem_ty(ty);
                if let (Builtin::ArrayParMap, ExprKind::MakeClosure { func, .. }) = (b, &args[1].kind) {
                    if self.p.funcs[*func].pure_ {
                        let a = self.args(args);
                        let kind = |t: &Ty| if *t == Ty::F64 { 1 } else { 0 };
                        let mode = match &args[2].kind {
                            ExprKind::Int(m) => *m,
                            _ => 0,
                        };
                        return self.call(
                            "nova_par_map",
                            "ptr",
                            &[format!("ptr {}", a[0].op), format!("ptr {}", a[1].op), format!("i32 {}", kind(&et)), format!("i32 {}", kind(&rt)), format!("i32 {mode}")],
                        );
                    }
                }
                let arr = self.expr(&args[0]);
                let f = self.expr(&args[1]);
                let n = self.arr_len(&arr);
                let size = self.sizeof(&rt);
                let ns = super::no_refs(&rt, self.p) as i32;
                let out = self.call("nova_array_new", "ptr", &[format!("i64 {size}"), format!("i64 {}", n.op), format!("i32 {ns}")]);
                let din = self.arr_data(&arr);
                let dout = self.arr_data(&out);
                let (elt, rlt) = (self.llty_val(&et), self.llty_val(&rt));
                self.counted_loop(&n, |g, i| {
                    let p = g.assign(format!("getelementptr inbounds {elt}, ptr {}, i64 {}", din.op, i.op), "ptr");
                    let x = g.assign(format!("load {elt}, ptr {}", p.op), elt.clone());
                    let y = g.call_closure(&f, vec![x.s()], &rt);
                    let q = g.assign(format!("getelementptr inbounds {rlt}, ptr {}, i64 {}", dout.op, i.op), "ptr");
                    g.emit(format!("store {}, ptr {}", y.s(), q.op));
                });
                out
            }
            Builtin::ArrayFilter => {
                let et = elem_ty(&args[0].ty);
                let arr = self.expr(&args[0]);
                let f = self.expr(&args[1]);
                let n = self.arr_len(&arr);
                let size = self.sizeof(&et);
                let ns = super::no_refs(&et, self.p) as i32;
                let out = self.call("nova_array_new", "ptr", &[format!("i64 {size}"), "i64 0".into(), format!("i32 {ns}")]);
                let elt = self.llty_val(&et);
                self.counted_loop(&n, |g, i| {
                    let din = g.arr_data(&arr);
                    let p = g.assign(format!("getelementptr inbounds {elt}, ptr {}, i64 {}", din.op, i.op), "ptr");
                    let x = g.assign(format!("load {elt}, ptr {}", p.op), elt.clone());
                    let keep = g.call_closure(&f, vec![x.s()], &Ty::Bool);
                    let (ly, ln) = (g.label("flt.keep"), g.label("flt.next"));
                    g.term(format!("br i1 {}, label %{ly}, label %{ln}", keep.op));
                    g.start_block(&ly);
                    let slot = g.call("nova_array_push_slot", "ptr", &[format!("ptr {}", out.op)]);
                    g.emit(format!("store {}, ptr {}", x.s(), slot.op));
                    g.start_block(&ln);
                });
                out
            }
            Builtin::ArrayForEach => {
                let et = elem_ty(&args[0].ty);
                let arr = self.expr(&args[0]);
                let f = self.expr(&args[1]);
                let n = self.arr_len(&arr);
                let elt = self.llty_val(&et);
                self.counted_loop(&n, |g, i| {
                    let din = g.arr_data(&arr);
                    let p = g.assign(format!("getelementptr inbounds {elt}, ptr {}, i64 {}", din.op, i.op), "ptr");
                    let x = g.assign(format!("load {elt}, ptr {}", p.op), elt.clone());
                    g.call_closure(&f, vec![x.s()], &Ty::Void);
                });
                V::new("", "void")
            }
            Builtin::ArrayReduce => {
                let et = elem_ty(&args[0].ty);
                let arr = self.expr(&args[0]);
                let f = self.expr(&args[1]);
                let init = self.expr(&args[2]);
                let acc = self.alloca(&lt);
                self.emit(format!("store {}, ptr {acc}", init.s()));
                let n = self.arr_len(&arr);
                let elt = self.llty_val(&et);
                let lt2 = lt.clone();
                let ty2 = ty.clone();
                self.counted_loop(&n, |g, i| {
                    let din = g.arr_data(&arr);
                    let p = g.assign(format!("getelementptr inbounds {elt}, ptr {}, i64 {}", din.op, i.op), "ptr");
                    let x = g.assign(format!("load {elt}, ptr {}", p.op), elt.clone());
                    let cur = g.assign(format!("load {lt2}, ptr {acc}"), lt2.clone());
                    let y = g.call_closure(&f, vec![cur.s(), x.s()], &ty2);
                    g.emit(format!("store {}, ptr {acc}", y.s()));
                });
                self.assign(format!("load {lt}, ptr {acc}"), lt.clone())
            }
            Builtin::ArraySort => {
                let a = self.args(args);
                let k = sort_kind(&elem_ty(&args[0].ty));
                self.call("nova_array_sort", "void", &[format!("ptr {}", a[0].op), format!("i32 {k}")])
            }
            Builtin::ArrayReverse => {
                let a = self.args(args);
                self.call("nova_array_reverse", "void", &[format!("ptr {}", a[0].op)])
            }
            Builtin::ArrayJoin => {
                let a = self.args(args);
                self.call("nova_array_join", "ptr", &[format!("ptr {}", a[0].op), format!("ptr {}", a[1].op)])
            }
            Builtin::ArrayContains | Builtin::ArrayIndexOf => {
                let et = elem_ty(&args[0].ty);
                let a = self.args(args);
                let res = self.alloca("i64");
                self.emit(format!("store i64 -1, ptr {res}"));
                let n = self.arr_len(&a[0]);
                let elt = self.llty_val(&et);
                let (lc, lb, lf, le) = (self.label("find.cond"), self.label("find.body"), self.label("find.hit"), self.label("find.end"));
                let ip = self.alloca("i64");
                self.emit(format!("store i64 0, ptr {ip}"));
                self.start_block(&lc);
                let i = self.assign(format!("load i64, ptr {ip}"), "i64");
                let c = self.assign(format!("icmp slt i64 {}, {}", i.op, n.op), "i1");
                self.term(format!("br i1 {}, label %{lb}, label %{le}", c.op));
                self.start_block(&lb);
                let din = self.arr_data(&a[0]);
                let p = self.assign(format!("getelementptr inbounds {elt}, ptr {}, i64 {}", din.op, i.op), "ptr");
                let x = self.assign(format!("load {elt}, ptr {}", p.op), elt.clone());
                let eq = self.compare(CmpOp::Eq, x, a[1].clone(), &et);
                let i2 = self.assign(format!("add i64 {}, 1", i.op), "i64");
                self.emit(format!("store i64 {}, ptr {ip}", i2.op));
                self.term(format!("br i1 {}, label %{lf}, label %{lc}", eq.op));
                self.start_block(&lf);
                self.emit(format!("store i64 {}, ptr {res}", i.op));
                self.term(format!("br label %{le}"));
                self.start_block(&le);
                let r = self.assign(format!("load i64, ptr {res}"), "i64");
                if *b == Builtin::ArrayContains {
                    self.assign(format!("icmp sge i64 {}, 0", r.op), "i1")
                } else {
                    r
                }
            }
            Builtin::ArraySum => {
                let et = elem_ty(&args[0].ty);
                let arr = self.expr(&args[0]);
                let acc = self.alloca(&lt);
                let z = self.zero(&et);
                self.emit(format!("store {}, ptr {acc}", z.s()));
                let n = self.arr_len(&arr);
                let elt = self.llty_val(&et);
                let lt2 = lt.clone();
                self.counted_loop(&n, |g, i| {
                    let din = g.arr_data(&arr);
                    let p = g.assign(format!("getelementptr inbounds {elt}, ptr {}, i64 {}", din.op, i.op), "ptr");
                    let x = g.assign(format!("load {elt}, ptr {}", p.op), elt.clone());
                    let cur = g.assign(format!("load {lt2}, ptr {acc}"), lt2.clone());
                    let y = if et.is_float() { g.assign(format!("fadd {}, {}", cur.s(), x.op), lt2.clone()) } else { g.int_arith(ArithOp::Add, cur, x, &et) };
                    g.emit(format!("store {}, ptr {acc}", y.s()));
                });
                self.assign(format!("load {lt}, ptr {acc}"), lt.clone())
            }
            Builtin::ArrayNew | Builtin::MapNew => self.zero(ty),
            Builtin::MapGet => {
                let kt = args[1].ty.clone();
                let a = self.args(args);
                let p = if Self::map_key_kind(&kt) == 1 {
                    self.call("nova_map_get_s", "ptr", &[format!("ptr {}", a[0].op), format!("ptr {}", a[1].op)])
                } else {
                    let k = self.key_i64(&a[1], &kt);
                    self.call("nova_map_get_i", "ptr", &[format!("ptr {}", a[0].op), format!("i64 {k}")])
                };
                let isnull = self.assign(format!("icmp eq ptr {}, null", p.op), "i1");
                let (lh, lm, le) = (self.label("mg.hit"), self.label("mg.miss"), self.label("mg.end"));
                self.term(format!("br i1 {}, label %{lm}, label %{lh}", isnull.op));
                self.start_block(&lh);
                let v = self.assign(format!("load {lt}, ptr {}", p.op), lt.clone());
                let fh = self.cur_label();
                self.term(format!("br label %{le}"));
                self.start_block(&lm);
                let z = self.zero(ty);
                let fm = self.cur_label();
                self.term(format!("br label %{le}"));
                self.start_block(&le);
                self.assign(format!("phi {lt} [ {}, %{fh} ], [ {}, %{fm} ]", v.op, z.op), lt.clone())
            }
            Builtin::MapHas | Builtin::MapDelete => {
                let kt = args[1].ty.clone();
                let a = self.args(args);
                let has = *b == Builtin::MapHas;
                if Self::map_key_kind(&kt) == 1 {
                    let n = if has { "nova_map_has_s" } else { "nova_map_delete_s" };
                    self.call(n, if has { "i1" } else { "void" }, &[format!("ptr {}", a[0].op), format!("ptr {}", a[1].op)])
                } else {
                    let k = self.key_i64(&a[1], &kt);
                    let n = if has { "nova_map_has_i" } else { "nova_map_delete_i" };
                    self.call(n, if has { "i1" } else { "void" }, &[format!("ptr {}", a[0].op), format!("i64 {k}")])
                }
            }
            Builtin::MapKeys => {
                let kt = match &args[0].ty {
                    Ty::Map(k, _) => (**k).clone(),
                    _ => Ty::INT,
                };
                let a = self.args(args);
                let size = self.sizeof(&kt);
                self.call("nova_map_keys", "ptr", &[format!("ptr {}", a[0].op), format!("i64 {size}")])
            }
            Builtin::MapValues => {
                let a = self.args(args);
                self.call("nova_map_values", "ptr", &[format!("ptr {}", a[0].op)])
            }
            Builtin::ChanSend => {
                let a = self.args(args);
                let v = self.to_i64(&a[1], &args[1].ty);
                self.call("nova_chan_send", "void", &[format!("ptr {}", a[0].op), format!("i64 {}", v.op)])
            }
            Builtin::ChanRecv => {
                let a = self.args(args);
                let r = self.call("nova_chan_recv", "i64", &[format!("ptr {}", a[0].op)]);
                self.from_i64(r, ty)
            }
            Builtin::ChanClose => {
                let a = self.args(args);
                self.call("nova_chan_close", "void", &[format!("ptr {}", a[0].op)])
            }
            Builtin::ChanLen => {
                let a = self.args(args);
                self.call("nova_chan_len", "i64", &[format!("ptr {}", a[0].op)])
            }
            Builtin::FutureSpawn => {
                let rt = match ty {
                    Ty::Future(t) => (**t).clone(),
                    _ => Ty::Void,
                };
                let clo = self.expr(&args[0]);
                let thunk = self.helper(&rt, "futthunk");
                let size = self.sizeof(&rt);
                self.call("nova_future_spawn", "ptr", &[format!("ptr @{thunk}"), format!("ptr {}", clo.op), format!("i64 {size}")])
            }
            Builtin::FutureAwait => {
                let a = self.args(args);
                let p = self.call("nova_future_await", "ptr", &[format!("ptr {}", a[0].op)]);
                if *ty == Ty::Void {
                    return V::new("", "void");
                }
                self.assign(format!("load {lt}, ptr {}", p.op), lt.clone())
            }
            Builtin::Math(m) => {
                let a = self.args(args);
                match *m {
                    "iabs" => {
                        let neg = self.assign(format!("icmp slt {}, 0", a[0].s()), "i1");
                        let z = V::new("0", a[0].ty.clone());
                        let n = self.int_arith(ArithOp::Sub, z, a[0].clone(), ty);
                        self.assign(format!("select i1 {}, {}, {}", neg.op, n.s(), a[0].s()), lt.clone())
                    }
                    "imin" | "imax" => {
                        let signed = matches!(ty, Ty::Int(k) if k.signed());
                        let p = match (*m == "imin", signed) {
                            (true, true) => "slt",
                            (true, false) => "ult",
                            (false, true) => "sgt",
                            (false, false) => "ugt",
                        };
                        let c = self.assign(format!("icmp {p} {}, {}", a[0].s(), a[1].op), "i1");
                        self.assign(format!("select i1 {}, {}, {}", c.op, a[0].s(), a[1].s()), lt.clone())
                    }
                    "fmod" => self.assign(format!("frem double {}, {}", a[0].op, a[1].op), "double"),
                    "fabs" | "fmin" | "fmax" => {
                        let intr = match *m {
                            "fabs" => "llvm.fabs.f64",
                            "fmin" => "llvm.minnum.f64",
                            _ => "llvm.maxnum.f64",
                        };
                        let ps = vec!["double"; a.len()].join(", ");
                        self.extra_decls.insert(format!("declare double @{intr}({ps})"));
                        let s: Vec<String> = a.iter().map(|v| v.s()).collect();
                        self.assign(format!("call double @{intr}({})", s.join(", ")), "double")
                    }
                    name if LLVM_MATH.contains(&name) => {
                        let ps = vec!["double"; a.len()].join(", ");
                        self.extra_decls.insert(format!("declare double @llvm.{name}.f64({ps})"));
                        let s: Vec<String> = a.iter().map(|v| v.s()).collect();
                        self.assign(format!("call double @llvm.{name}.f64({})", s.join(", ")), "double")
                    }
                    name => {
                        let ps = vec!["double"; a.len()].join(", ");
                        self.extra_decls.insert(format!("declare double @{name}({ps})"));
                        let s: Vec<String> = a.iter().map(|v| v.s()).collect();
                        self.assign(format!("call double @{name}({})", s.join(", ")), "double")
                    }
                }
            }
            Builtin::TimeNow => self.call("nova_time_now", "i64", &[]),
            Builtin::TimeSleep => {
                let a = self.args(args);
                self.call("nova_sleep_ms", "void", &[a[0].s()])
            }
            Builtin::RandomFloat => self.call("nova_random_f64", "double", &[]),
            Builtin::RandomInt => {
                let a = self.args(args);
                self.call("nova_random_int", "i64", &[a[0].s(), a[1].s()])
            }
            Builtin::RandomSeed => {
                let a = self.args(args);
                self.call("nova_random_seed", "void", &[a[0].s()])
            }
            Builtin::FsRead => {
                let a = self.args(args);
                self.with_err_out("nova_fs_read", "ptr", vec![a[0].s()])
            }
            Builtin::FsWrite => {
                let a = self.args(args);
                self.call("nova_fs_write", "ptr", &[a[0].s(), a[1].s()])
            }
            Builtin::FsExists => {
                let a = self.args(args);
                self.call("nova_fs_exists", "i1", &[a[0].s()])
            }
            Builtin::OsArgs => self.call("nova_os_args", "ptr", &[]),
            Builtin::OsExit => {
                let a = self.args(args);
                self.noreturn("nova_os_exit", &[a[0].s()]);
                V::new("", "void")
            }
            Builtin::OsEnv => {
                let a = self.args(args);
                self.call("nova_os_env", "ptr", &[a[0].s()])
            }
            Builtin::JsonEncode => {
                let v = self.expr(&args[0]);
                self.json(v, &args[0].ty)
            }
            Builtin::ToStr => {
                let v = self.expr(&args[0]);
                self.tostr(v, &args[0].ty)
            }
            Builtin::AccelInfo => self.call("nova_accel_info", "ptr", &[]),
            Builtin::Tensor(op) => self.tensor_op(op, args, ty),
            Builtin::Http(op) => self.http_op(op, args),
            Builtin::Gc(op) => {
                let (name, ret): (&'static str, &str) = match *op {
                    "collect" => ("nova_gc_collect", "void"),
                    "stats" => ("nova_gc_stats", "ptr"),
                    "heapBytes" => ("nova_gc_heap_bytes", "i64"),
                    "liveBytes" => ("nova_gc_live_bytes", "i64"),
                    _ => ("nova_gc_collections", "i64"),
                };
                self.call(name, ret, &[])
            }
            Builtin::File(op) => {
                let a = self.args(args);
                let s: Vec<String> = a.iter().map(|v| v.s()).collect();
                let (name, ret): (&'static str, &str) = match *op {
                    "open" => ("nova_fs_open", "ptr"),
                    "read" => ("nova_file_read", "ptr"),
                    "write" => ("nova_file_write", "ptr"),
                    "close" => ("nova_file_close", "void"),
                    _ => ("nova_file_error", "ptr"),
                };
                self.call(name, ret, &s)
            }
        }
    }

    fn tensor_op(&mut self, op: &str, args: &[Expr], _ty: &Ty) -> V {
        if op == "map" {
            let pure_ = match &args[1].kind {
                ExprKind::MakeClosure { func, .. } | ExprKind::FuncRef(func) => self.p.funcs[*func].pure_,
                _ => false,
            };
            let a = self.args(args);
            return self.call("nova_tensor_map", "ptr", &[a[0].s(), a[1].s(), format!("i32 {}", pure_ as i32)]);
        }
        let a = self.args(args);
        let s: Vec<String> = a.iter().map(|v| v.s()).collect();
        if let Some(rest) = op.strip_prefix("binop:") {
            let code = binop_code(rest);
            return self.call("nova_tensor_binop", "ptr", &[s[0].clone(), s[1].clone(), format!("i32 {code}")]);
        }
        if let Some(rest) = op.strip_prefix("scalar:") {
            let code = binop_code(rest);
            return self.call("nova_tensor_scalar", "ptr", &[s[0].clone(), s[1].clone(), format!("i32 {code}"), "i32 0".into()]);
        }
        if let Some(rest) = op.strip_prefix("rscalar:") {
            let code = binop_code(rest);
            return self.call("nova_tensor_scalar", "ptr", &[s[0].clone(), s[1].clone(), format!("i32 {code}"), "i32 1".into()]);
        }
        let unary = ["transpose", "copy", "relu", "sigmoid", "tanh", "exp", "sqrt", "abs", "softmax"];
        if let Some(code) = unary.iter().position(|u| *u == op) {
            return self.call("nova_tensor_unary", "ptr", &[s[0].clone(), format!("i32 {code}")]);
        }
        let reduce = ["sum", "mean", "max", "min"];
        if let Some(code) = reduce.iter().position(|u| *u == op) {
            return self.call("nova_tensor_reduce", "double", &[s[0].clone(), format!("i32 {code}")]);
        }
        let (name, ret): (&'static str, &str) = match op {
            "random" => ("nova_tensor_random", "ptr"),
            "randn" => ("nova_tensor_randn", "ptr"),
            "zeros" => ("nova_tensor_zeros", "ptr"),
            "ones" => ("nova_tensor_ones", "ptr"),
            "full" => ("nova_tensor_full", "ptr"),
            "from" => ("nova_tensor_from", "ptr"),
            "arange" => ("nova_tensor_arange", "ptr"),
            "eye" => ("nova_tensor_eye", "ptr"),
            "matmul" => ("nova_tensor_matmul", "ptr"),
            "dot" => ("nova_tensor_dot", "double"),
            "argmax" => ("nova_tensor_argmax", "i64"),
            "toArray" => ("nova_tensor_to_array", "ptr"),
            "reshape" => ("nova_tensor_reshape", "ptr"),
            "get" => ("nova_tensor_get", "double"),
            "set" => ("nova_tensor_set", "void"),
            "shape" => ("nova_tensor_shape", "ptr"),
            "rank" => ("nova_tensor_rank", "i64"),
            "gpu_available" => ("nova_gpu_available", "i1"),
            "dispose" => ("nova_tensor_dispose", "void"),
            "to" => ("nova_tensor_to", "ptr"),
            "device" => ("nova_tensor_device", "ptr"),
            "device_cpu" => return self.call("nova_device_new", "ptr", &["i32 0".into(), "i64 0".into()]),
            "device_cuda" => return self.call("nova_device_new", "ptr", &["i32 1".into(), s[0].clone()]),
            "device_gpux" => return self.call("nova_device_new", "ptr", &["i32 2".into(), s[0].clone()]),
            "device_count" => ("nova_device_count", "i64"),
            "device_available" => ("nova_device_available", "i1"),
            "device_info" => ("nova_device_info", "ptr"),
            "device_name" => ("nova_device_name", "ptr"),
            other => panic!("unknown tensor op {other}"),
        };
        self.call(name, ret, &s)
    }

    fn http_op(&mut self, op: &str, args: &[Expr]) -> V {
        let a = self.args(args);
        let s: Vec<String> = a.iter().map(|v| v.s()).collect();
        if let Some(m) = op.strip_prefix("route:") {
            let ms = self.str_const(m);
            return self.call("nova_http_route", "void", &[s[0].clone(), format!("ptr {ms}"), s[1].clone(), s[2].clone()]);
        }
        let field = |f: &str| match f {
            "req.path" => 0,
            "req.method" => 1,
            _ => 2,
        };
        match op {
            "server" => self.call("nova_http_server", "ptr", &[]),
            "use" => self.call("nova_http_use", "void", &s),
            "listen" => self.call("nova_http_listen", "void", &s),
            "req.path" | "req.method" | "req.body" => self.call("nova_http_req_field", "ptr", &[s[0].clone(), format!("i32 {}", field(op))]),
            "req.query" => self.call("nova_http_req_query", "ptr", &s),
            "req.header" => self.call("nova_http_req_header", "ptr", &s),
            "req.param" => self.call("nova_http_req_param", "ptr", &s),
            "res.send" => self.call("nova_http_res_send", "void", &s),
            "res.json" => self.call("nova_http_res_json", "void", &s),
            "res.status" => self.call("nova_http_res_status", "void", &s),
            "res.header" => self.call("nova_http_res_header", "void", &s),
            other => panic!("unknown http op {other}"),
        }
    }
}

fn binop_code(s: &str) -> i32 {
    match s {
        "add" => 0,
        "sub" => 1,
        "mul" => 2,
        _ => 3,
    }
}

pub(crate) fn elem_ty(t: &Ty) -> Ty {
    match t {
        Ty::Array(e) => (**e).clone(),
        _ => Ty::Never,
    }
}
