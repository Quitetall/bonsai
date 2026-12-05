//! A conditional-directive pass that blanks the branches it can prove inactive.
//!
//! tree-sitter reads every branch of an `#if` chain as live code, so two arms that open the
//! same function differently parse as an error. This pass runs first and replaces each line of
//! a provably dead branch with an empty line, so line numbers and the line count do not move.
//!
//! Directive lines. A chain in which every branch was decided (no unknown condition) is plain
//! code once its dead branches are emptied, so its `#if`/`#elif`/`#else`/`#endif` lines are
//! emptied too: tree-sitter then reads the live branch as ordinary code, which is what lets a
//! function that opens in one arm and closes after the `#endif` parse. A chain with an unknown
//! condition keeps all its directive lines as written, with only the provably dead bodies
//! emptied, so the structure tree-sitter sees stays balanced. Directives inside a dead branch
//! go with it, nested `#if` and `#endif` together.
//!
//! Conditions are three-valued ([`cond_expr`](super::cond_expr)). A branch is removed only
//! when its own condition is false while nothing earlier in its chain was unknown, or when an
//! earlier branch of the chain was true. After an unknown condition every later branch of that
//! chain stays. A name the environment does not know is unknown, so an include guard
//! (`#ifndef X_H`) is never removed. A `#define` or `#undef` inside a branch that may not run
//! is valid for the rest of that branch and forgotten when the branch ends.
//!
//! Input the pass cannot make sense of (an unmatched `#endif`, a missing one, `#else` twice)
//! gives back the original text with [`Stats::fell_back`] set.

use super::cond_expr::{body_def, eval, is_defined, is_ident, Def, MacroEnv, Tri};

/// What the pass did to one file.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Stats {
    /// Lines replaced by empty lines.
    pub lines_removed: usize,
    /// Conditions that could not be decided.
    pub unknown_conditions: usize,
    /// The directives were unbalanced; the text is the original.
    pub fell_back: bool,
}

/// One open `#if` chain.
struct Frame {
    /// The region around the chain is kept.
    parent_live: bool,
    /// The region around the chain certainly runs when the file is compiled.
    parent_sure: bool,
    /// An earlier branch was true: the rest are dead.
    taken: bool,
    /// An earlier condition was unknown: the rest stay.
    unknown_seen: bool,
    /// The current branch is kept.
    live: bool,
    /// The current branch certainly runs.
    sure: bool,
    /// Names defined or undefined in this branch while it was uncertain.
    touched: Vec<String>,
    /// `#else` was seen.
    seen_else: bool,
    /// Output line numbers of this chain's directive lines.
    directive_lines: Vec<usize>,
}

/// Where the line scanner is between lines.
enum Lex {
    Code,
    Block,
    Raw(String),
}

/// Moves `state` past one physical line: block comments and raw strings can hide a `#`.
fn advance(line: &str, state: &mut Lex) {
    let b = line.as_bytes();
    let mut i = 0;
    while i < b.len() {
        match state {
            Lex::Block => match line[i..].find("*/") {
                Some(n) => {
                    i += n + 2;
                    *state = Lex::Code;
                }
                None => return,
            },
            Lex::Raw(delim) => {
                let end = format!("){delim}\"");
                match line[i..].find(&end) {
                    Some(n) => {
                        i += n + end.len();
                        *state = Lex::Code;
                    }
                    None => return,
                }
            }
            Lex::Code => match b[i] {
                b'/' if b.get(i + 1) == Some(&b'/') => return,
                b'/' if b.get(i + 1) == Some(&b'*') => {
                    *state = Lex::Block;
                    i += 2;
                }
                b'"' if i > 0 && b[i - 1] == b'R' => {
                    let rest = &line[i + 1..];
                    match rest.find('(') {
                        Some(n) if n <= 16 && !rest[..n].contains(['"', ' ', '\\']) => {
                            *state = Lex::Raw(rest[..n].to_string());
                            i += n + 2;
                        }
                        _ => i += 1,
                    }
                }
                b'"' | b'\'' => {
                    let quote = b[i];
                    let digit_sep = quote == b'\'' && i > 0 && b[i - 1].is_ascii_alphanumeric();
                    i += 1;
                    if !digit_sep {
                        while i < b.len() && b[i] != quote {
                            i += if b[i] == b'\\' { 2 } else { 1 };
                        }
                        i += 1;
                    }
                }
                _ => i += 1,
            },
        }
    }
}

/// `text` without `/* */` and `//` comments (string literals are left alone).
fn strip_comments(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        if rest.starts_with("//") {
            break;
        } else if rest.starts_with("/*") {
            match rest[2..].find("*/") {
                Some(n) => {
                    rest = &rest[n + 4..];
                    out.push(' ');
                }
                None => break,
            }
        } else if c == '"' {
            let mut end = 1;
            let b = rest.as_bytes();
            while end < b.len() && b[end] != b'"' {
                end += if b[end] == b'\\' { 2 } else { 1 };
            }
            let end = (end + 1).min(rest.len());
            out.push_str(&rest[..end]);
            rest = &rest[end..];
        } else {
            out.push(c);
            rest = &rest[c.len_utf8()..];
        }
    }
    out
}

fn first_ident(s: &str) -> Option<&str> {
    let s = s.trim_start();
    let end = s
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .unwrap_or(s.len());
    is_ident(&s[..end]).then_some(&s[..end])
}

/// The directive's name and the rest of its line, if `logical` is a directive.
fn directive(logical: &str) -> Option<(&str, &str)> {
    let rest = logical.trim_start().strip_prefix('#')?.trim_start();
    let end = rest
        .find(|c: char| !c.is_ascii_alphabetic())
        .unwrap_or(rest.len());
    Some((&rest[..end], &rest[end..]))
}

/// The state while the pass walks a file.
struct Walk {
    env: MacroEnv,
    stack: Vec<Frame>,
    stats: Stats,
    /// Directive lines of chains that closed fully decided: blanked once their `#endif` is out.
    to_blank: Vec<usize>,
}

impl Walk {
    fn live(&self) -> bool {
        self.stack.last().is_none_or(|f| f.live)
    }

    fn sure(&self) -> bool {
        self.stack.last().is_none_or(|f| f.sure)
    }

    /// Records `name` in the environment; forgotten at the end of an uncertain branch.
    fn define(&mut self, name: &str, def: Def) {
        self.env.set(name, def);
        if !self.sure() {
            if let Some(top) = self.stack.last_mut() {
                top.touched.push(name.to_string());
            }
        }
    }

    /// Ends the current branch of the top frame.
    fn finish_branch(&mut self) {
        let Some(top) = self.stack.last_mut() else {
            return;
        };
        if top.live && !top.sure {
            for name in std::mem::take(&mut top.touched) {
                self.env.forget(&name);
            }
        }
    }

    /// Sets the top frame's current branch from `cond`, evaluated only when it matters.
    fn branch(&mut self, cond: impl FnOnce(&MacroEnv) -> Tri) {
        let Some(f) = self.stack.last_mut() else {
            return;
        };
        if !f.parent_live || f.taken {
            f.live = false;
            f.sure = false;
        } else if f.unknown_seen {
            f.live = true;
            f.sure = false;
        } else {
            match cond(&self.env) {
                Tri::False => {
                    f.live = false;
                    f.sure = false;
                }
                Tri::True => {
                    f.live = true;
                    f.sure = f.parent_sure;
                    f.taken = true;
                }
                Tri::Unknown => {
                    f.live = true;
                    f.sure = false;
                    f.unknown_seen = true;
                    self.stats.unknown_conditions += 1;
                }
            }
        }
    }

    /// One directive. Returns whether its own lines are kept; `None` on unbalanced input.
    fn step(&mut self, name: &str, rest: &str, at: std::ops::Range<usize>) -> Option<bool> {
        let was_live = self.live();
        match name {
            "if" | "ifdef" | "ifndef" => {
                self.stack.push(Frame {
                    parent_live: was_live,
                    parent_sure: self.sure(),
                    taken: false,
                    unknown_seen: false,
                    live: false,
                    sure: false,
                    touched: Vec::new(),
                    seen_else: false,
                    directive_lines: at.collect(),
                });
                self.branch(|env| condition(name, rest, env));
            }
            "elif" | "elifdef" | "elifndef" => {
                if self.stack.last()?.seen_else {
                    return None;
                }
                self.finish_branch();
                self.stack.last_mut()?.directive_lines.extend(at);
                let parent_live = self.stack.last()?.parent_live;
                self.branch(|env| condition(name, rest, env));
                return Some(parent_live);
            }
            "else" => {
                if std::mem::replace(&mut self.stack.last_mut()?.seen_else, true) {
                    return None;
                }
                self.finish_branch();
                self.stack.last_mut()?.directive_lines.extend(at);
                let parent_live = self.stack.last()?.parent_live;
                self.branch(|_| Tri::True);
                return Some(parent_live);
            }
            "endif" => {
                self.finish_branch();
                let mut frame = self.stack.pop()?;
                frame.directive_lines.extend(at);
                // Nothing in the chain is undecided: it is plain code, so its directives go.
                if !frame.unknown_seen {
                    self.to_blank.append(&mut frame.directive_lines);
                }
                return Some(frame.parent_live);
            }
            "define" if was_live => {
                if let Some(n) = first_ident(rest) {
                    let after = rest.trim_start()[n.len()..].to_string();
                    let def = if after.starts_with('(') {
                        Def::Opaque
                    } else {
                        body_def(&after)
                    };
                    self.define(n, def);
                }
            }
            "undef" if was_live => {
                if let Some(n) = first_ident(rest) {
                    self.define(n, Def::Absent);
                }
            }
            _ => {}
        }
        Some(was_live)
    }
}

/// The truth of one `#if`-family condition.
fn condition(name: &str, rest: &str, env: &MacroEnv) -> Tri {
    let flip = |t: Tri| match t {
        Tri::True => Tri::False,
        Tri::False => Tri::True,
        Tri::Unknown => Tri::Unknown,
    };
    let defined = |rest: &str| first_ident(rest).map_or(Tri::Unknown, |n| is_defined(n, env));
    match name {
        "if" | "elif" => eval(rest, env),
        "ifdef" | "elifdef" => defined(rest),
        _ => flip(defined(rest)),
    }
}

/// `text` with every proven-inactive line emptied, and what was done.
pub fn active_text(text: &str, env: &MacroEnv) -> (String, Stats) {
    let mut walk = Walk {
        env: env.clone(),
        stack: Vec::new(),
        stats: Stats::default(),
        to_blank: Vec::new(),
    };
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let mut out: Vec<&str> = Vec::with_capacity(lines.len());
    let mut lex = Lex::Code;
    let mut i = 0;
    while i < lines.len() {
        let start = i;
        let mut logical = String::new();
        let is_directive = matches!(lex, Lex::Code) && lines[i].trim_start().starts_with('#');
        advance(lines[i], &mut lex);
        if is_directive {
            logical.push_str(lines[i].trim_end_matches(['\r', '\n']));
            while logical.ends_with('\\') && i + 1 < lines.len() {
                logical.pop();
                i += 1;
                advance(lines[i], &mut lex);
                logical.push_str(lines[i].trim_end_matches(['\r', '\n']));
            }
        }
        i += 1;
        let keep = if is_directive {
            let clean = strip_comments(&logical);
            match directive(&clean) {
                Some((name, rest)) => {
                    match walk.step(name, rest, out.len()..out.len() + (i - start)) {
                        Some(keep) => keep,
                        None => return fallback(text, walk.stats),
                    }
                }
                None => walk.live(),
            }
        } else {
            walk.live()
        };
        for line in &lines[start..i] {
            out.push(if keep { line } else { ending(line) });
        }
        for n in std::mem::take(&mut walk.to_blank) {
            out[n] = ending(lines[n]);
        }
    }
    if !walk.stack.is_empty() {
        return fallback(text, walk.stats);
    }
    walk.stats.lines_removed = out.iter().zip(&lines).filter(|(o, l)| o != l).count();
    (out.concat(), walk.stats)
}

/// The line break of `line` alone.
fn ending(line: &str) -> &str {
    &line[line.trim_end_matches(['\r', '\n']).len()..]
}

fn fallback(text: &str, stats: Stats) -> (String, Stats) {
    (
        text.to_string(),
        Stats {
            lines_removed: 0,
            fell_back: true,
            ..stats
        },
    )
}
