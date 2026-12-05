//! The conditional-directive pass, the expression evaluator and the platform table.

use super::cond_expr::{eval, Def, MacroEnv, Tri};
use super::conditionals::{active_text, Stats};
use super::platform::Platform;

fn env(defs: &[(&str, Def)]) -> MacroEnv {
    let mut e = MacroEnv::new();
    for (n, d) in defs {
        e.set(n, *d);
    }
    e
}

fn run(text: &str, e: &MacroEnv) -> (String, Stats) {
    let (out, stats) = active_text(text, e);
    assert_eq!(
        out.matches('\n').count(),
        text.matches('\n').count(),
        "line count moved"
    );
    (out, stats)
}

fn ev(expr: &str) -> Tri {
    eval(
        expr,
        &env(&[
            ("ONE", Def::Int(1)),
            ("ZERO", Def::Int(0)),
            ("OPAQUE", Def::Opaque),
            ("GONE", Def::Absent),
        ]),
    )
}

#[test]
fn every_operator_evaluates() {
    for t in [
        "1",
        "0x10 == 16",
        "1L",
        "2UL == 2",
        "0b11 == 3",
        "010 == 8",
        "!0",
        "!!1",
        "~0 == -1",
        "-1 < 0",
        "+1",
        "1 && 2",
        "0 || 3",
        "1 == 1",
        "1 != 2",
        "1 < 2",
        "2 > 1",
        "1 <= 1",
        "1 >= 1",
        "1 + 2 == 3",
        "5 - 2 == 3",
        "2 * 3 == 6",
        "7 / 2 == 3",
        "7 % 4 == 3",
        "(1 + 2) * 3 == 9",
        "1 ? 1 : 0",
        "0 ? 0 : 1",
        "(1 << 3) == 8",
        "(8 >> 2) == 2",
        "(6 & 3) == 2",
        "(6 | 1) == 7",
        "(6 ^ 3) == 5",
        "defined ONE",
        "defined(ONE)",
        "defined ( GONE ) == 0",
        "ONE",
        "!GONE",
        "ONE + ONE == 2",
    ] {
        assert_eq!(ev(t), Tri::True, "{t}");
    }
    for t in [
        "0",
        "0L",
        "!1",
        "1 && 0",
        "0 || 0",
        "1 == 2",
        "1 != 1",
        "2 < 1",
        "1 > 2",
        "2 <= 1",
        "1 >= 2",
        "1 + 1 == 3",
        "1 ? 0 : 1",
        "0 ? 1 : 0",
        "defined GONE",
        "defined(NEVER_SEEN) && 0",
        "ZERO",
        "GONE",
        "1 / 2",
    ] {
        assert_eq!(ev(t), Tri::False, "{t}");
    }
}

#[test]
fn unknown_names_are_unknown_not_zero() {
    for t in [
        "MISSING",
        "!MISSING",
        "MISSING == 0",
        "defined(MISSING)",
        "OPAQUE",
        "OPAQUE > 3",
        "MISSING + 1",
        "__has_include(<x.h>)",
        "FN(1, 2)",
        "'a' == 97",
    ] {
        assert_eq!(ev(t), Tri::Unknown, "{t}");
    }
}

#[test]
fn short_circuit_decides_through_unknown() {
    assert_eq!(ev("0 && MISSING"), Tri::False);
    assert_eq!(ev("MISSING && 0"), Tri::False);
    assert_eq!(ev("1 || MISSING"), Tri::True);
    assert_eq!(ev("MISSING || 1"), Tri::True);
    assert_eq!(ev("1 && MISSING"), Tri::Unknown);
    assert_eq!(ev("0 || MISSING"), Tri::Unknown);
    assert_eq!(ev("MISSING && MISSING"), Tri::Unknown);
    assert_eq!(ev("defined(GONE) && MISSING > 2"), Tri::False);
    assert_eq!(ev("MISSING ? 1 : 1"), Tri::True);
    assert_eq!(ev("MISSING ? 1 : 0"), Tri::Unknown);
    assert_eq!(ev("1 ? 5 : MISSING"), Tri::True);
}

#[test]
fn garbage_expressions_are_unknown_and_do_not_panic() {
    for t in [
        "",
        "(",
        ")",
        "1 +",
        "1 2",
        "&& 1",
        "1 ? 2",
        "defined",
        "defined(",
        "defined(1)",
        "1 / 0",
        "1 % 0",
        "1 << 99",
        "'unterminated",
        "0x",
        "1e5",
        "999999999999999999999999",
        "@",
        "((((",
        "#",
        "1 , 2",
        "defined(A",
        "FN(",
        "-",
    ] {
        assert_eq!(ev(t), Tri::Unknown, "{t:?}");
    }
    let deep = format!("{}1{}", "(".repeat(5000), ")".repeat(5000));
    assert_eq!(ev(&deep), Tri::Unknown);
    let nots = format!("{}1", "!".repeat(5000));
    assert_eq!(ev(&nots), Tri::Unknown);
}

#[test]
fn false_branch_is_blanked_and_directives_are_kept() {
    let text = "#if 0\nint a;\n#else\nint b;\n#endif\nint c;\n";
    let (out, stats) = run(text, &MacroEnv::new());
    assert_eq!(out, "\n\n\nint b;\n\nint c;\n");
    assert_eq!(stats.lines_removed, 4);
    let (out, _) = run("#if 1\nint a;\n#else\nint b;\n#endif\n", &MacroEnv::new());
    assert_eq!(out, "\nint a;\n\n\n\n");
}

#[test]
fn ifdef_family_and_elif_family() {
    let e = env(&[("A", Def::Int(1)), ("B", Def::Absent)]);
    let text =
        "#ifdef B\nx\n#elifdef A\ny\n#else\nz\n#endif\n#ifndef A\np\n#elifndef B\nq\n#endif\n";
    let (out, _) = run(text, &e);
    assert_eq!(out, "\n\n\ny\n\n\n\n\n\n\nq\n\n");
}

#[test]
fn an_unknown_condition_keeps_every_later_branch() {
    let e = env(&[("W", Def::Absent)]);
    let text = "#if MISSING\na\n#elif defined(W)\nb\n#elif 0\nc\n#else\nd\n#endif\n";
    let (out, stats) = run(text, &e);
    assert_eq!(out, text);
    assert_eq!(stats.lines_removed, 0);
    assert_eq!(stats.unknown_conditions, 1);
}

#[test]
fn a_true_branch_kills_the_rest_of_the_chain() {
    let text = "#if 0\na\n#elif 1\nb\n#elif MISSING\nc\n#else\nd\n#endif\n";
    let (out, _) = run(text, &MacroEnv::new());
    assert_eq!(out, "\n\n\nb\n\n\n\n\n\n");
}

#[test]
fn nested_removal_covers_inner_directives() {
    let text = "#if 0\n#if MISSING\na\n#else\nb\n#endif\n#define X 1\n#else\n#if MISSING\nc\n#endif\n#endif\n";
    let (out, stats) = run(text, &MacroEnv::new());
    assert_eq!(out, "\n\n\n\n\n\n\n\n#if MISSING\nc\n#endif\n\n");
    assert_eq!(stats.lines_removed, 9);
    // Unknown branches nest: a false branch inside is still removed.
    let (out, _) = run(
        "#if MISSING\n#if 0\nx\n#endif\ny\n#endif\n",
        &MacroEnv::new(),
    );
    assert_eq!(out, "#if MISSING\n\n\n\ny\n#endif\n");
}

#[test]
fn include_guards_stay_active() {
    let text = "#ifndef X_H\n#define X_H\nint f();\n#endif\n";
    let (out, stats) = run(text, &MacroEnv::new());
    assert_eq!(out, text);
    assert_eq!(stats.unknown_conditions, 1);
    let (out, _) = run(
        "#ifndef X_H\n#define X_H\n#if X_H\nint f();\n#endif\n#endif\n",
        &MacroEnv::new(),
    );
    assert_eq!(
        out,
        "#ifndef X_H\n#define X_H\n#if X_H\nint f();\n#endif\n#endif\n"
    );
    let (out, _) = run(
        "#ifndef X_H\n#define X_H\n#if X_H == 2\nint f();\n#endif\n#endif\n",
        &MacroEnv::new(),
    );
    // `#define X_H` is empty: its value is not modelled, so nothing is removed.
    assert!(out.contains("int f();"));
}

#[test]
fn in_file_defines_apply_in_order() {
    let text = "#if FOO\na\n#endif\n#define FOO 0\n#if FOO\nb\n#endif\n#undef FOO\n#if defined(FOO)\nc\n#endif\n#define FOO 2\n#if FOO == 2\nd\n#endif\n";
    let (out, _) = run(text, &MacroEnv::new());
    assert_eq!(
        out,
        "#if FOO\na\n#endif\n#define FOO 0\n\n\n\n#undef FOO\n\n\n\n#define FOO 2\n\nd\n\n"
    );
}

#[test]
fn defines_in_dead_or_uncertain_branches_do_not_leak() {
    // A dead branch's define never happens.
    let (out, _) = run(
        "#if 0\n#define A 1\n#endif\n#ifdef A\nx\n#endif\n",
        &MacroEnv::new(),
    );
    assert!(out.contains("#ifdef A\nx"));
    // An uncertain branch's define is usable inside it but forgotten after it.
    let text = "#if MISSING\n#define A 0\n#if A\nin\n#endif\n#endif\n#if A\nafter\n#endif\n";
    let (out, _) = run(text, &MacroEnv::new());
    assert_eq!(
        out,
        "#if MISSING\n#define A 0\n\n\n\n#endif\n#if A\nafter\n#endif\n"
    );
    // The sibling branch must not see the earlier branch's define either.
    let text = "#define A 1\n#if MISSING\n#undef A\n#else\n#if A\nz\n#endif\n#endif\n";
    let (out, _) = run(text, &MacroEnv::new());
    assert!(out.contains("\nz\n"));
}

#[test]
fn continuations_in_directives_and_crlf() {
    let text = "#if defined(A) && \\\n    0\nx\n#else\ny\n#endif\n";
    let (out, _) = run(text, &env(&[("A", Def::Int(1))]));
    assert_eq!(out, "\n\n\n\ny\n\n");
    let (out, _) = run("#if 0\r\nx\r\n#endif\r\n", &MacroEnv::new());
    assert_eq!(out, "\r\n\r\n\r\n");
    // A removed multi-line #define goes entirely.
    let (out, _) = run(
        "#if 0\n#define M(a) \\\n  a + \\\n  1\n#endif\n",
        &MacroEnv::new(),
    );
    assert_eq!(out, "\n\n\n\n\n");
    // No trailing newline.
    let (out, _) = run("#if 0\nx\n#endif", &MacroEnv::new());
    assert_eq!(out, "\n\n");
}

#[test]
fn comments_and_strings_do_not_hide_or_invent_directives() {
    let text = "/*\n#if 0\n*/\nint a;\nconst char *s = R\"x(\n#endif\n)x\";\n#if 1 // note\nb\n#else /* c */\nc\n#endif\n";
    let (out, _) = run(text, &MacroEnv::new());
    assert_eq!(
        out,
        "/*\n#if 0\n*/\nint a;\nconst char *s = R\"x(\n#endif\n)x\";\n\nb\n\n\n\n"
    );
}

#[test]
fn unbalanced_input_falls_back_to_the_raw_text() {
    for text in [
        "#endif\nint a;\n",
        "#if 0\nint a;\n",
        "#else\nx\n",
        "#if 0\n#else\n#else\n#endif\n",
        "#if 0\n#else\n#elif 1\n#endif\n",
        "#elif 1\n",
    ] {
        let (out, stats) = active_text(text, &MacroEnv::new());
        assert_eq!(out, text, "{text:?}");
        assert!(stats.fell_back);
        assert_eq!(stats.lines_removed, 0);
    }
    for text in [
        "#if\n#endif\n",
        "#if (((\nx\n#endif\n",
        "#ifdef\nx\n#endif\n",
        "#\n",
        "# 1 \"f.c\"\n",
        "\u{0}\u{1F600}#if ?\n#endif",
    ] {
        let (out, _) = active_text(text, &MacroEnv::new());
        assert_eq!(out, text, "{text:?}");
    }
}

fn args(cmd: &str) -> Vec<String> {
    cmd.split_whitespace().map(String::from).collect()
}

#[test]
fn platform_table_follows_compiler_and_target() {
    let linux = Platform::infer(&args("/usr/bin/gcc -O2 -c a.c")).expect("gcc is known");
    let mut e = MacroEnv::new();
    linux.apply(&mut e);
    assert_eq!(e.get("__linux__"), Some(Def::Int(1)));
    assert_eq!(e.get("_WIN32"), Some(Def::Absent));
    assert_eq!(e.get("__APPLE__"), Some(Def::Absent));
    assert_eq!(e.get("__GNUC__"), Some(Def::Opaque));
    assert_eq!(e.get("__clang__"), Some(Def::Absent));
    assert_eq!(e.get("__AVX2__"), None);

    let win = Platform::infer(&args("C:\\VS\\bin\\cl.exe /O2 /c a.cpp")).expect("cl is known");
    let mut e = MacroEnv::new();
    win.apply(&mut e);
    assert_eq!(e.get("_WIN32"), Some(Def::Int(1)));
    assert_eq!(e.get("_MSC_VER"), Some(Def::Opaque));
    assert_eq!(e.get("__linux__"), Some(Def::Absent));
    assert_eq!(e.get("_WIN64"), None);

    let mingw = Platform::infer(&args("clang --target=x86_64-w64-mingw32 -c a.c")).expect("mingw");
    let mut e = MacroEnv::new();
    mingw.apply(&mut e);
    assert_eq!(e.get("_WIN64"), Some(Def::Int(1)));
    assert_eq!(e.get("_MSC_VER"), None);

    let mac = Platform::infer(&args("clang -target arm64-apple-macos -c a.c")).expect("apple");
    let mut e = MacroEnv::new();
    mac.apply(&mut e);
    assert_eq!(e.get("__APPLE__"), Some(Def::Int(1)));
    assert_eq!(e.get("__linux__"), Some(Def::Absent));

    assert!(Platform::infer(&args("ccache gcc-13 -c a.c")).is_some());
    for unknown in [
        "arm-none-eabi-gcc -c a.c",
        "emcc a.c",
        "nvcc a.cu",
        "clang --target=aarch64-linux-android -c a.c",
        "",
    ] {
        assert!(Platform::infer(&args(unknown)).is_none(), "{unknown}");
    }
}

#[test]
fn define_flags_set_values() {
    let mut e = MacroEnv::new();
    for f in ["A", "B=0", "C=0x10", "D=foo", "E(x)=x", "F=", "bad name"] {
        e.define_flag(f);
    }
    assert_eq!(e.get("A"), Some(Def::Int(1)));
    assert_eq!(e.get("B"), Some(Def::Int(0)));
    assert_eq!(e.get("C"), Some(Def::Int(16)));
    assert_eq!(e.get("D"), Some(Def::Opaque));
    assert_eq!(e.get("E"), Some(Def::Opaque));
    assert_eq!(e.get("F"), Some(Def::Opaque));
    assert_eq!(e.get("bad name"), None);
}
