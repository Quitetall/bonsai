//! Three-valued evaluation of preprocessor conditions.
//!
//! A value is a known integer or [`Val::Unknown`]. An identifier that the environment does not
//! mention is unknown, never `0`: a header Bonsai did not read may define it. Only names the
//! environment records as [`Def::Absent`] evaluate to `0`.

use std::collections::HashMap;

/// What the environment knows about one macro name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Def {
    /// Defined, as an integer.
    Int(i64),
    /// Defined, but the value is not known (`-DX=foo`, a function-like macro).
    Opaque,
    /// Known not to be defined.
    Absent,
}

/// The macros whose state is known. A name not in here is unknown.
#[derive(Debug, Clone, Default)]
pub struct MacroEnv {
    defs: HashMap<String, Def>,
}

impl MacroEnv {
    /// An environment that knows nothing.
    pub fn new() -> Self {
        Self::default()
    }

    /// Records `name`.
    pub fn set(&mut self, name: &str, def: Def) {
        self.defs.insert(name.to_string(), def);
    }

    /// Forgets `name`: it becomes unknown.
    pub fn forget(&mut self, name: &str) {
        self.defs.remove(name);
    }

    /// What is known about `name`.
    pub fn get(&self, name: &str) -> Option<Def> {
        self.defs.get(name).copied()
    }

    /// Adds one `-D` value (`NAME`, `NAME=value`, `NAME(args)=body`).
    pub fn define_flag(&mut self, flag: &str) {
        let (lhs, body) = match flag.split_once('=') {
            Some((l, b)) => (l, Some(b)),
            None => (flag, None),
        };
        let name = lhs.split('(').next().unwrap_or(lhs).trim();
        if !is_ident(name) {
            return;
        }
        let def = match (body, lhs.contains('(')) {
            (_, true) => Def::Opaque,
            (None, false) => Def::Int(1),
            (Some(b), false) => body_def(b),
        };
        self.set(name, def);
    }
}

/// The definition an object-like macro body stands for.
pub fn body_def(body: &str) -> Def {
    let mut text = body.trim();
    // `(1)` and `((1))`.
    while let Some(inner) = text.strip_prefix('(').and_then(|t| t.strip_suffix(')')) {
        text = inner.trim();
    }
    let (neg, digits) = match text.strip_prefix('-') {
        Some(rest) => (true, rest.trim()),
        None => (false, text),
    };
    match parse_int(digits) {
        Some(n) => Def::Int(if neg { n.wrapping_neg() } else { n }),
        None => Def::Opaque,
    }
}

/// Whether `s` is a C identifier.
pub fn is_ident(s: &str) -> bool {
    let mut chars = s.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// An integer literal: decimal, octal, `0x`, `0b`, with `u`/`l` suffixes.
pub fn parse_int(s: &str) -> Option<i64> {
    let t = s.trim_end_matches(['u', 'U', 'l', 'L']);
    if t.is_empty() || s.len() - t.len() > 3 {
        return None;
    }
    let t = t.replace('\'', "");
    let n = if let Some(h) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        u64::from_str_radix(h, 16).ok()?
    } else if let Some(b) = t.strip_prefix("0b").or_else(|| t.strip_prefix("0B")) {
        u64::from_str_radix(b, 2).ok()?
    } else if t.len() > 1 && t.starts_with('0') {
        u64::from_str_radix(&t[1..], 8).ok()?
    } else {
        t.parse::<u64>().ok()?
    };
    Some(n as i64)
}

/// A condition's value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Val {
    /// A known integer.
    Int(i64),
    /// Not decidable from what is known.
    Unknown,
}

/// A condition's truth.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tri {
    /// Provably true.
    True,
    /// Provably false.
    False,
    /// Not decidable.
    Unknown,
}

impl Val {
    /// Truth of the value.
    pub fn tri(self) -> Tri {
        match self {
            Val::Int(0) => Tri::False,
            Val::Int(_) => Tri::True,
            Val::Unknown => Tri::Unknown,
        }
    }
}

/// Evaluates the expression of an `#if` or `#elif`. Anything that does not parse is unknown.
pub fn eval(expr: &str, env: &MacroEnv) -> Tri {
    let Some(tokens) = lex(expr) else {
        return Tri::Unknown;
    };
    let mut p = Parser {
        t: &tokens,
        i: 0,
        env,
        depth: 0,
    };
    match p.ternary() {
        Some(v) if p.i == tokens.len() => v.tri(),
        _ => Tri::Unknown,
    }
}

/// `defined X`, as used by `#ifdef` and `#ifndef`.
pub fn is_defined(name: &str, env: &MacroEnv) -> Tri {
    match env.get(name) {
        Some(Def::Int(_) | Def::Opaque) => Tri::True,
        Some(Def::Absent) => Tri::False,
        None => Tri::Unknown,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Tok {
    Num(i64),
    Id(String),
    Op(&'static str),
    /// A character literal or anything else with no modelled value.
    Opaque,
}

const OPS: [&str; 26] = [
    "&&", "||", "==", "!=", "<=", ">=", "<<", ">>", "!", "~", "<", ">", "+", "-", "*", "/", "%",
    "(", ")", "?", ":", "&", "|", "^", ",", "#",
];

fn lex(s: &str) -> Option<Vec<Tok>> {
    let b = s.as_bytes();
    let mut i = 0;
    let mut out = Vec::new();
    while i < b.len() {
        let c = b[i];
        if c.is_ascii_whitespace() {
            i += 1;
        } else if c.is_ascii_digit() {
            let start = i;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'\'' || b[i] == b'_') {
                i += 1;
            }
            out.push(Tok::Num(parse_int(&s[start..i])?));
        } else if c.is_ascii_alphabetic() || c == b'_' {
            let start = i;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                i += 1;
            }
            out.push(Tok::Id(s[start..i].to_string()));
        } else if c == b'\'' {
            i += 1;
            while i < b.len() && b[i] != b'\'' {
                i += if b[i] == b'\\' { 2 } else { 1 };
            }
            if i >= b.len() {
                return None;
            }
            i += 1;
            out.push(Tok::Opaque);
        } else {
            let op = OPS.iter().find(|op| s[i..].starts_with(**op))?;
            out.push(Tok::Op(op));
            i += op.len();
        }
    }
    Some(out)
}

struct Parser<'a> {
    t: &'a [Tok],
    i: usize,
    env: &'a MacroEnv,
    depth: u32,
}

const MAX_DEPTH: u32 = 64;

fn truth(v: Val) -> Tri {
    v.tri()
}

fn from_bool(b: bool) -> Val {
    Val::Int(i64::from(b))
}

impl Parser<'_> {
    fn eat(&mut self, op: &str) -> bool {
        if matches!(self.t.get(self.i), Some(Tok::Op(o)) if *o == op) {
            self.i += 1;
            true
        } else {
            false
        }
    }

    fn ternary(&mut self) -> Option<Val> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return None;
        }
        let cond = self.binary(0)?;
        let out = if self.eat("?") {
            let a = self.ternary()?;
            if !self.eat(":") {
                return None;
            }
            let b = self.ternary()?;
            match truth(cond) {
                Tri::True => a,
                Tri::False => b,
                Tri::Unknown if a == b => a,
                Tri::Unknown => Val::Unknown,
            }
        } else {
            cond
        };
        self.depth -= 1;
        Some(out)
    }

    /// Binary operators by precedence level, loosest first.
    fn binary(&mut self, level: usize) -> Option<Val> {
        const LEVELS: [&[&str]; 10] = [
            &["||"],
            &["&&"],
            &["|"],
            &["^"],
            &["&"],
            &["==", "!="],
            &["<", ">", "<=", ">="],
            &["<<", ">>"],
            &["+", "-"],
            &["*", "/", "%"],
        ];
        if level == LEVELS.len() {
            return self.unary();
        }
        let mut lhs = self.binary(level + 1)?;
        loop {
            let Some(op) = LEVELS[level].iter().find(|o| self.peek_is(o)) else {
                return Some(lhs);
            };
            self.i += 1;
            let rhs = self.binary(level + 1)?;
            lhs = apply(op, lhs, rhs);
        }
    }

    fn peek_is(&self, op: &str) -> bool {
        matches!(self.t.get(self.i), Some(Tok::Op(o)) if *o == op)
    }

    fn unary(&mut self) -> Option<Val> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return None;
        }
        let out = if self.eat("!") {
            match self.unary()? {
                Val::Int(n) => from_bool(n == 0),
                Val::Unknown => Val::Unknown,
            }
        } else if self.eat("~") {
            map1(self.unary()?, |n| !n)
        } else if self.eat("-") {
            map1(self.unary()?, i64::wrapping_neg)
        } else if self.eat("+") {
            self.unary()?
        } else {
            self.primary()?
        };
        self.depth -= 1;
        Some(out)
    }

    fn primary(&mut self) -> Option<Val> {
        let tok = self.t.get(self.i)?.clone();
        self.i += 1;
        match tok {
            Tok::Num(n) => Some(Val::Int(n)),
            Tok::Opaque => Some(Val::Unknown),
            Tok::Op("(") => {
                let v = self.ternary()?;
                self.eat(")").then_some(v)
            }
            Tok::Id(id) if id == "defined" => {
                let paren = self.eat("(");
                let Some(Tok::Id(name)) = self.t.get(self.i).cloned() else {
                    return None;
                };
                self.i += 1;
                if paren && !self.eat(")") {
                    return None;
                }
                Some(match is_defined(&name, self.env) {
                    Tri::True => Val::Int(1),
                    Tri::False => Val::Int(0),
                    Tri::Unknown => Val::Unknown,
                })
            }
            Tok::Id(id) => {
                // `__has_include(<x>)`, `FN(a, b)`: skip the arguments, value unknown.
                if self.peek_is("(") {
                    let mut depth = 0;
                    while let Some(t) = self.t.get(self.i) {
                        self.i += 1;
                        match t {
                            Tok::Op("(") => depth += 1,
                            Tok::Op(")") => {
                                depth -= 1;
                                if depth == 0 {
                                    return Some(Val::Unknown);
                                }
                            }
                            _ => {}
                        }
                    }
                    return None;
                }
                Some(match self.env.get(&id) {
                    Some(Def::Int(n)) => Val::Int(n),
                    Some(Def::Absent) => Val::Int(0),
                    Some(Def::Opaque) | None => Val::Unknown,
                })
            }
            Tok::Op(_) => None,
        }
    }
}

fn map1(v: Val, f: impl Fn(i64) -> i64) -> Val {
    match v {
        Val::Int(n) => Val::Int(f(n)),
        Val::Unknown => Val::Unknown,
    }
}

/// One binary operator. `&&` and `||` short-circuit on a known operand even when the other is
/// unknown; everything else needs both.
fn apply(op: &str, a: Val, b: Val) -> Val {
    match op {
        "&&" => match (a.tri(), b.tri()) {
            (Tri::False, _) | (_, Tri::False) => Val::Int(0),
            (Tri::True, Tri::True) => Val::Int(1),
            _ => Val::Unknown,
        },
        "||" => match (a.tri(), b.tri()) {
            (Tri::True, _) | (_, Tri::True) => Val::Int(1),
            (Tri::False, Tri::False) => Val::Int(0),
            _ => Val::Unknown,
        },
        _ => match (a, b) {
            (Val::Int(x), Val::Int(y)) => arith(op, x, y).map_or(Val::Unknown, Val::Int),
            _ => Val::Unknown,
        },
    }
}

fn arith(op: &str, x: i64, y: i64) -> Option<i64> {
    Some(match op {
        "|" => x | y,
        "^" => x ^ y,
        "&" => x & y,
        "==" => i64::from(x == y),
        "!=" => i64::from(x != y),
        "<" => i64::from(x < y),
        ">" => i64::from(x > y),
        "<=" => i64::from(x <= y),
        ">=" => i64::from(x >= y),
        "<<" => x.checked_shl(u32::try_from(y).ok()?)?,
        ">>" => x.checked_shr(u32::try_from(y).ok()?)?,
        "+" => x.wrapping_add(y),
        "-" => x.wrapping_sub(y),
        "*" => x.wrapping_mul(y),
        "/" => x.checked_div(y)?,
        "%" => x.checked_rem(y)?,
        _ => return None,
    })
}
