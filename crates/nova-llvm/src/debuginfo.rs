//! DWARF debug metadata (LLVM `!DI*` nodes) for `nova build --debug`.
//!
//! Emits a compile unit per program, a `DISubprogram` per NovaJS function
//! (named after the NovaJS function, linkage name `f<N>`), a `DILocation`
//! for every instruction (from HIR `Stmt::Loc` markers), and local
//! variables with DWARF types: integers, floats, bools, enums, structs
//! (with exact field offsets), tuples, optionals, and pointer types named
//! `string`, `array`, `map`, `tensor`, ... so debuggers can display them
//! (see `scripts/nova-gdb.py` for pretty-printers).

use nova_sema::hir::*;
use nova_syntax::{SourceMap, Span};
use std::collections::HashMap;
use std::fmt::Write;

pub struct DebugSources {
    pub sm: SourceMap,
    /// absolute directory used for relative file names
    pub dir: String,
}

pub(crate) struct Dbg {
    sources: DebugSources,
    pub next: usize,
    pub nodes: Vec<(usize, String)>,
    files: HashMap<u32, usize>,
    pub cu: usize,
    types: HashMap<Ty, usize>,
}

/// (size, align) in bytes, mirroring LLVM's default x86-64/aarch64 layout
pub(crate) fn layout(t: &Ty, p: &Program) -> (u64, u64) {
    match t {
        Ty::Int(k) => ((k.bits() / 8) as u64, (k.bits() / 8) as u64),
        Ty::F32 => (4, 4),
        Ty::F64 | Ty::Enum(_) => (8, 8),
        Ty::Bool | Ty::Void | Ty::Never => (1, 1),
        Ty::Struct(s) => agg(p.structs[*s].fields.iter().map(|f| &f.1), p),
        Ty::Tuple(ts) => agg(ts.iter(), p),
        Ty::Optional(t) => agg([Ty::Bool, (**t).clone()].iter(), p),
        Ty::Iface(_) => (16, 8),
        _ => (8, 8),
    }
}

fn agg<'a>(ts: impl Iterator<Item = &'a Ty>, p: &Program) -> (u64, u64) {
    let mut off = 0u64;
    let mut al = 1u64;
    for t in ts {
        let (s, a) = layout(t, p);
        off = off.div_ceil(a) * a + s;
        al = al.max(a);
    }
    (off.div_ceil(al) * al, al)
}

fn offsets<'a>(ts: impl Iterator<Item = &'a Ty>, p: &Program) -> Vec<u64> {
    let mut off = 0u64;
    let mut v = vec![];
    for t in ts {
        let (s, a) = layout(t, p);
        off = off.div_ceil(a) * a;
        v.push(off);
        off += s;
    }
    v
}

fn esc(s: &str) -> String {
    s.replace('\\', "\\5C").replace('"', "\\22")
}

impl Dbg {
    pub fn new(sources: DebugSources) -> Dbg {
        let mut d = Dbg { sources, next: 100, nodes: vec![], files: HashMap::new(), cu: 0, types: HashMap::new() };
        let f0 = d.file(0);
        let cu = d.add(format!(
            "distinct !DICompileUnit(language: DW_LANG_C99, file: !{f0}, producer: \"nova {}\", isOptimized: false, runtimeVersion: 0, emissionKind: FullDebug)",
            env!("CARGO_PKG_VERSION")
        ));
        d.cu = cu;
        d
    }

    pub fn add(&mut self, s: String) -> usize {
        let id = self.next;
        self.next += 1;
        self.nodes.push((id, s));
        id
    }

    pub fn file(&mut self, fid: u32) -> usize {
        if let Some(f) = self.files.get(&fid) {
            return *f;
        }
        let name = if (fid as usize) < self.sources.sm.files.len() { self.sources.sm.get(fid).name.clone() } else { "<unknown>".into() };
        let id = self.add(format!("!DIFile(filename: \"{}\", directory: \"{}\")", esc(&name), esc(&self.sources.dir)));
        self.files.insert(fid, id);
        id
    }

    pub fn line_col(&self, sp: Span) -> (usize, usize) {
        if (sp.file as usize) >= self.sources.sm.files.len() {
            return (1, 1);
        }
        let (l, c) = self.sources.sm.get(sp.file).line_col(sp.start as usize);
        (l + 1, c + 1)
    }

    pub fn subprogram(&mut self, name: &str, _linkage: &str, sp: Span) -> usize {
        let file = self.file(sp.file);
        let (line, _) = self.line_col(sp);
        let ty = self.add("!DISubroutineType(types: !{null})".into());
        let cu = self.cu;
        self.add(format!(
            "distinct !DISubprogram(name: \"{}\", scope: !{file}, file: !{file}, line: {line}, type: !{ty}, scopeLine: {line}, spFlags: DISPFlagDefinition, unit: !{cu})",
            esc(name)
        ))
    }

    pub fn location(&mut self, sp: Span, scope: usize) -> usize {
        let (l, c) = self.line_col(sp);
        self.add(format!("!DILocation(line: {l}, column: {c}, scope: !{scope})"))
    }

    pub fn variable(&mut self, name: &str, scope: usize, sp: Span, ty: usize, arg: Option<usize>) -> usize {
        let file = self.file(sp.file);
        let (line, _) = self.line_col(sp);
        let a = arg.map(|a| format!("arg: {}, ", a + 1)).unwrap_or_default();
        self.add(format!("!DILocalVariable(name: \"{}\", {a}scope: !{scope}, file: !{file}, line: {line}, type: !{ty})", esc(name)))
    }

    fn basic(&mut self, name: &str, bits: u64, enc: &str) -> usize {
        self.add(format!("!DIBasicType(name: \"{name}\", size: {bits}, encoding: {enc})"))
    }

    fn named_ptr(&mut self, name: &str, fields: &[(&str, usize, u64)]) -> usize {
        // pointer to a struct describing the runtime object header
        let mut members = vec![];
        let mut size = 0;
        for (fname, ty, off) in fields {
            members.push(self.add(format!("!DIDerivedType(tag: DW_TAG_member, name: \"{fname}\", baseType: !{ty}, size: 64, offset: {})", off * 8)));
            size = size.max(off + 8);
        }
        let elems = members.iter().map(|m| format!("!{m}")).collect::<Vec<_>>().join(", ");
        let el = self.add(format!("!{{{elems}}}"));
        let st = self.add(format!("!DICompositeType(tag: DW_TAG_structure_type, name: \"nova_{name}\", size: {}, elements: !{el})", size * 8));
        let ptr = self.add(format!("!DIDerivedType(tag: DW_TAG_pointer_type, baseType: !{st}, size: 64)"));
        self.add(format!("!DIDerivedType(tag: DW_TAG_typedef, name: \"{name}\", baseType: !{ptr})"))
    }

    pub fn ty(&mut self, t: &Ty, p: &Program) -> usize {
        if let Some(id) = self.types.get(t) {
            return *id;
        }
        let id = match t {
            Ty::Int(k) => self.basic(k.name(), k.bits() as u64, if k.signed() { "DW_ATE_signed" } else { "DW_ATE_unsigned" }),
            Ty::F32 => self.basic("float32", 32, "DW_ATE_float"),
            Ty::F64 => self.basic("float64", 64, "DW_ATE_float"),
            Ty::Bool => self.basic("bool", 8, "DW_ATE_boolean"),
            Ty::Void | Ty::Never | Ty::Nil => self.basic("void", 8, "DW_ATE_unsigned"),
            Ty::Str => {
                let i64t = self.ty(&Ty::INT, p);
                let ch = self.basic("char", 8, "DW_ATE_signed_char");
                let cp = self.add(format!("!DIDerivedType(tag: DW_TAG_pointer_type, baseType: !{ch}, size: 64)"));
                self.named_ptr("string", &[("len", i64t, 0), ("data", cp, 8)])
            }
            Ty::Array(et) => {
                // reserve the id first: element types may refer back to this array
                let id = self.next;
                self.next += 1;
                self.types.insert(t.clone(), id);
                let i64t = self.ty(&Ty::INT, p);
                let e = self.ty(et, p);
                let ep = self.add(format!("!DIDerivedType(tag: DW_TAG_pointer_type, baseType: !{e}, size: 64)"));
                let inner = self.named_ptr("array", &[("len", i64t, 0), ("cap", i64t, 8), ("data", ep, 16), ("esz", i64t, 24)]);
                let name = format!("{}", TyDisplay(t, p));
                self.nodes.push((id, format!("!DIDerivedType(tag: DW_TAG_typedef, name: \"{}\", baseType: !{inner})", esc(&name))));
                return id;
            }
            Ty::Struct(s) => {
                let id = self.next;
                self.next += 1;
                self.types.insert(t.clone(), id);
                let sd = p.structs[*s].clone();
                let offs = offsets(sd.fields.iter().map(|f| &f.1), p);
                let mut members = vec![];
                for ((fname, ft), off) in sd.fields.iter().zip(offs) {
                    let bt = self.ty(ft, p);
                    let (sz, _) = layout(ft, p);
                    members.push(self.add(format!("!DIDerivedType(tag: DW_TAG_member, name: \"{}\", baseType: !{bt}, size: {}, offset: {})", esc(fname), sz * 8, off * 8)));
                }
                let elems = members.iter().map(|m| format!("!{m}")).collect::<Vec<_>>().join(", ");
                let el = self.add(format!("!{{{elems}}}"));
                let (size, _) = layout(t, p);
                self.nodes.push((id, format!("!DICompositeType(tag: DW_TAG_structure_type, name: \"{}\", size: {}, elements: !{el})", esc(&sd.name), size * 8)));
                return id;
            }
            Ty::Tuple(_) | Ty::Optional(_) => {
                let (fields, names): (Vec<Ty>, Vec<String>) = match t {
                    Ty::Tuple(ts) => (ts.clone(), (0..ts.len()).map(|i| format!("_{i}")).collect()),
                    Ty::Optional(i) => (vec![Ty::Bool, (**i).clone()], vec!["present".into(), "value".into()]),
                    _ => unreachable!(),
                };
                let offs = offsets(fields.iter(), p);
                let mut members = vec![];
                for ((ft, n), off) in fields.iter().zip(names).zip(offs) {
                    let bt = self.ty(ft, p);
                    let (sz, _) = layout(ft, p);
                    members.push(self.add(format!("!DIDerivedType(tag: DW_TAG_member, name: \"{n}\", baseType: !{bt}, size: {}, offset: {})", sz * 8, off * 8)));
                }
                let elems = members.iter().map(|m| format!("!{m}")).collect::<Vec<_>>().join(", ");
                let el = self.add(format!("!{{{elems}}}"));
                let (size, _) = layout(t, p);
                let name = format!("{}", TyDisplay(t, p));
                self.add(format!("!DICompositeType(tag: DW_TAG_structure_type, name: \"{}\", size: {}, elements: !{el})", esc(&name), size * 8))
            }
            Ty::Enum(e) => {
                let mut items = vec![];
                for (i, v) in p.enums[*e].variants.iter().enumerate() {
                    items.push(self.add(format!("!DIEnumerator(name: \"{}\", value: {i})", esc(v))));
                }
                let elems = items.iter().map(|m| format!("!{m}")).collect::<Vec<_>>().join(", ");
                let el = self.add(format!("!{{{elems}}}"));
                let base = self.ty(&Ty::INT, p);
                self.add(format!("!DICompositeType(tag: DW_TAG_enumeration_type, name: \"{}\", size: 64, baseType: !{base}, elements: !{el})", esc(&p.enums[*e].name)))
            }
            other => {
                let name = format!("{}", TyDisplay(other, p));
                let v = self.basic("void", 8, "DW_ATE_unsigned");
                self.add(format!("!DIDerivedType(tag: DW_TAG_pointer_type, name: \"{}\", baseType: !{v}, size: 64)", esc(&name)))
            }
        };
        self.types.insert(t.clone(), id);
        id
    }

    pub fn finish(&mut self, out: &mut String) {
        let cu = self.cu;
        let _ = writeln!(out, "!llvm.dbg.cu = !{{!{cu}}}");
        let a = self.add("!{i32 7, !\"Dwarf Version\", i32 5}".into());
        let b = self.add("!{i32 2, !\"Debug Info Version\", i32 3}".into());
        let _ = writeln!(out, "!llvm.module.flags = !{{!{a}, !{b}}}");
        self.nodes.sort_by_key(|n| n.0);
        for (id, s) in &self.nodes {
            let _ = writeln!(out, "!{id} = {s}");
        }
    }
}
