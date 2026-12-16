//! Recursive-descent + Pratt parser with error recovery.

use crate::ast::*;
use crate::lexer::{Lexer, TemplatePart, Tok, Token};
use crate::source::{Diagnostic, Span};

pub struct Parser<'a> {
    toks: Vec<Token>,
    pos: usize,
    file: u32,
    next_id: &'a mut u32,
    pub diags: Vec<Diagnostic>,
    no_struct: bool,
}

type PResult<T> = Result<T, ()>;

impl<'a> Parser<'a> {
    pub fn new(toks: Vec<Token>, file: u32, next_id: &'a mut u32) -> Parser<'a> {
        Parser { toks, pos: 0, file, next_id, diags: vec![], no_struct: false }
    }

    // ---------- token helpers ----------
    fn peek(&self) -> &Tok {
        &self.toks[self.pos.min(self.toks.len() - 1)].tok
    }
    fn peek_n(&self, n: usize) -> &Tok {
        &self.toks[(self.pos + n).min(self.toks.len() - 1)].tok
    }
    fn span(&self) -> Span {
        self.toks[self.pos.min(self.toks.len() - 1)].span
    }
    fn prev_span(&self) -> Span {
        self.toks[self.pos.saturating_sub(1)].span
    }
    fn bump(&mut self) -> Token {
        let t = self.toks[self.pos.min(self.toks.len() - 1)].clone();
        if self.pos < self.toks.len() - 1 {
            self.pos += 1;
        }
        t
    }
    fn at(&self, t: &Tok) -> bool {
        self.peek() == t
    }
    fn eat(&mut self, t: &Tok) -> bool {
        if self.at(t) {
            self.bump();
            true
        } else {
            false
        }
    }
    fn describe(t: &Tok) -> String {
        match t {
            Tok::Ident(s) => format!("identifier `{s}`"),
            Tok::Int(v) => format!("integer `{v}`"),
            Tok::Float(v) => format!("number `{v}`"),
            Tok::Str(_) => "string literal".into(),
            Tok::Template(_) => "template literal".into(),
            Tok::Semi => "end of statement".into(),
            Tok::Eof => "end of file".into(),
            other => format!("`{}`", tok_text(other)),
        }
    }
    fn err<T>(&mut self, msg: impl Into<String>) -> PResult<T> {
        let sp = self.span();
        self.diags.push(Diagnostic::error(sp, msg));
        Err(())
    }
    fn expect(&mut self, t: Tok) -> PResult<Span> {
        if self.at(&t) {
            Ok(self.bump().span)
        } else {
            let found = Self::describe(self.peek());
            let mut d = Diagnostic::error(self.span(), format!("expected `{}`, found {found}", tok_text(&t)));
            if t == Tok::RParen || t == Tok::RBrace || t == Tok::RBracket {
                d = d.with_help("check for a missing closing delimiter or a stray token");
            }
            self.diags.push(d);
            Err(())
        }
    }
    fn ident(&mut self) -> PResult<(String, Span)> {
        match self.peek().clone() {
            Tok::Ident(s) => {
                let sp = self.bump().span;
                Ok((s, sp))
            }
            other => {
                let d = Self::describe(&other);
                self.err(format!("expected identifier, found {d}"))
            }
        }
    }
    fn skip_semis(&mut self) {
        while self.eat(&Tok::Semi) {}
    }
    fn new_id(&mut self) -> ExprId {
        let id = *self.next_id;
        *self.next_id += 1;
        id
    }
    fn mk(&mut self, kind: ExprKind, span: Span) -> Expr {
        Expr { id: self.new_id(), kind, span }
    }

    /// Skip tokens until a likely statement boundary.
    fn recover(&mut self) {
        let mut depth = 0i32;
        loop {
            match self.peek() {
                Tok::Eof => return,
                Tok::LBrace => depth += 1,
                Tok::RBrace => {
                    if depth == 0 {
                        return;
                    }
                    depth -= 1;
                    if depth == 0 {
                        self.bump();
                        return;
                    }
                }
                Tok::Semi if depth == 0 => {
                    self.bump();
                    return;
                }
                _ => {}
            }
            self.bump();
        }
    }

    // ---------- module ----------
    pub fn parse_module(&mut self) -> Module {
        let mut items = vec![];
        self.skip_semis();
        while !self.at(&Tok::Eof) {
            let before = self.pos;
            match self.parse_item() {
                Ok(it) => items.push(it),
                Err(()) => {
                    self.recover();
                    if self.pos == before {
                        self.bump();
                    }
                }
            }
            self.skip_semis();
        }
        Module { items }
    }

    fn parse_item(&mut self) -> PResult<Item> {
        match self.peek() {
            Tok::Func if !matches!(self.peek_n(1), Tok::LParen) || self.is_method_decl() => Ok(Item::Func(self.parse_func(false)?)),
            Tok::Async if matches!(self.peek_n(1), Tok::Func) => {
                self.bump();
                Ok(Item::Func(self.parse_func(true)?))
            }
            Tok::Ident(w) if w == "export" && matches!(self.peek_n(1), Tok::Func) => {
                self.bump();
                let mut f = self.parse_func(false)?;
                f.exported = true;
                Ok(Item::Func(f))
            }
            Tok::Struct => Ok(Item::Struct(self.parse_struct()?)),
            Tok::Interface => Ok(Item::Interface(self.parse_interface()?)),
            Tok::Enum => Ok(Item::Enum(self.parse_enum()?)),
            Tok::Import => {
                let start = self.bump().span;
                let path = match self.peek().clone() {
                    Tok::Str(s) => {
                        self.bump();
                        s
                    }
                    Tok::Ident(s) => {
                        self.bump();
                        s
                    }
                    _ => return self.err("expected module path after `import`"),
                };
                let alias = if matches!(self.peek(), Tok::Ident(s) if s == "as") {
                    self.bump();
                    Some(self.ident()?.0)
                } else {
                    None
                };
                Ok(Item::Import(path, alias, start.to(self.prev_span())))
            }
            _ => Ok(Item::Stmt(self.parse_stmt()?)),
        }
    }

    /// `func (recv: T) name(` vs anonymous `func(a: int) {` at statement level
    fn is_method_decl(&self) -> bool {
        // func ( ident : Type ) ident (
        let mut i = self.pos + 2;
        let mut depth = 1;
        while i < self.toks.len() {
            match self.toks[i].tok {
                Tok::LParen => depth += 1,
                Tok::RParen => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                Tok::Eof => return false,
                _ => {}
            }
            i += 1;
        }
        matches!(self.toks.get(i + 1).map(|t| &t.tok), Some(Tok::Ident(_)))
    }

    fn parse_tparams(&mut self) -> PResult<Vec<(String, Option<String>)>> {
        let mut out = vec![];
        if self.eat(&Tok::Lt) {
            loop {
                let (n, _) = self.ident()?;
                let bound = if self.eat(&Tok::Colon) { Some(self.ident()?.0) } else { None };
                out.push((n, bound));
                if !self.eat(&Tok::Comma) {
                    break;
                }
            }
            self.expect(Tok::Gt)?;
        }
        Ok(out)
    }

    fn parse_params(&mut self) -> PResult<Vec<Param>> {
        self.expect(Tok::LParen)?;
        let mut params = vec![];
        while !self.at(&Tok::RParen) {
            let variadic = self.eat(&Tok::DotDotDot);
            let (name, sp) = self.ident()?;
            let ty = if self.eat(&Tok::Colon) { Some(self.parse_type()?) } else { None };
            params.push(Param { name, ty, variadic, span: sp });
            if !self.eat(&Tok::Comma) {
                break;
            }
        }
        self.expect(Tok::RParen)?;
        Ok(params)
    }

    fn parse_func(&mut self, is_async: bool) -> PResult<FuncDecl> {
        let start = self.expect(Tok::Func)?;
        let receiver = if self.at(&Tok::LParen) {
            let mut ps = self.parse_params()?;
            if ps.len() != 1 {
                let sp = self.prev_span();
                self.diags.push(Diagnostic::error(sp, "a method receiver must be exactly one parameter"));
                return Err(());
            }
            Some(ps.remove(0))
        } else {
            None
        };
        let (name, name_span) = self.ident()?;
        let tparams = self.parse_tparams()?;
        let params = self.parse_params()?;
        let ret = if self.eat(&Tok::Colon) { Some(self.parse_type()?) } else { None };
        let body = self.parse_block()?;
        let span = start.to(body.span);
        Ok(FuncDecl { name, name_span, tparams, receiver, params, ret, body, is_async, exported: false, span })
    }

    fn parse_struct(&mut self) -> PResult<StructDecl> {
        let start = self.expect(Tok::Struct)?;
        let (name, _) = self.ident()?;
        let tparams = self.parse_tparams()?;
        self.expect(Tok::LBrace)?;
        let mut fields = vec![];
        loop {
            while self.eat(&Tok::Semi) || self.eat(&Tok::Comma) {}
            if self.at(&Tok::RBrace) {
                break;
            }
            let (fname, fsp) = self.ident()?;
            self.expect(Tok::Colon)?;
            let ty = self.parse_type()?;
            let default = if self.eat(&Tok::Eq) { Some(self.parse_expr()?) } else { None };
            fields.push(FieldDecl { name: fname, ty, default, span: fsp });
        }
        let end = self.expect(Tok::RBrace)?;
        Ok(StructDecl { name, tparams, fields, span: start.to(end) })
    }

    fn parse_interface(&mut self) -> PResult<InterfaceDecl> {
        let start = self.expect(Tok::Interface)?;
        let (name, _) = self.ident()?;
        self.expect(Tok::LBrace)?;
        let mut methods = vec![];
        let mut embeds = vec![];
        loop {
            self.skip_semis();
            if self.at(&Tok::RBrace) {
                break;
            }
            if self.at(&Tok::Func) {
                let s = self.bump().span;
                let (mname, _) = self.ident()?;
                let params = self.parse_params()?;
                let ret = if self.eat(&Tok::Colon) { Some(self.parse_type()?) } else { None };
                methods.push(InterfaceMethod { name: mname, params, ret, span: s.to(self.prev_span()) });
            } else {
                embeds.push(self.ident()?.0);
            }
        }
        let end = self.expect(Tok::RBrace)?;
        Ok(InterfaceDecl { name, methods, embeds, span: start.to(end) })
    }

    fn parse_enum(&mut self) -> PResult<EnumDecl> {
        let start = self.expect(Tok::Enum)?;
        let (name, _) = self.ident()?;
        self.expect(Tok::LBrace)?;
        let mut variants = vec![];
        loop {
            while self.eat(&Tok::Semi) || self.eat(&Tok::Comma) {}
            if self.at(&Tok::RBrace) {
                break;
            }
            variants.push(self.ident()?);
        }
        let end = self.expect(Tok::RBrace)?;
        Ok(EnumDecl { name, variants, span: start.to(end) })
    }

    // ---------- types ----------
    pub fn parse_type(&mut self) -> PResult<TypeExpr> {
        let start = self.span();
        let mut ty = match self.peek().clone() {
            Tok::Ident(name) => {
                self.bump();
                let mut args = vec![];
                if self.at(&Tok::Lt) {
                    self.bump();
                    loop {
                        args.push(self.parse_type()?);
                        if !self.eat(&Tok::Comma) {
                            break;
                        }
                    }
                    self.expect(Tok::Gt)?;
                }
                TypeExpr::Named { name, args, span: start.to(self.prev_span()) }
            }
            Tok::Chan => {
                self.bump();
                self.expect(Tok::Lt)?;
                let inner = self.parse_type()?;
                self.expect(Tok::Gt)?;
                TypeExpr::Named { name: "chan".into(), args: vec![inner], span: start.to(self.prev_span()) }
            }
            Tok::LParen => {
                self.bump();
                let mut tys = vec![];
                while !self.at(&Tok::RParen) {
                    tys.push(self.parse_type()?);
                    if !self.eat(&Tok::Comma) {
                        break;
                    }
                }
                self.expect(Tok::RParen)?;
                if tys.len() == 1 {
                    tys.pop().unwrap()
                } else {
                    TypeExpr::Tuple(tys, start.to(self.prev_span()))
                }
            }
            Tok::LBracket => {
                self.bump();
                self.expect(Tok::RBracket)?;
                let inner = self.parse_type()?;
                TypeExpr::Array(Box::new(inner), start.to(self.prev_span()))
            }
            Tok::Func => {
                self.bump();
                self.expect(Tok::LParen)?;
                let mut tys = vec![];
                while !self.at(&Tok::RParen) {
                    tys.push(self.parse_type()?);
                    if !self.eat(&Tok::Comma) {
                        break;
                    }
                }
                self.expect(Tok::RParen)?;
                let ret = if self.eat(&Tok::Colon) { Some(Box::new(self.parse_type()?)) } else { None };
                TypeExpr::Func(tys, ret, start.to(self.prev_span()))
            }
            other => {
                let d = Self::describe(&other);
                return self.err(format!("expected a type, found {d}"));
            }
        };
        loop {
            if self.at(&Tok::LBracket) && matches!(self.peek_n(1), Tok::RBracket) {
                self.bump();
                self.bump();
                ty = TypeExpr::Array(Box::new(ty), start.to(self.prev_span()));
            } else if self.at(&Tok::Question) {
                self.bump();
                ty = TypeExpr::Optional(Box::new(ty), start.to(self.prev_span()));
            } else {
                break;
            }
        }
        Ok(ty)
    }

    /// Speculatively parse `<T, U>` followed by one of `follow`; restore on failure.
    fn try_type_args(&mut self, follow: &[Tok]) -> Option<Vec<TypeExpr>> {
        if !self.at(&Tok::Lt) {
            return None;
        }
        let save = self.pos;
        let ndiag = self.diags.len();
        self.bump();
        let mut args = vec![];
        let ok = (|| -> PResult<()> {
            loop {
                args.push(self.parse_type()?);
                if !self.eat(&Tok::Comma) {
                    break;
                }
            }
            self.expect(Tok::Gt)?;
            Ok(())
        })();
        if ok.is_ok() && follow.contains(self.peek()) {
            Some(args)
        } else {
            self.pos = save;
            self.diags.truncate(ndiag);
            None
        }
    }

    // ---------- statements ----------
    pub fn parse_block(&mut self) -> PResult<Block> {
        let start = self.expect(Tok::LBrace)?;
        let saved = self.no_struct;
        self.no_struct = false;
        let mut stmts = vec![];
        self.skip_semis();
        while !self.at(&Tok::RBrace) && !self.at(&Tok::Eof) {
            let before = self.pos;
            match self.parse_stmt() {
                Ok(s) => stmts.push(s),
                Err(()) => {
                    self.recover();
                    if self.pos == before {
                        self.bump();
                    }
                }
            }
            self.skip_semis();
        }
        self.no_struct = saved;
        let end = self.expect(Tok::RBrace)?;
        Ok(Block { stmts, span: start.to(end) })
    }

    fn end_stmt(&mut self) -> PResult<()> {
        if self.eat(&Tok::Semi) || self.at(&Tok::RBrace) || self.at(&Tok::Eof) {
            Ok(())
        } else {
            let d = Self::describe(self.peek());
            let sp = self.span();
            self.diags.push(Diagnostic::error(sp, format!("expected end of statement, found {d}")).with_help("put each statement on its own line or separate them with `;`"));
            Err(())
        }
    }

    fn parse_stmt(&mut self) -> PResult<Stmt> {
        let start = self.span();
        let kind = match self.peek() {
            Tok::Let | Tok::Const => {
                let is_const = self.bump().tok == Tok::Const;
                let mut names = vec![self.ident()?];
                while self.eat(&Tok::Comma) {
                    names.push(self.ident()?);
                }
                let ty = if self.eat(&Tok::Colon) { Some(self.parse_type()?) } else { None };
                let init = if self.eat(&Tok::Eq) { Some(self.parse_expr()?) } else { None };
                self.end_stmt()?;
                StmtKind::Let { names, ty, init, is_const }
            }
            Tok::If => return self.parse_if(),
            Tok::While => {
                self.bump();
                let cond = self.parse_expr_no_struct()?;
                let body = self.parse_block()?;
                StmtKind::While { cond, body }
            }
            Tok::For => return self.parse_for(),
            Tok::Return => {
                self.bump();
                let mut vals = vec![];
                if !self.at(&Tok::Semi) && !self.at(&Tok::RBrace) && !self.at(&Tok::Eof) {
                    vals.push(self.parse_expr()?);
                    while self.eat(&Tok::Comma) {
                        vals.push(self.parse_expr()?);
                    }
                }
                self.end_stmt()?;
                StmtKind::Return(vals)
            }
            Tok::Break => {
                self.bump();
                self.end_stmt()?;
                StmtKind::Break
            }
            Tok::Continue => {
                self.bump();
                self.end_stmt()?;
                StmtKind::Continue
            }
            Tok::LBrace => StmtKind::Block(self.parse_block()?),
            Tok::Defer => {
                self.bump();
                let e = if self.at(&Tok::LBrace) { self.block_lambda()? } else { self.parse_expr()? };
                self.end_stmt()?;
                StmtKind::Defer(e)
            }
            Tok::Spawn => {
                self.bump();
                let e = if self.at(&Tok::LBrace) { self.block_lambda()? } else { self.parse_expr()? };
                self.end_stmt()?;
                StmtKind::Spawn(e)
            }
            Tok::Group => {
                self.bump();
                StmtKind::Group(self.parse_block()?)
            }
            Tok::Ident(w) if w == "using" && matches!(self.peek_n(1), Tok::Ident(_)) && self.peek_n(2) == &Tok::Eq => {
                self.bump();
                let name = self.ident()?;
                self.expect(Tok::Eq)?;
                let init = self.parse_expr_no_struct()?;
                let body = self.parse_block()?;
                StmtKind::Using { name, init, body }
            }
            Tok::Func if matches!(self.peek_n(1), Tok::Ident(_)) => {
                // nested named function → `let name = func...`
                let f = self.parse_func(false)?;
                let span = f.span;
                let lam = Expr { id: self.new_id(), kind: ExprKind::Lambda { params: f.params, ret: f.ret, body: Body::Block(f.body), is_async: false }, span };
                StmtKind::Let { names: vec![(f.name, f.name_span)], ty: None, init: Some(lam), is_const: true }
            }
            _ => {
                let k = self.parse_simple_stmt()?;
                self.end_stmt()?;
                k
            }
        };
        Ok(Stmt { kind, span: start.to(self.prev_span()) })
    }

    fn block_lambda(&mut self) -> PResult<Expr> {
        let b = self.parse_block()?;
        let sp = b.span;
        Ok(self.mk(ExprKind::Lambda { params: vec![], ret: None, body: Body::Block(b), is_async: false }, sp))
    }

    /// expression statements, assignments, short declarations, inc/dec
    fn parse_simple_stmt(&mut self) -> PResult<StmtKind> {
        let first = self.parse_expr()?;
        let mut lhs = vec![first];
        while self.eat(&Tok::Comma) {
            lhs.push(self.parse_expr()?);
        }
        match self.peek().clone() {
            Tok::ColonEq => {
                self.bump();
                let mut names = vec![];
                for e in &lhs {
                    match &e.kind {
                        ExprKind::Ident(n) => names.push((n.clone(), e.span)),
                        _ => {
                            self.diags.push(Diagnostic::error(e.span, "left side of `:=` must be a name"));
                            return Err(());
                        }
                    }
                }
                let init = self.parse_expr_list()?;
                Ok(StmtKind::Let { names, ty: None, init: Some(init), is_const: false })
            }
            Tok::Eq => {
                self.bump();
                let value = self.parse_expr_list()?;
                if lhs.len() == 1 {
                    Ok(StmtKind::Assign { op: AssignOp::Set, target: lhs.pop().unwrap(), value })
                } else {
                    Ok(StmtKind::MultiAssign { targets: lhs, value })
                }
            }
            t @ (Tok::PlusEq | Tok::MinusEq | Tok::StarEq | Tok::SlashEq | Tok::PercentEq) => {
                self.bump();
                let op = match t {
                    Tok::PlusEq => AssignOp::Add,
                    Tok::MinusEq => AssignOp::Sub,
                    Tok::StarEq => AssignOp::Mul,
                    Tok::SlashEq => AssignOp::Div,
                    _ => AssignOp::Rem,
                };
                let value = self.parse_expr()?;
                if lhs.len() != 1 {
                    return self.err("compound assignment takes a single target");
                }
                Ok(StmtKind::Assign { op, target: lhs.pop().unwrap(), value })
            }
            Tok::PlusPlus | Tok::MinusMinus => {
                let inc = self.bump().tok == Tok::PlusPlus;
                Ok(StmtKind::IncDec { target: lhs.pop().unwrap(), inc })
            }
            _ => {
                if lhs.len() != 1 {
                    return self.err("expected `=` or `:=` after a list of expressions");
                }
                Ok(StmtKind::Expr(lhs.pop().unwrap()))
            }
        }
    }

    fn parse_expr_list(&mut self) -> PResult<Expr> {
        let first = self.parse_expr()?;
        if !self.at(&Tok::Comma) {
            return Ok(first);
        }
        let mut items = vec![first];
        while self.eat(&Tok::Comma) {
            items.push(self.parse_expr()?);
        }
        let sp = items[0].span.to(items.last().unwrap().span);
        Ok(self.mk(ExprKind::Tuple(items), sp))
    }

    fn parse_if(&mut self) -> PResult<Stmt> {
        let start = self.expect(Tok::If)?;
        let cond = self.parse_expr_no_struct()?;
        let then = self.parse_block()?;
        let els = if self.eat(&Tok::Else) {
            if self.at(&Tok::If) {
                Some(Box::new(self.parse_if()?))
            } else {
                let b = self.parse_block()?;
                let sp = b.span;
                Some(Box::new(Stmt { kind: StmtKind::Block(b), span: sp }))
            }
        } else {
            None
        };
        Ok(Stmt { kind: StmtKind::If { cond, then, els }, span: start.to(self.prev_span()) })
    }

    fn parse_for(&mut self) -> PResult<Stmt> {
        let start = self.expect(Tok::For)?;
        // infinite loop
        if self.at(&Tok::LBrace) {
            let body = self.parse_block()?;
            return Ok(Stmt { kind: StmtKind::For { init: None, cond: None, post: None, body }, span: start.to(self.prev_span()) });
        }
        // for x in / for i, x in
        if let Tok::Ident(a) = self.peek().clone() {
            let a_span = self.span();
            if self.peek_n(1) == &Tok::In {
                self.bump();
                self.bump();
                let iter = self.parse_expr_no_struct()?;
                let body = self.parse_block()?;
                return Ok(Stmt { kind: StmtKind::ForIn { key: None, value: (a, a_span), iter, body }, span: start.to(self.prev_span()) });
            }
            if self.peek_n(1) == &Tok::Comma {
                if let (Tok::Ident(b), Tok::In) = (self.peek_n(2).clone(), self.peek_n(3).clone()) {
                    self.bump();
                    self.bump();
                    let b_span = self.span();
                    self.bump();
                    self.bump();
                    let iter = self.parse_expr_no_struct()?;
                    let body = self.parse_block()?;
                    return Ok(Stmt { kind: StmtKind::ForIn { key: Some((a, a_span)), value: (b, b_span), iter, body }, span: start.to(self.prev_span()) });
                }
            }
        }
        let saved = self.no_struct;
        self.no_struct = true;
        let init = if self.at(&Tok::Semi) {
            None
        } else {
            let s = self.span();
            let k = self.parse_simple_stmt()?;
            Some(Stmt { kind: k, span: s.to(self.prev_span()) })
        };
        if self.eat(&Tok::Semi) {
            let cond = if self.at(&Tok::Semi) { None } else { Some(self.parse_expr()?) };
            self.expect(Tok::Semi)?;
            let post = if self.at(&Tok::LBrace) {
                None
            } else {
                let s = self.span();
                let k = self.parse_simple_stmt()?;
                Some(Box::new(Stmt { kind: k, span: s.to(self.prev_span()) }))
            };
            self.no_struct = saved;
            let body = self.parse_block()?;
            Ok(Stmt { kind: StmtKind::For { init: init.map(Box::new), cond, post, body }, span: start.to(self.prev_span()) })
        } else {
            self.no_struct = saved;
            // `for cond { }`
            let cond = match init {
                Some(Stmt { kind: StmtKind::Expr(e), .. }) => e,
                _ => return self.err("expected `;` in for-loop header"),
            };
            let body = self.parse_block()?;
            Ok(Stmt { kind: StmtKind::While { cond, body }, span: start.to(self.prev_span()) })
        }
    }

    // ---------- expressions ----------
    pub fn parse_expr(&mut self) -> PResult<Expr> {
        self.parse_ternary()
    }

    fn parse_expr_no_struct(&mut self) -> PResult<Expr> {
        let saved = self.no_struct;
        self.no_struct = true;
        let r = self.parse_expr();
        self.no_struct = saved;
        r
    }

    fn parse_ternary(&mut self) -> PResult<Expr> {
        let cond = self.parse_binary(0)?;
        if self.eat(&Tok::Question) {
            let a = self.parse_ternary()?;
            self.expect(Tok::Colon)?;
            let b = self.parse_ternary()?;
            let sp = cond.span.to(b.span);
            return Ok(self.mk(ExprKind::Ternary(Box::new(cond), Box::new(a), Box::new(b)), sp));
        }
        Ok(cond)
    }

    fn binop_info(&self) -> Option<(BinOp, u8, usize)> {
        // returns (op, precedence, token count)
        let t = self.peek();
        Some(match t {
            Tok::QuestionQuestion => (BinOp::Coalesce, 1, 1),
            Tok::OrOr => (BinOp::Or, 2, 1),
            Tok::AndAnd => (BinOp::And, 3, 1),
            Tok::Pipe => (BinOp::BitOr, 4, 1),
            Tok::Caret => (BinOp::BitXor, 5, 1),
            Tok::Amp => (BinOp::BitAnd, 6, 1),
            Tok::EqEq => (BinOp::Eq, 7, 1),
            Tok::NotEq => (BinOp::Ne, 7, 1),
            Tok::Lt => (BinOp::Lt, 8, 1),
            Tok::Le => (BinOp::Le, 8, 1),
            Tok::Gt => {
                // `>>` = two adjacent `>`
                let a = self.toks[self.pos].span;
                if let Some(n) = self.toks.get(self.pos + 1) {
                    if n.tok == Tok::Gt && n.span.start == a.end {
                        return Some((BinOp::Shr, 10, 2));
                    }
                }
                (BinOp::Gt, 8, 1)
            }
            Tok::Ge => (BinOp::Ge, 8, 1),
            Tok::Shl => (BinOp::Shl, 10, 1),
            Tok::Plus => (BinOp::Add, 11, 1),
            Tok::Minus => (BinOp::Sub, 11, 1),
            Tok::Star => (BinOp::Mul, 12, 1),
            Tok::Slash => (BinOp::Div, 12, 1),
            Tok::Percent => (BinOp::Rem, 12, 1),
            Tok::At => (BinOp::MatMul, 12, 1),
            _ => return None,
        })
    }

    fn parse_binary(&mut self, min_prec: u8) -> PResult<Expr> {
        let mut lhs = self.parse_unary()?;
        loop {
            // `a..b` has precedence 9: below shifts/arithmetic, above comparisons
            if self.at(&Tok::DotDot) && 9 >= min_prec {
                self.bump();
                let rhs = self.parse_binary(10)?;
                let sp = lhs.span.to(rhs.span);
                lhs = self.mk(ExprKind::Range(Box::new(lhs), Box::new(rhs)), sp);
                continue;
            }
            let (op, prec, n) = match self.binop_info() {
                Some(x) if x.1 >= min_prec => x,
                _ => break,
            };
            for _ in 0..n {
                self.bump();
            }
            let rhs = self.parse_binary(prec + 1)?;
            let sp = lhs.span.to(rhs.span);
            lhs = self.mk(ExprKind::Binary(op, Box::new(lhs), Box::new(rhs)), sp);
        }
        Ok(lhs)
    }

    fn parse_unary(&mut self) -> PResult<Expr> {
        let start = self.span();
        let op = match self.peek() {
            Tok::Minus => Some(UnOp::Neg),
            Tok::Bang => Some(UnOp::Not),
            Tok::Tilde => Some(UnOp::BitNot),
            Tok::Await => {
                self.bump();
                let e = self.parse_unary()?;
                let sp = start.to(e.span);
                return Ok(self.mk(ExprKind::Await(Box::new(e)), sp));
            }
            _ => None,
        };
        if let Some(op) = op {
            self.bump();
            let e = self.parse_unary()?;
            let sp = start.to(e.span);
            return Ok(self.mk(ExprKind::Unary(op, Box::new(e)), sp));
        }
        self.parse_postfix()
    }

    fn parse_args(&mut self) -> PResult<Vec<Expr>> {
        self.expect(Tok::LParen)?;
        let saved = self.no_struct;
        self.no_struct = false;
        let mut args = vec![];
        while !self.at(&Tok::RParen) {
            args.push(self.parse_expr()?);
            if !self.eat(&Tok::Comma) {
                break;
            }
        }
        self.no_struct = saved;
        self.expect(Tok::RParen)?;
        Ok(args)
    }

    fn parse_postfix(&mut self) -> PResult<Expr> {
        let mut e = self.parse_primary()?;
        loop {
            match self.peek() {
                Tok::LParen => {
                    let args = self.parse_args()?;
                    let sp = e.span.to(self.prev_span());
                    e = self.mk(ExprKind::Call { callee: Box::new(e), targs: vec![], args }, sp);
                }
                Tok::LBracket => {
                    self.bump();
                    let saved = self.no_struct;
                    self.no_struct = false;
                    let lo = if self.at(&Tok::Colon) { None } else { Some(Box::new(self.parse_expr()?)) };
                    if self.eat(&Tok::Colon) {
                        let hi = if self.at(&Tok::RBracket) { None } else { Some(Box::new(self.parse_expr()?)) };
                        self.no_struct = saved;
                        self.expect(Tok::RBracket)?;
                        let sp = e.span.to(self.prev_span());
                        e = self.mk(ExprKind::Slice(Box::new(e), lo, hi), sp);
                    } else {
                        self.no_struct = saved;
                        self.expect(Tok::RBracket)?;
                        let sp = e.span.to(self.prev_span());
                        let idx = match lo {
                            Some(i) => i,
                            None => return self.err("expected index expression"),
                        };
                        e = self.mk(ExprKind::Index(Box::new(e), idx), sp);
                    }
                }
                Tok::Dot => {
                    self.bump();
                    let (name, nsp) = match self.peek().clone() {
                        Tok::Ident(n) => (n, self.bump().span),
                        Tok::Int(i) => (i.to_string(), self.bump().span),
                        // allow keywords as member names: `ch.close`, `x.match` ...
                        t if keyword_text(&t).is_some() => (keyword_text(&t).unwrap().to_string(), self.bump().span),
                        other => {
                            let d = Self::describe(&other);
                            return self.err(format!("expected field or method name after `.`, found {d}"));
                        }
                    };
                    // generic method call: `json.decode<Config>(x)`
                    if let Some(targs) = self.try_type_args(&[Tok::LParen]) {
                        let sp0 = e.span.to(nsp);
                        let callee = self.mk(ExprKind::Field(Box::new(e), name, nsp), sp0);
                        let args = self.parse_args()?;
                        let sp = callee.span.to(self.prev_span());
                        e = self.mk(ExprKind::Call { callee: Box::new(callee), targs, args }, sp);
                        continue;
                    }
                    let sp = e.span.to(nsp);
                    e = self.mk(ExprKind::Field(Box::new(e), name, nsp), sp);
                }
                _ => break,
            }
        }
        Ok(e)
    }

    fn lambda_ahead(&self) -> bool {
        // at `(`: find matching `)` and check for `=>` (optionally `: Type =>`)
        let mut i = self.pos;
        let mut depth = 0;
        while i < self.toks.len() {
            match self.toks[i].tok {
                Tok::LParen => depth += 1,
                Tok::RParen => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                Tok::Eof => return false,
                _ => {}
            }
            i += 1;
        }
        match self.toks.get(i + 1).map(|t| &t.tok) {
            Some(Tok::FatArrow) => true,
            // `(a: int): string => ...` — scan the return type for `=>`
            Some(Tok::Colon) => {
                let mut j = i + 2;
                let mut depth = 0i32;
                while j < self.toks.len() {
                    match &self.toks[j].tok {
                        Tok::FatArrow if depth == 0 => return true,
                        Tok::LParen | Tok::LBracket | Tok::Lt => depth += 1,
                        Tok::RParen | Tok::RBracket | Tok::Gt => {
                            depth -= 1;
                            if depth < 0 {
                                return false;
                            }
                        }
                        Tok::Comma | Tok::Semi | Tok::LBrace | Tok::RBrace | Tok::Eof if depth == 0 => return false,
                        Tok::Ident(_) | Tok::Chan | Tok::Func | Tok::Question | Tok::Colon | Tok::Comma => {}
                        _ => return false,
                    }
                    j += 1;
                }
                false
            }
            _ => false,
        }
    }

    fn parse_lambda_body(&mut self) -> PResult<Body> {
        if self.at(&Tok::LBrace) {
            Ok(Body::Block(self.parse_block()?))
        } else {
            let saved = self.no_struct;
            self.no_struct = false;
            let e = self.parse_expr();
            self.no_struct = saved;
            Ok(Body::Expr(Box::new(e?)))
        }
    }

    fn parse_primary(&mut self) -> PResult<Expr> {
        let start = self.span();
        let tok = self.peek().clone();
        match tok {
            Tok::Int(v) => {
                self.bump();
                Ok(self.mk(ExprKind::Int(v), start))
            }
            Tok::Float(v) => {
                self.bump();
                Ok(self.mk(ExprKind::Float(v), start))
            }
            Tok::Str(s) => {
                self.bump();
                Ok(self.mk(ExprKind::Str(s), start))
            }
            Tok::True | Tok::False => {
                self.bump();
                Ok(self.mk(ExprKind::Bool(tok == Tok::True), start))
            }
            Tok::Nil => {
                self.bump();
                Ok(self.mk(ExprKind::Nil, start))
            }
            Tok::Template(parts) => {
                self.bump();
                let mut segs = vec![];
                for p in parts {
                    match p {
                        TemplatePart::Lit(s) => segs.push(TemplateSeg::Lit(s)),
                        TemplatePart::Expr(src, off) => {
                            let (toks, ld) = Lexer::new(&src, self.file, off).tokenize();
                            self.diags.extend(ld);
                            let toks: Vec<Token> = toks.into_iter().filter(|t| t.tok != Tok::Semi).collect();
                            let mut sub = Parser::new(toks, self.file, self.next_id);
                            let r = sub.parse_expr();
                            if !sub.at(&Tok::Eof) && r.is_ok() {
                                let sp = sub.span();
                                sub.diags.push(Diagnostic::error(sp, "unexpected tokens in template expression"));
                            }
                            let d = std::mem::take(&mut sub.diags);
                            self.diags.extend(d);
                            segs.push(TemplateSeg::Expr(r?));
                        }
                    }
                }
                Ok(self.mk(ExprKind::Template(segs), start))
            }
            Tok::Ident(name) => {
                // single-param arrow: x => x * x
                if self.peek_n(1) == &Tok::FatArrow {
                    self.bump();
                    self.bump();
                    let body = self.parse_lambda_body()?;
                    let sp = start.to(self.prev_span());
                    let params = vec![Param { name, ty: None, variadic: false, span: start }];
                    return Ok(self.mk(ExprKind::Lambda { params, ret: None, body, is_async: false }, sp));
                }
                self.bump();
                // generic call / generic struct literal
                let follow: &[Tok] = if self.no_struct { &[Tok::LParen] } else { &[Tok::LParen, Tok::LBrace] };
                if let Some(targs) = self.try_type_args(follow) {
                    if self.at(&Tok::LBrace) {
                        return self.parse_struct_lit(name, targs, start);
                    }
                    let callee = self.mk(ExprKind::Ident(name), start);
                    let args = self.parse_args()?;
                    let sp = start.to(self.prev_span());
                    return Ok(self.mk(ExprKind::Call { callee: Box::new(callee), targs, args }, sp));
                }
                if self.at(&Tok::LBrace) && !self.no_struct && name.chars().next().is_some_and(|c| c.is_uppercase()) {
                    return self.parse_struct_lit(name, vec![], start);
                }
                Ok(self.mk(ExprKind::Ident(name), start))
            }
            Tok::LParen => {
                if self.lambda_ahead() {
                    let params = self.parse_params()?;
                    let ret = if self.eat(&Tok::Colon) { Some(self.parse_type()?) } else { None };
                    self.expect(Tok::FatArrow)?;
                    let body = self.parse_lambda_body()?;
                    let sp = start.to(self.prev_span());
                    return Ok(self.mk(ExprKind::Lambda { params, ret, body, is_async: false }, sp));
                }
                self.bump();
                let saved = self.no_struct;
                self.no_struct = false;
                let first = self.parse_expr()?;
                if self.at(&Tok::Comma) {
                    let mut items = vec![first];
                    while self.eat(&Tok::Comma) {
                        if self.at(&Tok::RParen) {
                            break;
                        }
                        items.push(self.parse_expr()?);
                    }
                    self.no_struct = saved;
                    self.expect(Tok::RParen)?;
                    let sp = start.to(self.prev_span());
                    return Ok(self.mk(ExprKind::Tuple(items), sp));
                }
                self.no_struct = saved;
                self.expect(Tok::RParen)?;
                let mut e = first;
                e.span = start.to(self.prev_span());
                Ok(e)
            }
            Tok::LBracket => {
                self.bump();
                let saved = self.no_struct;
                self.no_struct = false;
                let mut items = vec![];
                while !self.at(&Tok::RBracket) {
                    items.push(self.parse_expr()?);
                    if !self.eat(&Tok::Comma) {
                        break;
                    }
                }
                self.no_struct = saved;
                self.expect(Tok::RBracket)?;
                Ok(self.mk(ExprKind::Array(items), start.to(self.prev_span())))
            }
            Tok::LBrace => {
                // anonymous object literal { key: value }
                self.bump();
                let mut fields = vec![];
                loop {
                    while self.eat(&Tok::Semi) || self.eat(&Tok::Comma) {}
                    if self.at(&Tok::RBrace) {
                        break;
                    }
                    let key = match self.peek().clone() {
                        Tok::Ident(s) | Tok::Str(s) => {
                            self.bump();
                            s
                        }
                        _ => return self.err("expected a key in object literal"),
                    };
                    self.expect(Tok::Colon)?;
                    let v = self.parse_expr()?;
                    fields.push((key, v));
                }
                self.expect(Tok::RBrace)?;
                Ok(self.mk(ExprKind::ObjectLit(fields), start.to(self.prev_span())))
            }
            Tok::Func => {
                self.bump();
                let params = self.parse_params()?;
                let ret = if self.eat(&Tok::Colon) { Some(self.parse_type()?) } else { None };
                let body = self.parse_block()?;
                let sp = start.to(self.prev_span());
                Ok(self.mk(ExprKind::Lambda { params, ret, body: Body::Block(body), is_async: false }, sp))
            }
            Tok::Async => {
                self.bump();
                let mut e = self.parse_primary()?;
                match &mut e.kind {
                    ExprKind::Lambda { is_async, .. } => *is_async = true,
                    _ => {
                        self.diags.push(Diagnostic::error(e.span, "`async` must be followed by a function"));
                        return Err(());
                    }
                }
                Ok(e)
            }
            Tok::Chan => {
                self.bump();
                self.expect(Tok::Lt)?;
                let elem = self.parse_type()?;
                self.expect(Tok::Gt)?;
                let args = self.parse_args()?;
                if args.len() > 1 {
                    return self.err("chan<T>(capacity) takes at most one argument");
                }
                let cap = args.into_iter().next().map(Box::new);
                Ok(self.mk(ExprKind::ChanNew { elem, cap }, start.to(self.prev_span())))
            }
            Tok::Accelerate => {
                self.bump();
                let mode = if self.eat(&Tok::LParen) {
                    let mut m = self.ident()?;
                    // accelerate(device: "cuda")
                    if m.0 == "device" && self.eat(&Tok::Colon) {
                        match self.peek().clone() {
                            Tok::Str(s) => {
                                let sp = self.bump().span;
                                m = (s, sp);
                            }
                            other => {
                                let d = Self::describe(&other);
                                return self.err(format!("expected a device name string like \"cuda\", found {d}"));
                            }
                        }
                    }
                    self.expect(Tok::RParen)?;
                    Some(m)
                } else {
                    None
                };
                let body = self.parse_block()?;
                Ok(self.mk(ExprKind::Accelerate { mode, body }, start.to(self.prev_span())))
            }
            Tok::Match => {
                self.bump();
                let scrutinee = self.parse_expr_no_struct()?;
                self.expect(Tok::LBrace)?;
                let mut arms = vec![];
                loop {
                    while self.eat(&Tok::Semi) || self.eat(&Tok::Comma) {}
                    if self.at(&Tok::RBrace) || self.at(&Tok::Eof) {
                        break;
                    }
                    let as_ = self.span();
                    let pat = self.parse_pattern()?;
                    let guard = if self.eat(&Tok::If) { Some(self.parse_expr()?) } else { None };
                    self.expect(Tok::FatArrow)?;
                    let body = self.parse_lambda_body()?;
                    arms.push(MatchArm { pat, guard, body, span: as_.to(self.prev_span()) });
                }
                self.expect(Tok::RBrace)?;
                Ok(self.mk(ExprKind::Match { scrutinee: Box::new(scrutinee), arms }, start.to(self.prev_span())))
            }
            other => {
                let d = Self::describe(&other);
                self.err(format!("expected an expression, found {d}"))
            }
        }
    }

    fn parse_struct_lit(&mut self, name: String, targs: Vec<TypeExpr>, start: Span) -> PResult<Expr> {
        self.expect(Tok::LBrace)?;
        let mut fields = vec![];
        loop {
            while self.eat(&Tok::Semi) || self.eat(&Tok::Comma) {}
            if self.at(&Tok::RBrace) {
                break;
            }
            let (f, fsp) = self.ident()?;
            let value = if self.eat(&Tok::Colon) {
                self.parse_expr()?
            } else {
                // shorthand `User { name }`
                self.mk(ExprKind::Ident(f.clone()), fsp)
            };
            fields.push((f, value, fsp));
        }
        self.expect(Tok::RBrace)?;
        Ok(self.mk(ExprKind::StructLit { name, targs, fields }, start.to(self.prev_span())))
    }

    fn parse_pattern(&mut self) -> PResult<Pattern> {
        let first = self.parse_single_pattern()?;
        if self.at(&Tok::Pipe) {
            let mut alts = vec![first];
            while self.eat(&Tok::Pipe) {
                alts.push(self.parse_single_pattern()?);
            }
            return Ok(Pattern::Or(alts));
        }
        Ok(first)
    }

    fn parse_single_pattern(&mut self) -> PResult<Pattern> {
        let start = self.span();
        match self.peek().clone() {
            Tok::Ident(n) if n == "_" => {
                self.bump();
                Ok(Pattern::Wildcard(start))
            }
            Tok::Ident(n) => {
                self.bump();
                let mut path = vec![n];
                while self.eat(&Tok::Dot) {
                    path.push(self.ident()?.0);
                }
                Ok(Pattern::Path(path, start.to(self.prev_span())))
            }
            _ => {
                let lo = self.parse_unary()?;
                if self.eat(&Tok::DotDot) {
                    let hi = self.parse_unary()?;
                    return Ok(Pattern::Range(Box::new(lo), Box::new(hi)));
                }
                Ok(Pattern::Lit(Box::new(lo)))
            }
        }
    }
}

fn keyword_text(t: &Tok) -> Option<&'static str> {
    Some(match t {
        Tok::Let => "let",
        Tok::Const => "const",
        Tok::Func => "func",
        Tok::Return => "return",
        Tok::If => "if",
        Tok::Else => "else",
        Tok::For => "for",
        Tok::In => "in",
        Tok::While => "while",
        Tok::Break => "break",
        Tok::Continue => "continue",
        Tok::Struct => "struct",
        Tok::Interface => "interface",
        Tok::Enum => "enum",
        Tok::Spawn => "spawn",
        Tok::Async => "async",
        Tok::Await => "await",
        Tok::Chan => "chan",
        Tok::Defer => "defer",
        Tok::Accelerate => "accelerate",
        Tok::Match => "match",
        Tok::True => "true",
        Tok::False => "false",
        Tok::Nil => "nil",
        Tok::Import => "import",
        Tok::Kernel => "kernel",
        Tok::Group => "group",
        _ => return None,
    })
}

pub fn tok_text(t: &Tok) -> String {
    if let Some(k) = keyword_text(t) {
        return k.to_string();
    }
    match t {
        Tok::LParen => "(",
        Tok::RParen => ")",
        Tok::LBrace => "{",
        Tok::RBrace => "}",
        Tok::LBracket => "[",
        Tok::RBracket => "]",
        Tok::Comma => ",",
        Tok::Dot => ".",
        Tok::DotDot => "..",
        Tok::DotDotDot => "...",
        Tok::Colon => ":",
        Tok::Semi => ";",
        Tok::ColonEq => ":=",
        Tok::Eq => "=",
        Tok::PlusEq => "+=",
        Tok::MinusEq => "-=",
        Tok::StarEq => "*=",
        Tok::SlashEq => "/=",
        Tok::PercentEq => "%=",
        Tok::PlusPlus => "++",
        Tok::MinusMinus => "--",
        Tok::Plus => "+",
        Tok::Minus => "-",
        Tok::Star => "*",
        Tok::Slash => "/",
        Tok::Percent => "%",
        Tok::At => "@",
        Tok::EqEq => "==",
        Tok::NotEq => "!=",
        Tok::Lt => "<",
        Tok::Le => "<=",
        Tok::Gt => ">",
        Tok::Ge => ">=",
        Tok::AndAnd => "&&",
        Tok::OrOr => "||",
        Tok::Bang => "!",
        Tok::Question => "?",
        Tok::QuestionQuestion => "??",
        Tok::FatArrow => "=>",
        Tok::Amp => "&",
        Tok::Pipe => "|",
        Tok::Caret => "^",
        Tok::Tilde => "~",
        Tok::Shl => "<<",
        Tok::Shr => ">>",
        Tok::Eof => "<eof>",
        Tok::Ident(s) => return s.clone(),
        Tok::Int(v) => return v.to_string(),
        Tok::Float(v) => return v.to_string(),
        Tok::Str(s) => return format!("{s:?}"),
        Tok::Template(_) => "`...`",
        _ => "?",
    }
    .to_string()
}

/// Parse a whole file.
pub fn parse(src: &str, file: u32, next_id: &mut u32) -> (Module, Vec<Diagnostic>) {
    let (toks, mut diags) = crate::lexer::lex(src, file);
    let mut p = Parser::new(toks, file, next_id);
    let m = p.parse_module();
    diags.extend(p.diags);
    (m, diags)
}
