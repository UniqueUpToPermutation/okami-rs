//! **A variable of a function written in code, seen**
//! (docs/design/materials.md §2.6): which places in the code can be
//! picked, and a copy of the function that gives the variable's value
//! there instead of what it returns. The copy goes into the preview's
//! shader only.
//!
//! A place is a name where it's written. Where a statement sets it (`let
//! d = ...`, `light += ...`) its value is the one after the statement;
//! where it's read, the one the statement reads. Code runs a place any
//! number of times (a loop, a helper called twice): `time` says which is
//! shown, and [`NOT_REACHED`] is shown where the code doesn't get there.
//!
//! Statements are found by their words ([`tokens`]), enough for code naga
//! has already read. What type a variable has isn't looked up: naga is
//! asked which way of making a colour of it is right.
//!
//! A function in Rust shows its Rust, and runs as the WGSL made from it.
//! A place in one is a place in the other by counting: the third `f.x` of
//! `noise` is the third in both, a fixed `for`'s body counted once per
//! step, as it's written out in the WGSL. Where the counts differ (`PI`, a
//! number in the WGSL) nothing is offered.

use std::collections::{BTreeMap, HashSet};

use super::{
    FunctionGraph, OUT, Type, WgslFunction,
    wgsl::wgsl_type,
    wgsl_function::{Kind, Token, check, sampler_of, tokens},
};

/// Shown where the code doesn't get to the place looked at: magenta.
pub const NOT_REACHED: [f32; 3] = [1.0, 0.0, 1.0];

/// A place in a function's code whose value can be seen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Variable {
    /// Which it is: its function, what it is, and which of the places in
    /// that function where it's written: `ggx:denom#1`, `glow:item.color#0`.
    /// (Not a position, which any edit above would change.)
    pub id: String,
    /// The name's bytes in the code shown ([`WgslFunction::source`]).
    pub start: usize,
    pub end: usize,
    /// It may be reached more than once: in a loop, or in a helper.
    pub repeats: bool,
}

/// A name in the code, and what it is there with what's before it
/// (`color` of `item.color`: `item.color`).
struct Place {
    function: String,
    what: String,
    /// Its first and last token.
    first: usize,
    last: usize,
    in_loop: bool,
}

impl WgslFunction {
    /// The places in the code shown whose values can be seen, in order.
    pub fn variables(&self) -> Vec<Variable> {
        self.found().into_iter().map(|(variable, _)| variable).collect()
    }

    /// Each, with where the WGSL records it: offsets into its text, and
    /// what's recorded there.
    fn found(&self) -> Vec<(Variable, Vec<(usize, String)>)> {
        let shader = Code::new(&self.text, false);
        let suffix = &self.name[self.name.rfind('_').unwrap_or(self.name.len())..];
        let main = self.name.strip_suffix(suffix).unwrap_or(&self.name);
        let own = |name: &str| name.strip_suffix(suffix).unwrap_or(name).to_owned();
        let mut spots: BTreeMap<(String, String), Vec<(usize, String)>> = BTreeMap::new();
        for place in shader.places() {
            let Some(at) = shader.records[place.first] else { continue };
            let text = self.text[shader.tokens[place.first].start..shader.tokens[place.last].end].to_owned();
            let what = match place.what.split_once('.') {
                Some((base, rest)) => format!("{}.{rest}", own(base)),
                None => own(&place.what),
            };
            spots.entry((own(&place.function), what)).or_default().push((at, text));
        }

        let shown = Code::new(&self.source, self.cpu.is_some());
        // Which of the code's places each is, in the order they run: a
        // fixed loop's once per step.
        let places = shown.places();
        let mut order: BTreeMap<(&str, &str), Vec<usize>> = BTreeMap::new();
        for i in shown.written_out(&places) {
            order.entry((&places[i].function, &places[i].what)).or_default().push(i);
        }
        let mut nth: BTreeMap<(&str, &str), usize> = BTreeMap::new();
        let mut out = Vec::new();
        for (i, place) in places.iter().enumerate() {
            let key = (place.function.as_str(), place.what.as_str());
            let n = nth.entry(key).or_default();
            let id = format!("{}:{}#{n}", place.function, place.what);
            *n += 1;
            let Some(spots) = spots.get(&(place.function.clone(), place.what.clone())) else { continue };
            let order = &order[&key];
            if order.len() != spots.len() {
                continue;
            }
            let at = order.iter().zip(spots).filter(|(place, _)| **place == i).map(|(_, spot)| spot.clone()).collect();
            let token = shown.tokens[place.last];
            let repeats = place.in_loop || place.function != main;
            out.push((Variable { id, start: token.start, end: token.end, repeats }, at));
        }
        out
    }

    /// The function giving, as a colour, what variable `id` is the
    /// `time`th time (from 0) its place is reached: a function of the same
    /// inputs with one output, a vec3.
    pub(super) fn seeing(&self, function: &FunctionGraph, id: &str, time: u32) -> Result<FunctionGraph, String> {
        let [r, g, b] = NOT_REACHED;
        // A texture's sampler comes after it.
        let (mut parameters, mut arguments) = (Vec::new(), Vec::new());
        for input in &function.inputs {
            parameters.push(format!("{}: {}", input.name, wgsl_type(input.ty)));
            arguments.push(input.name.clone());
            if input.ty == Type::Texture {
                parameters.push(format!("{}: sampler", sampler_of(&input.name)));
                arguments.push(sampler_of(&input.name));
            }
        }
        let name = format!("{}_view", self.name);
        let around = format!(
            "fn {name}({}) -> vec3<f32> {{
    okami_view_value = vec3<f32>({r:?}, {g:?}, {b:?});
    okami_view_left = {time};
    _ = {}({});
    return okami_view_value;
}}
",
            parameters.join(", "),
            self.name,
            arguments.join(", ")
        );
        let text = self.recording(id, &around, &|text| check(text).is_ok())?;
        let wgsl = WgslFunction { name, text, source: self.source.clone(), cpu: None, returns_struct: false, ..*self };
        Ok(FunctionGraph {
            outputs: vec![(OUT.to_owned(), Type::Vec3)],
            wgsl: Some(std::sync::Arc::new(wgsl)),
            ..function.clone()
        })
    }

    /// Its text, recording as a colour what variable `id` is whenever its
    /// place is reached, with `around` after it, which says how many times
    /// to pass over first ([`RECORDED`]). `takes`: whether a text is right.
    pub(super) fn recording(&self, id: &str, around: &str, takes: &dyn Fn(&str) -> bool) -> Result<String, String> {
        let found = self.found();
        let Some((_, spots)) = found.iter().find(|(v, _)| v.id == id) else {
            let name = id.split_once(':').map_or(id, |(_, what)| what);
            return Err(format!("`{}` isn't in the code any more", name.split('#').next().unwrap_or(name)));
        };
        // As a colour: a number (or a bool, 0 or 1) grey, a vec2 red and
        // green, a vec4's rgb. The first naga takes is the one for its type.
        const COLORS: [fn(&str) -> String; 4] = [
            |v| format!("vec3<f32>(f32({v}))"),
            |v| format!("vec3<f32>(vec2<f32>({v}), 0.0)"),
            |v| format!("vec3<f32>({v})"),
            |v| format!("vec4<f32>({v}).xyz"),
        ];
        let mut spots = spots.clone();
        spots.sort_by_key(|(at, _)| *at);
        let text = COLORS.iter().find_map(|color| {
            let mut text = String::with_capacity(self.text.len() + 1024);
            let mut kept = 0;
            for (at, value) in &spots {
                text += &self.text[kept..*at];
                text += &format!(
                    " {{ if okami_view_left == 0 {{ okami_view_value = {}; }} okami_view_left -= 1; }} ",
                    color(value)
                );
                kept = *at;
            }
            text += &self.text[kept..];
            text += RECORDED;
            text += around;
            takes(&text).then_some(text)
        });
        text.ok_or_else(|| {
            let what = spots.first().map(|(_, value)| value.as_str()).unwrap_or(id);
            format!("`{what}` isn't a number, a vector or a bool: pick one of its fields, where it's read")
        })
    }
}

/// What a text made by [`WgslFunction::recording`] has besides: the value
/// recorded, and how many times its place is still to be passed over (less
/// than 0: it's recorded).
const RECORDED: &str = "
var<private> okami_view_value: vec3<f32>;
var<private> okami_view_left: i32;
";

/// Code cut into words, with where each word's value would be recorded.
struct Code<'a> {
    text: &'a str,
    rust: bool,
    /// Without comments.
    tokens: Vec<Token>,
    /// By token: where in the text its value is recorded (WGSL only).
    records: Vec<Option<usize>>,
    /// Each function: its name, and its tokens from its `(` to its last `}`.
    functions: Vec<(String, std::ops::Range<usize>)>,
    /// By token: inside a loop's body (or its header's own variable).
    in_loop: Vec<bool>,
    /// Rust's fixed loops: their variable's token, their body's tokens and
    /// how many steps.
    loops: Vec<(usize, std::ops::Range<usize>, usize)>,
}

impl<'a> Code<'a> {
    fn new(text: &'a str, rust: bool) -> Self {
        let tokens: Vec<Token> = tokens(text).into_iter().filter(|t| t.kind != Kind::Note).collect();
        let n = tokens.len();
        let mut code =
            Code { text, rust, tokens, records: vec![None; n], functions: Vec::new(), in_loop: vec![false; n], loops: Vec::new() };
        let mut i = 0;
        while i < n {
            if code.word(i) != "fn" {
                i += 1;
                continue;
            }
            let name = code.word(i + 1).to_owned();
            let open = i + 2;
            let body = code.until(open, "{");
            for p in open..body {
                // (A texture isn't a value to see.)
                if code.word(p + 1) == ":" && !code.word(p + 2).starts_with("texture_") {
                    code.records[p] = code.tokens.get(body).map(|t| t.end);
                }
            }
            i = code.block(body + 1, false);
            code.functions.push((name, open..i));
        }
        code
    }

    /// Token `i`'s text; past the end, nothing.
    fn word(&self, i: usize) -> &'a str {
        self.tokens.get(i).map_or("", |t| &self.text[t.start..t.end])
    }

    /// The first `what` from token `i` that's outside parentheses opened
    /// since (or the end).
    fn until(&self, mut i: usize, what: &str) -> usize {
        let mut depth = 0usize;
        while i < self.tokens.len() {
            let word = self.word(i);
            if depth == 0 && word == what {
                break;
            }
            match word {
                "(" | "[" => depth += 1,
                ")" | "]" => depth = depth.saturating_sub(1),
                _ => {}
            }
            i += 1;
        }
        i
    }

    /// Tokens `range`, recorded at `at`.
    fn mark(&mut self, range: std::ops::Range<usize>, at: usize, in_loop: bool) {
        for i in range.start..range.end.min(self.tokens.len()) {
            self.records[i] = Some(at);
            self.in_loop[i] = in_loop;
        }
    }

    /// The statements from token `i`, just inside a `{`; returns the token
    /// after its `}`.
    fn block(&mut self, mut i: usize, in_loop: bool) -> usize {
        while i < self.tokens.len() {
            let start = self.tokens[i].start;
            i = match self.word(i) {
                "}" => return i + 1,
                ";" => i + 1,
                "{" => self.block(i + 1, in_loop),
                "loop" | "continuing" => self.block(self.until(i, "{") + 1, true),
                "if" | "while" => {
                    let inner = in_loop || self.word(i) == "while";
                    let mut at = i;
                    loop {
                        // Its condition reads what's there before all of it.
                        let open = self.until(at, "{");
                        self.mark(at..open, start, in_loop);
                        at = self.block(open + 1, inner);
                        if self.word(at) != "else" {
                            break at;
                        }
                    }
                }
                "for" => {
                    let open = self.until(i, "{");
                    self.mark(i..open, start, in_loop);
                    // Its own variable: as each step begins.
                    let own = if self.rust { i + 1 } else { i + 3 };
                    let body = self.tokens.get(open).map_or(start, |t| t.end);
                    for t in i..open {
                        if self.word(t) == self.word(own) {
                            self.mark(t..t + 1, body, true);
                        }
                    }
                    let end = self.block(open + 1, true);
                    if self.rust {
                        self.loops.push((own, open + 1..end, self.steps(i + 3, open)));
                    }
                    end
                }
                "switch" => {
                    let open = self.until(i, "{");
                    self.mark(i..open, start, in_loop);
                    let mut at = open + 1;
                    while at < self.tokens.len() && self.word(at) != "}" {
                        at = self.block(self.until(at, "{") + 1, in_loop);
                    }
                    at + 1
                }
                _ => self.simple(i, in_loop),
            };
        }
        i
    }

    /// A statement up to its `;` (Rust's last may have none).
    fn simple(&mut self, i: usize, in_loop: bool) -> usize {
        if self.rust {
            // Only its loops matter, and its blocks are found by their
            // braces: a struct's `{` is one more, harmless.
            let mut end = i;
            while end < self.tokens.len() && !matches!(self.word(end), ";" | "{" | "}") {
                end += 1;
            }
            self.mark(i..end, 0, in_loop);
            return end;
        }
        let end = self.until(i, ";");
        let start = self.tokens[i].start;
        self.mark(i..end, start, in_loop);
        let after = self.tokens.get(end).map_or(start, |t| t.end);
        let set = if matches!(self.word(i), "let" | "var" | "const") {
            i + 1..i + 2
        } else {
            let equals = self.until(i, "=");
            let steps = matches!((self.word(end - 1), self.word(end.saturating_sub(2))), ("+", "+") | ("-", "-"));
            if equals < end || steps { i..equals.min(end) } else { i..i }
        };
        // What's set: `light`, `out.color`; not an index in `a[i]`.
        let mut depth = 0usize;
        for t in set {
            match self.word(t) {
                "[" | "(" => depth += 1,
                "]" | ")" => depth = depth.saturating_sub(1),
                _ if depth == 0 => self.records[t] = Some(after),
                _ => {}
            }
        }
        end + 1
    }

    /// How many steps the range at tokens `from..to` has: `0..5`, `-1..=1`.
    fn steps(&self, from: usize, to: usize) -> usize {
        let (Some(first), Some(last)) = (self.tokens.get(from), self.tokens.get(to.saturating_sub(1))) else { return 0 };
        let range = self.text.get(first.start..last.end).unwrap_or("");
        let whole = |t: &str| t.trim().parse::<i64>().ok();
        let steps = range.split_once("..").and_then(|(a, b)| {
            let (b, more) = b.strip_prefix('=').map_or((b, 0), |b| (b, 1));
            Some(whole(b)? + more - whole(a)?)
        });
        steps.and_then(|n| usize::try_from(n).ok()).unwrap_or(0)
    }

    /// The variables written in each function, in order.
    fn places(&self) -> Vec<Place> {
        let mut constants = HashSet::new();
        let mut depth = 0usize;
        for i in 0..self.tokens.len() {
            match self.word(i) {
                "{" => depth += 1,
                "}" => depth = depth.saturating_sub(1),
                "const" if depth == 0 => drop(constants.insert(self.word(i + 1))),
                _ => {}
            }
        }
        let mut out = Vec::new();
        for (function, range) in &self.functions {
            let body = self.until(range.start, "{");
            let mut names = constants.clone();
            for i in range.clone() {
                match self.word(i) {
                    ":" if i < body && !self.word(i + 1).starts_with("texture_") => drop(names.insert(self.word(i - 1))),
                    "let" | "var" | "const" | "for" => {
                        let mut name = i + 1;
                        while matches!(self.word(name), "mut" | "(" | "var") {
                            name += 1;
                        }
                        names.insert(self.word(name));
                    }
                    _ => {}
                }
            }
            let mut attribute_ends = 0;
            for i in range.clone() {
                if self.word(i) == "#" {
                    attribute_ends = self.until(i + 2, "]");
                }
                let before = self.word(i.wrapping_sub(1));
                let after = self.word(i + 1);
                let label = self.rust && after == ":" && i > body && !matches!(before, "let" | "mut");
                let is_variable = self.tokens[i].kind == Kind::Name
                    && names.contains(self.word(i))
                    && !(matches!(before, "." | "@" | "fn") || after == "(" || label || i < attribute_ends);
                if !is_variable {
                    continue;
                }
                let mut what = self.word(i).to_owned();
                let mut last = i;
                loop {
                    let (function, in_loop) = (function.clone(), self.in_loop[i]);
                    out.push(Place { function, what: what.clone(), first: i, last, in_loop });
                    if self.word(last + 1) != "." || self.tokens.get(last + 2).is_none_or(|t| t.kind != Kind::Name) {
                        break;
                    }
                    last += 2;
                    what = format!("{what}.{}", self.word(last));
                }
            }
        }
        out
    }

    /// `places` in the order they run with the fixed loops written out,
    /// by their indices.
    fn written_out(&self, places: &[Place]) -> Vec<usize> {
        self.run(&(0..places.len()).collect::<Vec<_>>(), places, 0..usize::MAX)
    }

    /// Those of `these` in tokens `within`, a loop's repeated.
    fn run(&self, these: &[usize], places: &[Place], within: std::ops::Range<usize>) -> Vec<usize> {
        let mut out = Vec::new();
        let mut at = 0;
        while let Some(&place) = these.get(at) {
            let token = places[place].first;
            // The outermost loop it's in (its variable counts), inside `within`.
            let around = self
                .loops
                .iter()
                .filter(|(own, body, _)| *own >= within.start && body.end <= within.end && (*own..body.end).contains(&token))
                .min_by_key(|(own, ..)| *own);
            let Some((_, body, steps)) = around else {
                out.push(place);
                at += 1;
                continue;
            };
            let inside = these[at..].iter().take_while(|p| places[**p].first < body.end).count();
            let (own, rest) = these[at..at + inside].split_at(
                these[at..at + inside].iter().take_while(|p| places[**p].first < body.start).count(),
            );
            let once: Vec<usize> = own.iter().copied().chain(self.run(rest, places, body.clone())).collect();
            for _ in 0..*steps {
                out.extend(&once);
            }
            at += inside;
        }
        out
    }
}
