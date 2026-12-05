//! The platform a `compile_commands.json` entry builds for, and the predefined macros that
//! follow from it.
//!
//! Only what the compiler and its target flag settle is inferred. A gcc-like compiler with no
//! target builds for the host of the database, taken to be Linux unless a target says Apple.
//! Everything else (CPU features, `-march`, compiler versions) stays unknown: a macro that is
//! not listed here is never assumed absent.

use super::cond_expr::{Def, MacroEnv};

/// The operating system a file is compiled for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Os {
    /// Linux (`__linux__`, `__unix__`).
    Linux,
    /// macOS and iOS (`__APPLE__`, `__MACH__`).
    Apple,
    /// Windows (`_WIN32`).
    Windows,
}

/// The inferred build platform of one compiler invocation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Platform {
    /// The operating system.
    pub os: Os,
    /// MSVC-style compiler (`cl`, `clang-cl`): `_MSC_VER` is defined.
    pub msvc: bool,
    /// A gcc-family compiler (`gcc`, `g++`): `__clang__` is absent.
    pub gcc: bool,
    /// A clang-family compiler: `__clang__` is defined.
    pub clang: bool,
    /// The target is a 64-bit Windows one (`_WIN64`).
    pub win64: bool,
}

/// Compiler launchers that precede the real compiler in a command.
const LAUNCHERS: [&str; 4] = ["ccache", "sccache", "distcc", "icecc"];

fn basename(arg: &str) -> String {
    let name = arg.rsplit(['/', '\\']).next().unwrap_or(arg);
    let name = name.strip_suffix(".exe").unwrap_or(name);
    name.to_ascii_lowercase()
}

/// `gcc-13` is `gcc`; `aarch64-linux-gnu-gcc` is not recognised.
fn family(name: &str) -> &str {
    match name.rsplit_once('-') {
        Some((base, ver)) if !ver.is_empty() && ver.bytes().all(|b| b.is_ascii_digit()) => base,
        _ => name,
    }
}

/// The value of `--target=T`, `--target T`, `-target T` or `-target=T`.
fn target(args: &[String]) -> Option<String> {
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        for flag in ["--target", "-target"] {
            if a == flag {
                return args.get(i + 1).map(|s| s.to_ascii_lowercase());
            }
            if let Some(v) = a.strip_prefix(flag).and_then(|r| r.strip_prefix('=')) {
                return Some(v.to_ascii_lowercase());
            }
        }
        i += 1;
    }
    None
}

impl Platform {
    /// Infers the platform from a compiler argument list (compiler first); `None` when the
    /// compiler or target is not one this table knows.
    pub fn infer(args: &[String]) -> Option<Platform> {
        let compiler = args
            .iter()
            .find(|a| !LAUNCHERS.contains(&basename(a).as_str()))?;
        let name = basename(compiler);
        let fam = family(&name);
        let msvc = matches!(fam, "cl" | "clang-cl");
        let gcc = matches!(fam, "gcc" | "g++");
        let clang = matches!(fam, "clang" | "clang++" | "clang-cl");
        if !(msvc || matches!(fam, "gcc" | "g++" | "cc" | "c++" | "clang" | "clang++")) {
            return None;
        }
        let target = target(args);
        let t = target.as_deref();
        let has = |words: &[&str]| t.is_some_and(|t| words.iter().any(|w| t.contains(w)));
        let is64 = has(&["x86_64", "amd64", "x64", "aarch64", "arm64"]);
        let os = if has(&["android", "wasm", "emscripten", "none"]) {
            return None; // embedded, mobile and wasm targets are not modelled
        } else if msvc || has(&["windows", "msvc", "mingw", "win32"]) {
            Os::Windows
        } else if has(&["apple", "darwin", "macos", "ios"]) {
            Os::Apple
        } else if t.is_none() || has(&["linux"]) {
            Os::Linux
        } else {
            return None;
        };
        Some(Platform {
            os,
            msvc,
            gcc,
            clang,
            win64: os == Os::Windows && is64,
        })
    }

    /// Adds this platform's predefined macros to `env`.
    pub fn apply(&self, env: &mut MacroEnv) {
        let defined = |env: &mut MacroEnv, names: &[&str], def: Def| {
            for n in names {
                env.set(n, def);
            }
        };
        match self.os {
            Os::Linux => {
                defined(env, &["__linux__", "__linux", "__unix__"], Def::Int(1));
                defined(
                    env,
                    &["_WIN32", "_WIN64", "_MSC_VER", "__APPLE__", "__MACH__"],
                    Def::Absent,
                );
                defined(env, &["__ANDROID__", "__EMSCRIPTEN__"], Def::Absent);
            }
            Os::Apple => {
                defined(env, &["__APPLE__", "__MACH__"], Def::Int(1));
                defined(
                    env,
                    &["_WIN32", "_WIN64", "_MSC_VER", "__linux__", "__ANDROID__"],
                    Def::Absent,
                );
            }
            Os::Windows => {
                defined(env, &["_WIN32"], Def::Int(1));
                defined(env, &["__linux__", "__APPLE__", "__unix__"], Def::Absent);
                if self.win64 {
                    env.set("_WIN64", Def::Int(1));
                }
            }
        }
        // Defined, with a value that is not modelled: `defined(X)` is true, `X >= 5` unknown.
        if self.msvc {
            env.set("_MSC_VER", Def::Opaque);
        }
        if self.os != Os::Windows && (self.gcc || self.clang) {
            env.set("__GNUC__", Def::Opaque);
        }
        if self.clang {
            env.set("__clang__", Def::Opaque);
        } else if self.gcc {
            env.set("__clang__", Def::Absent);
        }
    }
}
