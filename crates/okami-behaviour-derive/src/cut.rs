//! Cuts an `async fn` of a `#[behaviour]` at its waits.
//!
//! The function becomes **parts**: plain code that runs without stopping. Each
//! part is a variant of an enum, holding the variables it needs that were made
//! before it; what waits is a value of that enum. So a wait is plain data:
//! copied with the world, gone back to, sent to others playing, which a Rust
//! future can't be.
//!
//! ```text
//! let n: u32 = 3;            Part0 {}      n = 3; go to Part1 { n }
//! while n > 0 {              Part1 { n }   if n > 0 { wait 1 s, then Part2 { n } } else { end }
//!     cx.wait(1.0).await;
//!     n -= 1;                Part2 { n }   n -= 1; go to Part1 { n }
//! }
//! ```
//!
//! Only what has a wait in it is taken apart (`if`, `match`, `loop`, `while`,
//! blocks); any other code stays as it was written, but for the `return`s,
//! `break`s and `continue`s that leave it.
//!
//! It goes over the function twice: first to learn which part leads to which
//! and what each mentions, so which variables each needs; then to write them.

use std::collections::BTreeSet;

use proc_macro2::{TokenStream as Tokens, TokenTree};
use quote::{ToTokens, format_ident, quote};
use syn::{
    Block, Error, Expr, Ident, Label, Lifetime, Pat, PatIdent, Result, Stmt, Type,
    visit::{self, Visit},
    visit_mut::{self, VisitMut},
};

/// A variable of the function.
#[derive(Clone)]
pub struct Var {
    pub name: Ident,
    /// As written; a pattern's has none.
    pub ty: Option<Type>,
    pub mutable: bool,
    /// Tells apart those of one name.
    id: usize,
}

/// One part: its variant's name, what it holds, its code.
pub struct Part {
    pub name: Ident,
    pub vars: Vec<Var>,
    pub code: Tokens,
}

/// What the parts are called.
pub struct Names {
    /// The enum of the function's parts.
    pub parts: Ident,
    /// What makes a value of all the behaviour's parts of one of these (`DoorParts::open`).
    pub wrap: Tokens,
    /// The function's `cx`.
    pub cx: Ident,
}

/// The parts of `body`, the first where it begins. `args`: its arguments (name, type, `mut`).
pub fn cut(body: &Block, args: &[(Ident, Type, bool)], names: &Names) -> Result<Vec<Part>> {
    let mut cutter = Cutter { names, live: None, parts: Vec::new(), loops: Vec::new(), ids: 0 };
    cutter.whole(body, args)?;
    let live = cutter.needed();
    let mut cutter = Cutter { names, live: Some(live), parts: Vec::new(), loops: Vec::new(), ids: 0 };
    cutter.whole(body, args)?;
    let mut parts = Vec::new();
    for n in 0..cutter.parts.len() {
        let vars = cutter.kept(n);
        for var in &vars {
            match &var.ty {
                None => {
                    let name = &var.name;
                    return Err(Error::new_spanned(name, format!(
                        "`{name}` is needed after a wait, so it's kept: write its type (`let {name}: T = ...`)"
                    )));
                }
                Some(ty @ (Type::Reference(_) | Type::ImplTrait(_))) => {
                    return Err(Error::new_spanned(ty, format!(
                        "`{}` is needed after a wait, and what it refers to may be gone by then: keep a value, or read it again",
                        var.name
                    )));
                }
                Some(_) => {}
            }
        }
        parts.push(Part { name: part_name(n), vars, code: std::mem::take(&mut cutter.parts[n].code) });
    }
    Ok(parts)
}

pub fn part_name(n: usize) -> Ident {
    format_ident!("Part{n}")
}

/// Where code goes on.
#[derive(Clone, Copy)]
enum Next {
    /// Nowhere: the function is over.
    End,
    Part(usize),
}

struct Draft {
    /// The variables there are where it begins.
    scope: Vec<Var>,
    code: Tokens,
    /// Every word in it that may be a variable's name.
    words: BTreeSet<String>,
    /// The parts it leads to.
    next: BTreeSet<usize>,
}

/// A loop taken apart, around the code at hand.
struct Loop {
    label: Option<Lifetime>,
    again: Next,
    out: Next,
}

struct Cutter<'a> {
    names: &'a Names,
    /// The names each part needs (the second time over).
    live: Option<Vec<BTreeSet<String>>>,
    parts: Vec<Draft>,
    loops: Vec<Loop>,
    ids: usize,
}

const ALONE: &str = "a wait stands by itself: `x.await;`, or `let v: T = x.await;` with its type";

impl Cutter<'_> {
    fn whole(&mut self, body: &Block, args: &[(Ident, Type, bool)]) -> Result<()> {
        let mut scope = Vec::new();
        for (name, ty, mutable) in args {
            self.declare(&mut scope, name.clone(), Some(ty.clone()), *mutable);
        }
        let first = self.part(&scope);
        self.fill(first, &body.stmts, Next::End, scope)
    }

    fn part(&mut self, scope: &[Var]) -> usize {
        self.parts.push(Draft { scope: scope.to_vec(), code: Tokens::new(), words: BTreeSet::new(), next: BTreeSet::new() });
        self.parts.len() - 1
    }

    fn fill(&mut self, part: usize, stmts: &[Stmt], next: Next, scope: Vec<Var>) -> Result<()> {
        let code = self.run(stmts, next, scope, part)?;
        self.parts[part].code = code;
        Ok(())
    }

    fn declare(&mut self, scope: &mut Vec<Var>, name: Ident, ty: Option<Type>, mutable: bool) {
        self.ids += 1;
        scope.push(Var { name, ty, mutable, id: self.ids });
    }

    fn declare_pat(&mut self, scope: &mut Vec<Var>, pat: &Pat) {
        if let Pat::Type(typed) = pat
            && let Pat::Ident(PatIdent { ident, mutability, subpat: None, .. }) = &*typed.pat
        {
            return self.declare(scope, ident.clone(), Some((*typed.ty).clone()), mutability.is_some());
        }
        let mut names = Bound::default();
        names.visit_pat(pat);
        for (name, mutable) in names.0 {
            self.declare(scope, name, None, mutable);
        }
    }

    /// Which variables each part needs: those it mentions, or a part it leads
    /// to needs, of those there are where it begins.
    fn needed(&self) -> Vec<BTreeSet<String>> {
        let mut live: Vec<BTreeSet<String>> = vec![BTreeSet::new(); self.parts.len()];
        loop {
            let mut grew = false;
            for (n, part) in self.parts.iter().enumerate() {
                let after = part.next.iter().flat_map(|&next| &live[next]);
                let wanted: BTreeSet<String> = part.words.iter().chain(after).cloned().collect();
                let own = part.scope.iter().map(|v| v.name.to_string()).filter(|name| wanted.contains(name)).collect();
                if live[n] != own {
                    live[n] = own;
                    grew = true;
                }
            }
            if !grew {
                return live;
            }
        }
    }

    /// What part `n` holds. (The first time over: nothing yet.)
    fn kept(&self, n: usize) -> Vec<Var> {
        let Some(live) = &self.live else { return Vec::new() };
        live[n].iter().filter_map(|name| find(&self.parts[n].scope, name).cloned()).collect()
    }

    /// Part `to`, with its variables' values where the ones there are `scope`.
    /// `hidden`: more names that mean something else there.
    fn value(&mut self, to: usize, scope: &[Var], from: usize, hidden: &[Ident]) -> Result<Tokens> {
        self.parts[from].next.insert(to);
        let vars = self.kept(to);
        for var in &vars {
            let now = find(scope, &var.name.to_string());
            let hides = hidden.iter().find(|name| **name == var.name).or(now.filter(|now| now.id != var.id).map(|now| &now.name));
            if let Some(name) = hides {
                return Err(Error::new_spanned(name, format!(
                    "this `{name}` hides another `{name}` that's needed after a wait: give it another name"
                )));
            }
        }
        let (parts, name) = (&self.names.parts, part_name(to));
        let vars = vars.iter().map(|v| &v.name);
        Ok(quote!(#parts::#name { #(#vars),* }))
    }

    fn go(&mut self, next: Next, scope: &[Var], from: usize, hidden: &[Ident]) -> Result<Tokens> {
        match next {
            Next::End => Ok(quote!({ return true; })),
            Next::Part(to) => {
                let value = self.value(to, scope, from, hidden)?;
                Ok(quote!({ __at = #value; continue '__run; }))
            }
        }
    }

    fn note(&mut self, part: usize, code: &impl ToTokens) {
        words(code.to_token_stream(), &mut self.parts[part].words);
    }

    /// Code with no wait in it, as it is, but that what leaves it goes where it should.
    fn plain<T: ToTokens>(&mut self, mut code: T, scope: &[Var], part: usize, over: impl FnOnce(&mut Leaving<'_, '_>, &mut T)) -> Result<T> {
        self.note(part, &code);
        let mut leaving = Leaving { cutter: self, scope, part, own: Vec::new(), hidden: Bound::default(), error: None };
        over(&mut leaving, &mut code);
        match leaving.error {
            Some(error) => Err(error),
            None => Ok(code),
        }
    }

    fn plain_expr(&mut self, code: &Expr, scope: &[Var], part: usize) -> Result<Expr> {
        self.plain(code.clone(), scope, part, |leaving, code| {
            leaving.hidden.visit_expr(code);
            leaving.visit_expr_mut(code);
        })
    }

    /// The code of `stmts` and then `next`, in part `part` up to the first wait;
    /// what's after it goes into parts of its own.
    fn run(&mut self, stmts: &[Stmt], next: Next, mut scope: Vec<Var>, part: usize) -> Result<Tokens> {
        let mut code = Tokens::new();
        for (i, stmt) in stmts.iter().enumerate() {
            let rest = &stmts[i + 1..];
            if !waits(|w| w.visit_stmt(stmt)) {
                let plain = self.plain(stmt.clone(), &scope, part, |leaving, stmt| {
                    leaving.hidden.visit_stmt(stmt);
                    leaving.visit_stmt_mut(stmt);
                })?;
                code.extend(match &plain {
                    // (The function gives nothing, so neither does its last expression.)
                    Stmt::Expr(expr, None) => quote!(#expr;),
                    plain => plain.to_token_stream(),
                });
                if let Stmt::Local(local) = stmt {
                    self.declare_pat(&mut scope, &local.pat);
                }
                continue;
            }
            let expr = match stmt {
                Stmt::Local(local) => {
                    let Some((init, Pat::Type(typed))) = local.init.as_ref().map(|init| (init, &local.pat)) else {
                        return Err(Error::new_spanned(stmt, ALONE));
                    };
                    let (Expr::Await(wait), Pat::Ident(name), None) = (&*init.expr, &*typed.pat, &init.diverge) else {
                        return Err(Error::new_spanned(stmt, ALONE));
                    };
                    let after = self.part(&scope);
                    code.extend(self.wait(&wait.base, &typed.ty, after, &scope, part)?);
                    let mut scope = scope.clone();
                    self.declare(&mut scope, name.ident.clone(), Some((*typed.ty).clone()), name.mutability.is_some());
                    let rest = self.run(rest, next, scope, after)?;
                    let ty = &typed.ty;
                    self.parts[after].code = quote! {
                        let ::core::option::Option::Some(#name) = <#ty as ::okami_sim::FromSignal>::from_signal(__heard) else {
                            return false;
                        };
                        #rest
                    };
                    return Ok(code);
                }
                Stmt::Expr(expr, _) => expr,
                _ => return Err(Error::new_spanned(stmt, ALONE)),
            };
            if let Expr::Await(wait) = expr {
                let after = self.part(&scope);
                code.extend(self.wait(&wait.base, &syn::parse_quote!(()), after, &scope, part)?);
                self.fill(after, rest, next, scope)?;
                return Ok(code);
            }
            // What's after it, where its branches meet again.
            let after = match rest {
                [] => next,
                rest => {
                    let after = self.part(&scope);
                    self.fill(after, rest, next, scope.clone())?;
                    Next::Part(after)
                }
            };
            code.extend(self.taken_apart(expr, after, scope, part)?);
            return Ok(code);
        }
        code.extend(self.go(next, &scope, part, &[])?);
        Ok(code)
    }

    /// Waiting for `until`, which gives a `ty`, to go on with `after`.
    fn wait(&mut self, until: &Expr, ty: &Type, after: usize, scope: &[Var], part: usize) -> Result<Tokens> {
        if waits(|w| w.visit_expr(until)) {
            return Err(Error::new_spanned(until, ALONE));
        }
        let until = self.plain_expr(until, scope, part)?;
        let value = self.value(after, scope, part, &[])?;
        let (cx, wrap) = (&self.names.cx, &self.names.wrap);
        // (Two statements: `until` may read what the value then takes.)
        Ok(quote! {
            let __until = #until;
            ::okami_sim::Until::<#ty>::wait(__until, &mut *#cx, #wrap(#value));
            return true;
        })
    }

    /// `if`, `match`, a loop or a block with a wait in it, then `after`.
    fn taken_apart(&mut self, expr: &Expr, after: Next, scope: Vec<Var>, part: usize) -> Result<Tokens> {
        match expr {
            Expr::If(branch) => {
                let mut inside = scope.clone();
                let cond = self.condition(&branch.cond, &scope, &mut inside, part)?;
                let then = self.run(&branch.then_branch.stmts, after, inside, part)?;
                let otherwise = match &branch.else_branch {
                    Some((_, otherwise)) => self.run(&[Stmt::Expr((**otherwise).clone(), None)], after, scope, part)?,
                    None => self.go(after, &scope, part, &[])?,
                };
                Ok(quote!(if #cond { #then } else { #otherwise }))
            }
            Expr::Match(choice) => {
                if waits(|w| w.visit_expr(&choice.expr)) {
                    return Err(Error::new_spanned(&choice.expr, ALONE));
                }
                let on = self.plain_expr(&choice.expr, &scope, part)?;
                let mut arms = Tokens::new();
                for arm in &choice.arms {
                    let mut inside = scope.clone();
                    self.note(part, &arm.pat);
                    self.declare_pat(&mut inside, &arm.pat);
                    let guard = match &arm.guard {
                        Some((_, guard)) if waits(|w| w.visit_expr(guard)) => return Err(Error::new_spanned(guard, ALONE)),
                        Some((_, guard)) => {
                            let guard = self.plain_expr(guard, &inside, part)?;
                            quote!(if #guard)
                        }
                        None => Tokens::new(),
                    };
                    let pat = &arm.pat;
                    let body = self.run(&[Stmt::Expr((*arm.body).clone(), None)], after, inside, part)?;
                    arms.extend(quote!(#pat #guard => { #body }));
                }
                Ok(quote!(match #on { #arms }))
            }
            Expr::Loop(repeat) => self.repeat(&repeat.label, None, &repeat.body, after, scope, part),
            Expr::While(repeat) => self.repeat(&repeat.label, Some(&repeat.cond), &repeat.body, after, scope, part),
            Expr::Block(block) if block.label.is_none() => self.run(&block.block.stmts, after, scope, part),
            Expr::ForLoop(repeat) => Err(Error::new_spanned(
                repeat.for_token,
                "a `for` can't have a wait in it: what it goes through can't be kept. Count in a `while`: `let mut i: u32 = 0; while i < 3 { ...; i += 1; }`",
            )),
            other => Err(Error::new_spanned(other, ALONE)),
        }
    }

    fn repeat(&mut self, label: &Option<Label>, cond: Option<&Expr>, body: &Block, after: Next, scope: Vec<Var>, part: usize) -> Result<Tokens> {
        let top = self.part(&scope);
        let mut inside = scope.clone();
        let cond = cond.map(|cond| self.condition(cond, &scope, &mut inside, top)).transpose()?;
        self.loops.push(Loop { label: label.as_ref().map(|l| l.name.clone()), again: Next::Part(top), out: after });
        let body = self.run(&body.stmts, Next::Part(top), inside, top);
        self.loops.pop();
        let body = body?;
        self.parts[top].code = match cond {
            Some(cond) => {
                let out = self.go(after, &scope, top, &[])?;
                quote!(if #cond { #body } else { #out })
            }
            None => body,
        };
        self.go(Next::Part(top), &scope, part, &[])
    }

    /// An `if`'s or a `while`'s, what its `let`s bind added to `inside`.
    fn condition(&mut self, cond: &Expr, scope: &[Var], inside: &mut Vec<Var>, part: usize) -> Result<Expr> {
        if waits(|w| w.visit_expr(cond)) {
            return Err(Error::new_spanned(cond, ALONE));
        }
        let written = self.plain_expr(cond, scope, part)?;
        let mut lets = Lets::default();
        lets.visit_expr(cond);
        for pat in &lets.0 {
            self.declare_pat(inside, pat);
        }
        Ok(written)
    }
}

fn find<'a>(scope: &'a [Var], name: &str) -> Option<&'a Var> {
    scope.iter().rev().find(|var| var.name == name)
}

/// The words that may name a variable: all but fields and methods (after a
/// dot), those in a text's braces (`"{n}"`) too.
fn words(code: Tokens, out: &mut BTreeSet<String>) {
    let mut dots = 0;
    for token in code {
        match token {
            TokenTree::Punct(p) if p.as_char() == '.' => {
                dots += 1;
                continue;
            }
            TokenTree::Ident(word) if dots != 1 => drop(out.insert(word.to_string())),
            TokenTree::Group(group) => words(group.stream(), out),
            TokenTree::Literal(literal) => {
                let text = literal.to_string();
                for braced in text.split('{').skip(1) {
                    let word: String = braced.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
                    if !word.is_empty() {
                        out.insert(word);
                    }
                }
            }
            _ => {}
        }
        dots = 0;
    }
}

/// Whether there's an `.await` in what `over` visits.
fn waits(over: impl FnOnce(&mut Waits)) -> bool {
    let mut waits = Waits(false);
    over(&mut waits);
    waits.0
}

struct Waits(bool);

impl<'ast> Visit<'ast> for Waits {
    fn visit_expr_await(&mut self, _: &'ast syn::ExprAwait) {
        self.0 = true;
    }
    fn visit_item(&mut self, _: &'ast syn::Item) {}
}

/// The names bound by patterns, and whether each is `mut`. (One starting with a
/// capital is a constant or a variant.)
#[derive(Default)]
struct Bound(Vec<(Ident, bool)>);

impl<'ast> Visit<'ast> for Bound {
    fn visit_pat_ident(&mut self, pat: &'ast PatIdent) {
        if !pat.ident.to_string().starts_with(char::is_uppercase) {
            self.0.push((pat.ident.clone(), pat.mutability.is_some()));
        }
        visit::visit_pat_ident(self, pat);
    }
    fn visit_item(&mut self, _: &'ast syn::Item) {}
}

/// The patterns of a condition's `let`s.
#[derive(Default)]
struct Lets(Vec<Pat>);

impl<'ast> Visit<'ast> for Lets {
    fn visit_expr_let(&mut self, expr: &'ast syn::ExprLet) {
        self.0.push((*expr.pat).clone());
    }
    fn visit_expr_closure(&mut self, _: &'ast syn::ExprClosure) {}
    fn visit_expr_block(&mut self, _: &'ast syn::ExprBlock) {}
}

/// Rewrites what leaves plain code: `return`, and a `break` or `continue` of a
/// loop that was taken apart.
struct Leaving<'c, 'n> {
    cutter: &'c mut Cutter<'n>,
    scope: &'c [Var],
    part: usize,
    /// The labels of what's inside the plain code itself; and whether a bare
    /// `break` means it (a loop, not a block).
    own: Vec<(Option<Lifetime>, bool)>,
    /// The names bound inside the plain code.
    hidden: Bound,
    error: Option<Error>,
}

impl Leaving<'_, '_> {
    /// Where leaving by `label` goes (`None`: it stays inside, or it's for the compiler to refuse).
    fn target(&self, label: &Option<Lifetime>) -> Option<&Loop> {
        let own = self.own.iter().any(|(name, repeats)| match label {
            Some(label) => name.as_ref() == Some(label),
            None => *repeats,
        });
        let mut loops = self.cutter.loops.iter().rev();
        match label {
            _ if own => None,
            Some(label) => loops.find(|l| l.label.as_ref() == Some(label)),
            None => loops.next(),
        }
    }

    fn inside(&mut self, label: Option<&Label>, repeats: bool, over: impl FnOnce(&mut Self)) {
        self.own.push((label.map(|l| l.name.clone()), repeats));
        over(self);
        self.own.pop();
    }
}

impl VisitMut for Leaving<'_, '_> {
    fn visit_expr_mut(&mut self, expr: &mut Expr) {
        let next = match expr {
            // Their `return` is their own.
            Expr::Closure(_) | Expr::Async(_) => return,
            Expr::ForLoop(e) => {
                let label = e.label.clone();
                return self.inside(label.as_ref(), true, |s| visit_mut::visit_expr_for_loop_mut(s, e));
            }
            Expr::While(e) => {
                let label = e.label.clone();
                return self.inside(label.as_ref(), true, |s| visit_mut::visit_expr_while_mut(s, e));
            }
            Expr::Loop(e) => {
                let label = e.label.clone();
                return self.inside(label.as_ref(), true, |s| visit_mut::visit_expr_loop_mut(s, e));
            }
            Expr::Block(e) if e.label.is_some() => {
                let label = e.label.clone();
                return self.inside(label.as_ref(), false, |s| visit_mut::visit_expr_block_mut(s, e));
            }
            Expr::Return(leave) => {
                if let Some(value) = &mut leave.expr {
                    self.visit_expr_mut(value);
                }
                let value = &leave.expr;
                *expr = Expr::Verbatim(quote!({ #value; return true; }));
                return;
            }
            Expr::Break(leave) => self.target(&leave.label).map(|l| l.out),
            Expr::Continue(leave) => self.target(&leave.label).map(|l| l.again),
            other => return visit_mut::visit_expr_mut(self, other),
        };
        let Some(next) = next else { return visit_mut::visit_expr_mut(self, expr) };
        let hidden: Vec<Ident> = self.hidden.0.iter().map(|(name, _)| name.clone()).collect();
        match self.cutter.go(next, self.scope, self.part, &hidden) {
            Ok(code) => *expr = Expr::Verbatim(code),
            Err(error) => self.error = self.error.take().or(Some(error)),
        }
    }

    fn visit_item_mut(&mut self, _: &mut syn::Item) {}
}
