//! Per-type generated helper functions: string conversion, JSON encoding,
//! interface printing and future thunks.

use super::builtins::elem_ty;
use super::*;

impl<'p> Gen<'p> {
    /// Name of a generated helper for `ty`, queueing it for generation.
    pub(crate) fn helper(&mut self, ty: &Ty, kind: &'static str) -> String {
        let name = format!("__{kind}_{}", mangle(ty, self.p));
        if self.helpers_done.insert(name.clone()) {
            self.helper_queue.push((name.clone(), ty.clone(), kind));
        }
        name
    }

    pub(crate) fn tostr(&mut self, v: V, ty: &Ty) -> V {
        match ty {
            Ty::Str => v,
            Ty::Int(k) => {
                let x = if k.bits() < 64 {
                    let ext = if k.signed() { "sext" } else { "zext" };
                    self.assign(format!("{ext} {} to i64", v.s()), "i64")
                } else {
                    v
                };
                let f = if k.signed() { "nova_str_from_i64" } else { "nova_str_from_u64" };
                self.call(f, "ptr", &[format!("i64 {}", x.op)])
            }
            Ty::F64 => self.call("nova_str_from_f64", "ptr", &[v.s()]),
            Ty::F32 => self.call("nova_str_from_f32", "ptr", &[v.s()]),
            Ty::Bool => {
                let (t, f) = (self.str_const("true"), self.str_const("false"));
                self.assign(format!("select i1 {}, ptr {t}, ptr {f}", v.op), "ptr")
            }
            Ty::Enum(e) => {
                let n = self.p.enums[*e].variants.len();
                let p = self.assign(format!("getelementptr inbounds [{n} x ptr], ptr @enum{e}.names, i64 0, i64 {}", v.op), "ptr");
                self.assign(format!("load ptr, ptr {}", p.op), "ptr")
            }
            Ty::Error => self.call("nova_error_tostr", "ptr", &[format!("ptr {}", v.op)]),
            Ty::Tensor => self.call("nova_tensor_tostr", "ptr", &[format!("ptr {}", v.op)]),
            Ty::Void | Ty::Never => V::new(self.str_const(""), "ptr"),
            Ty::Nil => V::new(self.str_const("nil"), "ptr"),
            Ty::Func(..) => V::new(self.str_const("<func>"), "ptr"),
            Ty::Chan(_) => V::new(self.str_const("<chan>"), "ptr"),
            Ty::Future(_) => V::new(self.str_const("<future>"), "ptr"),
            Ty::Opaque(n) => {
                let s = format!("<{n}>");
                V::new(self.str_const(&s), "ptr")
            }
            _ => {
                let h = self.helper(ty, "tostr");
                self.assign(format!("call ptr @{h}({})", v.s()), "ptr")
            }
        }
    }

    /// like tostr but strings are quoted (used inside collections)
    fn repr(&mut self, v: V, ty: &Ty) -> V {
        if *ty == Ty::Str {
            return self.call("nova_str_quote", "ptr", &[format!("ptr {}", v.op)]);
        }
        self.tostr(v, ty)
    }

    pub(crate) fn json(&mut self, v: V, ty: &Ty) -> V {
        match ty {
            Ty::Str => self.call("nova_json_quote", "ptr", &[format!("ptr {}", v.op)]),
            Ty::Int(_) | Ty::Bool => self.tostr(v, ty),
            Ty::F64 => self.call("nova_json_f64", "ptr", &[v.s()]),
            Ty::F32 => {
                let d = self.assign(format!("fpext float {} to double", v.op), "double");
                self.call("nova_json_f64", "ptr", &[d.s()])
            }
            Ty::Enum(_) => {
                let s = self.tostr(v, ty);
                self.call("nova_json_quote", "ptr", &[format!("ptr {}", s.op)])
            }
            Ty::Error => self.call("nova_error_json", "ptr", &[format!("ptr {}", v.op)]),
            Ty::Tensor => self.call("nova_tensor_json", "ptr", &[format!("ptr {}", v.op)]),
            Ty::Array(_) | Ty::Struct(_) | Ty::Tuple(_) | Ty::Optional(_) | Ty::Map(..) => {
                let h = self.helper(ty, "json");
                self.assign(format!("call ptr @{h}({})", v.s()), "ptr")
            }
            _ => V::new(self.str_const("null"), "ptr"),
        }
    }

    fn sb_lit(&mut self, sb: &V, s: &str) {
        let c = self.str_const(s);
        self.call("nova_sb_push", "void", &[format!("ptr {}", sb.op), format!("ptr {c}")]);
    }
    fn sb_push(&mut self, sb: &V, v: &V) {
        self.call("nova_sb_push", "void", &[format!("ptr {}", sb.op), format!("ptr {}", v.op)]);
    }

    pub(crate) fn gen_helper(&mut self, name: &str, ty: &Ty, kind: &'static str) {
        let saved = self.f.take();
        let ret_ty = match kind {
            "futthunk" => Ty::Void,
            _ => Ty::Str,
        };
        self.f = Some(FnState {
            body: String::new(),
            allocas: String::new(),
            tmp: 0,
            label: 0,
            terminated: false,
            slots: vec![],
            loops: vec![],
            defer_depth: None,
            ret: ret_ty,
            ovf_label: None,
            fid: self.p.entry,
            cur: "start".into(),
            usings: vec![],
            sp: None,
            loc: None,
        });
        let lt = self.llty_val(ty);
        let params;
        match kind {
            "futthunk" => {
                params = "ptr %p0, ptr %p1".to_string();
                let clo = V::new("%p0", "ptr");
                let r = self.call_closure(&clo, vec![], ty);
                if *ty != Ty::Void {
                    self.emit(format!("store {}, ptr %p1", r.s()));
                }
                self.term("ret void");
            }
            "tostrp" => {
                params = "ptr %p0".to_string();
                let v = self.assign(format!("load {lt}, ptr %p0"), lt.clone());
                let s = self.tostr(v, ty);
                self.term(format!("ret ptr {}", s.op));
            }
            "tostr" => {
                params = format!("{lt} %p0");
                let v = V::new("%p0", lt.clone());
                let s = self.gen_tostr_body(v, ty);
                self.term(format!("ret ptr {}", s.op));
            }
            "json" => {
                params = format!("{lt} %p0");
                let v = V::new("%p0", lt.clone());
                let s = self.gen_json_body(v, ty);
                self.term(format!("ret ptr {}", s.op));
            }
            _ => unreachable!(),
        }
        let st = self.f.take().unwrap();
        let ret = if kind == "futthunk" { "void" } else { "ptr" };
        let _ = writeln!(self.funcs, "define internal {ret} @{name}({params}) {{\nentry:\n{}  br label %start\nstart:\n{}}}\n", st.allocas, st.body);
        self.f = saved;
    }

    fn gen_tostr_body(&mut self, v: V, ty: &Ty) -> V {
        let sb = self.call("nova_sb_new", "ptr", &[]);
        match ty {
            Ty::Array(_) => {
                let et = elem_ty(ty);
                let elt = self.llty_val(&et);
                self.sb_lit(&sb, "[");
                let n = self.arr_len(&v);
                self.counted_loop(&n, |g, i| {
                    let nz = g.assign(format!("icmp ne i64 {}, 0", i.op), "i1");
                    let (ls, lc) = (g.label("sep"), g.label("item"));
                    g.term(format!("br i1 {}, label %{ls}, label %{lc}", nz.op));
                    g.start_block(&ls);
                    g.sb_lit(&sb, ", ");
                    g.start_block(&lc);
                    let d = g.arr_data(&v);
                    let p = g.assign(format!("getelementptr inbounds {elt}, ptr {}, i64 {}", d.op, i.op), "ptr");
                    let x = g.assign(format!("load {elt}, ptr {}", p.op), elt.clone());
                    let s = g.repr(x, &et);
                    g.sb_push(&sb, &s);
                });
                self.sb_lit(&sb, "]");
            }
            Ty::Struct(sid) => {
                let sd = self.p.structs[*sid].clone();
                if sd.anonymous {
                    self.sb_lit(&sb, "{");
                } else {
                    let h = format!("{}{{", sd.name);
                    self.sb_lit(&sb, &h);
                }
                for (i, (fname, ft)) in sd.fields.iter().enumerate() {
                    let pre = if i == 0 { format!("{fname}: ") } else { format!(", {fname}: ") };
                    self.sb_lit(&sb, &pre);
                    let x = self.assign(format!("extractvalue {}, {i}", v.s()), self.llty_val(ft));
                    let s = self.repr(x, ft);
                    self.sb_push(&sb, &s);
                }
                self.sb_lit(&sb, "}");
            }
            Ty::Tuple(ts) => {
                self.sb_lit(&sb, "(");
                for (i, ft) in ts.iter().enumerate() {
                    if i > 0 {
                        self.sb_lit(&sb, ", ");
                    }
                    let x = self.assign(format!("extractvalue {}, {i}", v.s()), self.llty_val(ft));
                    let s = self.repr(x, ft);
                    self.sb_push(&sb, &s);
                }
                self.sb_lit(&sb, ")");
            }
            Ty::Optional(inner) => {
                let has = self.assign(format!("extractvalue {}, 0", v.s()), "i1");
                let (ly, ln, le) = (self.label("opt.some"), self.label("opt.nil"), self.label("opt.end"));
                self.term(format!("br i1 {}, label %{ly}, label %{ln}", has.op));
                self.start_block(&ly);
                let x = self.assign(format!("extractvalue {}, 1", v.s()), self.llty_val(inner));
                let s = self.tostr(x, inner);
                self.sb_push(&sb, &s);
                self.term(format!("br label %{le}"));
                self.start_block(&ln);
                self.sb_lit(&sb, "nil");
                self.term(format!("br label %{le}"));
                self.start_block(&le);
            }
            Ty::Map(k, val) => {
                let (k, val) = ((**k).clone(), (**val).clone());
                self.sb_lit(&sb, "{");
                let n = self.call("nova_map_len", "i64", &[format!("ptr {}", v.op)]);
                let vlt = self.llty_val(&val);
                self.counted_loop(&n, |g, i| {
                    let nz = g.assign(format!("icmp ne i64 {}, 0", i.op), "i1");
                    let (ls, lc) = (g.label("sep"), g.label("item"));
                    g.term(format!("br i1 {}, label %{ls}, label %{lc}", nz.op));
                    g.start_block(&ls);
                    g.sb_lit(&sb, ", ");
                    g.start_block(&lc);
                    let ks = g.map_key_str(&v, i, &k, true);
                    g.sb_push(&sb, &ks);
                    g.sb_lit(&sb, ": ");
                    let vp = g.call("nova_map_val_at", "ptr", &[format!("ptr {}", v.op), format!("i64 {}", i.op)]);
                    let x = g.assign(format!("load {vlt}, ptr {}", vp.op), vlt.clone());
                    let s = g.repr(x, &val);
                    g.sb_push(&sb, &s);
                });
                self.sb_lit(&sb, "}");
            }
            Ty::Iface(_) => {
                let data = self.assign(format!("extractvalue {}, 0", v.s()), "ptr");
                let vt = self.assign(format!("extractvalue {}, 1", v.s()), "ptr");
                let isnull = self.assign(format!("icmp eq ptr {}, null", vt.op), "i1");
                let (ly, ln, le) = (self.label("if.val"), self.label("if.nil"), self.label("if.end"));
                self.term(format!("br i1 {}, label %{ln}, label %{ly}", isnull.op));
                self.start_block(&ly);
                let fp = self.assign(format!("load ptr, ptr {}", vt.op), "ptr");
                let s = self.assign(format!("call ptr {}(ptr {})", fp.op, data.op), "ptr");
                self.sb_push(&sb, &s);
                self.term(format!("br label %{le}"));
                self.start_block(&ln);
                self.sb_lit(&sb, "nil");
                self.term(format!("br label %{le}"));
                self.start_block(&le);
            }
            _ => self.sb_lit(&sb, "?"),
        }
        self.call("nova_sb_finish", "ptr", &[format!("ptr {}", sb.op)])
    }

    /// key at index i of a map as a string (quoted if `quote` and string key)
    fn map_key_str(&mut self, m: &V, i: &V, k: &Ty, quote: bool) -> V {
        if *k == Ty::Str {
            let s = self.call("nova_map_key_at_s", "ptr", &[format!("ptr {}", m.op), format!("i64 {}", i.op)]);
            if quote {
                return self.call("nova_str_quote", "ptr", &[format!("ptr {}", s.op)]);
            }
            return s;
        }
        let raw = self.call("nova_map_key_at_i", "i64", &[format!("ptr {}", m.op), format!("i64 {}", i.op)]);
        let kv = self.from_i64(raw, k);
        self.tostr(kv, k)
    }

    fn gen_json_body(&mut self, v: V, ty: &Ty) -> V {
        let sb = self.call("nova_sb_new", "ptr", &[]);
        match ty {
            Ty::Array(_) => {
                let et = elem_ty(ty);
                let elt = self.llty_val(&et);
                self.sb_lit(&sb, "[");
                let n = self.arr_len(&v);
                self.counted_loop(&n, |g, i| {
                    let nz = g.assign(format!("icmp ne i64 {}, 0", i.op), "i1");
                    let (ls, lc) = (g.label("sep"), g.label("item"));
                    g.term(format!("br i1 {}, label %{ls}, label %{lc}", nz.op));
                    g.start_block(&ls);
                    g.sb_lit(&sb, ",");
                    g.start_block(&lc);
                    let d = g.arr_data(&v);
                    let p = g.assign(format!("getelementptr inbounds {elt}, ptr {}, i64 {}", d.op, i.op), "ptr");
                    let x = g.assign(format!("load {elt}, ptr {}", p.op), elt.clone());
                    let s = g.json(x, &et);
                    g.sb_push(&sb, &s);
                });
                self.sb_lit(&sb, "]");
            }
            Ty::Struct(sid) => {
                let sd = self.p.structs[*sid].clone();
                self.sb_lit(&sb, "{");
                for (i, (fname, ft)) in sd.fields.iter().enumerate() {
                    let key = format!("{}{}:", if i == 0 { "" } else { "," }, json_quote(fname));
                    self.sb_lit(&sb, &key);
                    let x = self.assign(format!("extractvalue {}, {i}", v.s()), self.llty_val(ft));
                    let s = self.json(x, ft);
                    self.sb_push(&sb, &s);
                }
                self.sb_lit(&sb, "}");
            }
            Ty::Tuple(ts) => {
                self.sb_lit(&sb, "[");
                for (i, ft) in ts.iter().enumerate() {
                    if i > 0 {
                        self.sb_lit(&sb, ",");
                    }
                    let x = self.assign(format!("extractvalue {}, {i}", v.s()), self.llty_val(ft));
                    let s = self.json(x, ft);
                    self.sb_push(&sb, &s);
                }
                self.sb_lit(&sb, "]");
            }
            Ty::Optional(inner) => {
                let has = self.assign(format!("extractvalue {}, 0", v.s()), "i1");
                let (ly, ln, le) = (self.label("opt.some"), self.label("opt.nil"), self.label("opt.end"));
                self.term(format!("br i1 {}, label %{ly}, label %{ln}", has.op));
                self.start_block(&ly);
                let x = self.assign(format!("extractvalue {}, 1", v.s()), self.llty_val(inner));
                let s = self.json(x, inner);
                self.sb_push(&sb, &s);
                self.term(format!("br label %{le}"));
                self.start_block(&ln);
                self.sb_lit(&sb, "null");
                self.term(format!("br label %{le}"));
                self.start_block(&le);
            }
            Ty::Map(k, val) => {
                let (k, val) = ((**k).clone(), (**val).clone());
                self.sb_lit(&sb, "{");
                let n = self.call("nova_map_len", "i64", &[format!("ptr {}", v.op)]);
                let vlt = self.llty_val(&val);
                self.counted_loop(&n, |g, i| {
                    let nz = g.assign(format!("icmp ne i64 {}, 0", i.op), "i1");
                    let (ls, lc) = (g.label("sep"), g.label("item"));
                    g.term(format!("br i1 {}, label %{ls}, label %{lc}", nz.op));
                    g.start_block(&ls);
                    g.sb_lit(&sb, ",");
                    g.start_block(&lc);
                    let ks = g.map_key_str(&v, i, &k, false);
                    let q = g.call("nova_json_quote", "ptr", &[format!("ptr {}", ks.op)]);
                    g.sb_push(&sb, &q);
                    g.sb_lit(&sb, ":");
                    let vp = g.call("nova_map_val_at", "ptr", &[format!("ptr {}", v.op), format!("i64 {}", i.op)]);
                    let x = g.assign(format!("load {vlt}, ptr {}", vp.op), vlt.clone());
                    let s = g.json(x, &val);
                    g.sb_push(&sb, &s);
                });
                self.sb_lit(&sb, "}");
            }
            _ => self.sb_lit(&sb, "null"),
        }
        self.call("nova_sb_finish", "ptr", &[format!("ptr {}", sb.op)])
    }
}

fn json_quote(s: &str) -> String {
    let mut o = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            c if (c as u32) < 0x20 => o.push_str(&format!("\\u{:04x}", c as u32)),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}
