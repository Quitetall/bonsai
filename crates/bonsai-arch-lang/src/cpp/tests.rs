//! Adapter-level tests: build units, include forms and resolution order, roles.

use super::includes::{IncludeForm, UnresolvedKind};
use super::units::{TargetKind, UnitKind};
use super::*;
use crate::item::FileRole;
use std::path::Path;

fn project(files: &[(&str, &str)]) -> CppProject {
    let list: Vec<String> = files.iter().map(|(p, _)| p.to_string()).collect();
    let map: BTreeMap<String, String> = files
        .iter()
        .map(|(p, t)| (p.to_string(), t.to_string()))
        .collect();
    CppProject::load_with(Path::new("/repo"), &list, &|p| map.get(p).cloned())
}

fn edge_targets(p: &CppProject, from: &str) -> Vec<(String, bool)> {
    p.includes
        .edges
        .iter()
        .filter(|e| e.from == from)
        .map(|e| (e.to.clone(), e.heuristic))
        .collect()
}

fn unresolved(p: &CppProject, from: &str) -> Vec<(String, UnresolvedKind)> {
    p.includes
        .unresolved
        .iter()
        .filter(|u| u.file == from)
        .map(|u| (u.spec.clone(), u.kind))
        .collect()
}

const DB: &str = r#"[
  {"directory": "/repo/build", "command": "c++ -I../inc -isystem ../third/include -iquote \"../q dir\" -DFOO=1 -D BAR -c ../src/a.cpp", "file": "../src/a.cpp"},
  {"directory": "/repo", "arguments": ["cc", "-Iinc2", "-I", "/elsewhere/outside", "src/b.c"], "file": "/repo/src/b.c"}
]"#;

#[test]
fn compile_commands_record_per_file_flags() {
    let p = project(&[
        ("build/compile_commands.json", DB),
        ("src/a.cpp", ""),
        ("src/b.c", ""),
    ]);
    assert_eq!(p.units.len(), 1);
    let unit = &p.units[0];
    assert_eq!(unit.kind, UnitKind::CompileCommands);
    assert_eq!(unit.dir, "build");
    assert_eq!(unit.files, ["src/a.cpp", "src/b.c"]);
    let a = &p.files["src/a.cpp"].flags;
    assert_eq!(a.include, ["inc"]);
    assert_eq!(a.system, ["third/include"]);
    assert_eq!(a.iquote, ["q dir"]);
    assert_eq!(a.defines, ["FOO=1", "BAR"]);
    // An include path outside the repository is dropped.
    let b = &p.files["src/b.c"].flags;
    assert_eq!(b.include, ["inc2"]);
    assert_eq!(p.files["src/a.cpp"].unit, Some(0));
    assert_eq!(p.files["src/a.cpp"].role, FileRole::Source);
}

#[test]
fn cmake_directories_record_project_targets_and_literal_includes() {
    let cmake = "project(demo LANGUAGES CXX)\n# a comment (with parens)\nadd_library(core STATIC src/core.cpp)\nadd_executable(tool main.cpp)\ninclude_directories(include \"${CMAKE_CURRENT_SOURCE_DIR}/gen\" ${UNKNOWN}/x)\ntarget_include_directories(core PUBLIC $<BUILD_INTERFACE:${PROJECT_SOURCE_DIR}/pub> $<INSTALL_INTERFACE:include> PRIVATE src SYSTEM ext)\n";
    let p = project(&[
        ("lib/CMakeLists.txt", cmake),
        ("lib/src/core.cpp", ""),
        ("lib/include/api.h", ""),
        ("other/x.cpp", ""),
    ]);
    let unit = &p.units[0];
    assert_eq!(unit.kind, UnitKind::CMake);
    assert_eq!(unit.name, "demo");
    assert_eq!(unit.dir, "lib");
    let targets: Vec<_> = unit
        .targets
        .iter()
        .map(|t| (t.name.as_str(), t.kind))
        .collect();
    assert_eq!(
        targets,
        [
            ("core", TargetKind::Library),
            ("tool", TargetKind::Executable)
        ]
    );
    let dirs: Vec<(Option<&str>, &str, bool)> = unit
        .include_dirs
        .iter()
        .map(|i| (i.target.as_deref(), i.dir.as_str(), i.system))
        .collect();
    assert_eq!(
        dirs,
        [
            (None, "lib/include", false),
            (None, "lib/gen", false),
            (Some("core"), "lib/pub", false),
            (Some("core"), "lib/src", false),
            (Some("core"), "lib/ext", true),
        ]
    );
    // Outside the CMake directory a build system exists but does not reach the file.
    assert_eq!(p.files["other/x.cpp"].unit, None);
    assert_eq!(p.files["other/x.cpp"].role, FileRole::Unwired);
    assert_eq!(p.files["lib/src/core.cpp"].role, FileRole::Source);
}

#[test]
fn project_source_dir_names_the_nearest_project() {
    let p = project(&[
        ("CMakeLists.txt", "project(top)\n"),
        (
            "sub/CMakeLists.txt",
            "project(inner)\ninclude_directories(${PROJECT_SOURCE_DIR}/i ${CMAKE_SOURCE_DIR}/t ${top_SOURCE_DIR}/u)\n",
        ),
        ("sub/a.cpp", ""),
    ]);
    let sub = p.units.iter().find(|u| u.dir == "sub").unwrap();
    let dirs: Vec<&str> = sub.include_dirs.iter().map(|i| i.dir.as_str()).collect();
    assert_eq!(dirs, ["sub/i", "t", "u"]);
}

#[test]
fn plain_directories_are_units_only_without_any_build_system() {
    let p = project(&[("a/x.c", ""), ("a/y.c", ""), ("b/z.cpp", "")]);
    let kinds: Vec<_> = p.units.iter().map(|u| (u.kind, u.dir.as_str())).collect();
    assert_eq!(
        kinds,
        [(UnitKind::Directory, "a"), (UnitKind::Directory, "b")]
    );
    assert!(p.files.values().all(|f| f.role == FileRole::Source));
    assert_eq!(p.files["a/x.c"].unit, p.files["a/y.c"].unit);
    assert_ne!(p.files["a/x.c"].unit, p.files["b/z.cpp"].unit);
}

#[test]
fn quote_includes_search_own_directory_then_iquote_then_i_then_system() {
    let db = r#"[{"directory": "/repo", "command": "cc -iquote qd -Iid -isystem sd src/m.c", "file": "src/m.c"}]"#;
    // Each header exists in several places; the nearest search step must win.
    let p = project(&[
        ("compile_commands.json", db),
        (
            "src/m.c",
            "#include \"x.h\"\n#include \"y.h\"\n#include \"z.h\"\n#include \"w.h\"\n",
        ),
        ("src/x.h", ""),
        ("qd/x.h", ""),
        ("id/x.h", ""),
        ("sd/x.h", ""),
        ("qd/y.h", ""),
        ("id/y.h", ""),
        ("id/z.h", ""),
        ("sd/z.h", ""),
        ("sd/w.h", ""),
    ]);
    let got = edge_targets(&p, "src/m.c");
    assert_eq!(
        got,
        [
            ("src/x.h".into(), false),
            ("qd/y.h".into(), false),
            ("id/z.h".into(), false),
            ("sd/w.h".into(), false),
        ]
    );
}

#[test]
fn angle_includes_skip_the_own_directory_and_iquote() {
    let db = r#"[{"directory": "/repo", "command": "cc -iquote qd -Iid -isystem sd src/m.c", "file": "src/m.c"}]"#;
    let p = project(&[
        ("compile_commands.json", db),
        (
            "src/m.c",
            "#include <x.h>\n#include <y.h>\n#include <z.h>\n",
        ),
        ("src/x.h", ""),
        ("qd/x.h", ""),
        ("sd/x.h", ""),
        ("qd/y.h", ""),
        ("id/z.h", ""),
        ("sd/z.h", ""),
    ]);
    // x.h: own directory and -iquote are not searched, so -isystem wins (and it is on the
    // search path, so it is not heuristic). y.h: only -iquote has it, so the unique-suffix
    // fallback finds it. z.h: -I before -isystem.
    assert_eq!(
        edge_targets(&p, "src/m.c"),
        [
            ("sd/x.h".into(), false),
            ("qd/y.h".into(), true),
            ("id/z.h".into(), false),
        ]
    );
}

#[test]
fn cmake_include_directories_serve_both_forms_for_files_below_the_unit() {
    let p = project(&[
        (
            "CMakeLists.txt",
            "project(p)\ninclude_directories(include)\ntarget_include_directories(t SYSTEM PUBLIC vendor)\n",
        ),
        ("src/a.cpp", "#include <api/thing.h>\n#include \"vend.h\"\n"),
        ("include/api/thing.h", ""),
        ("vendor/vend.h", ""),
        ("elsewhere/api/thing.h", ""),
    ]);
    assert_eq!(
        edge_targets(&p, "src/a.cpp"),
        [
            ("include/api/thing.h".into(), false),
            ("vendor/vend.h".into(), false),
        ]
    );
}

#[test]
fn the_suffix_fallback_is_flagged_and_needs_a_unique_match() {
    let p = project(&[
        (
            "a/one.c",
            "#include \"gen/cfg.h\"\n#include \"dup.h\"\n#include <deep/only.h>\n",
        ),
        ("pkg/include/gen/cfg.h", ""),
        ("x/dup.h", ""),
        ("y/dup.h", ""),
        ("z/vendor/deep/only.h", ""),
    ]);
    assert_eq!(
        edge_targets(&p, "a/one.c"),
        [
            ("pkg/include/gen/cfg.h".into(), true),
            ("z/vendor/deep/only.h".into(), true),
        ]
    );
    // Two candidates: neither is picked, and a quoted include that should exist is missing.
    assert_eq!(
        unresolved(&p, "a/one.c"),
        [("dup.h".into(), UnresolvedKind::Missing)]
    );
}

#[test]
fn unresolved_includes_are_missing_or_external() {
    let p = project(&[
        (
            "app/main.cpp",
            "#include <vector>\n#include <stdio.h>\n#include <sys/stat.h>\n#include <curl/curl.h>\n#include <app/gone.h>\n#include <lib/dup.h>\n#include \"generated.h\"\n#include \"/abs/x.h\"\n#define H \"h\"\n#include H\n",
        ),
        ("app/other.h", ""),
        ("x/lib/dup.h", ""),
        ("y/lib/dup.h", ""),
    ]);
    let got = unresolved(&p, "app/main.cpp");
    let kind = |s: &str| got.iter().find(|(spec, _)| spec == s).unwrap().1;
    assert_eq!(kind("vector"), UnresolvedKind::External);
    assert_eq!(kind("stdio.h"), UnresolvedKind::External);
    assert_eq!(kind("sys/stat.h"), UnresolvedKind::External);
    assert_eq!(kind("curl/curl.h"), UnresolvedKind::External);
    assert_eq!(kind("/abs/x.h"), UnresolvedKind::External);
    assert_eq!(kind("H"), UnresolvedKind::External);
    // An angle include naming nothing we have is third-party; one whose file exists but is
    // ambiguous is a hole, as is a quoted include nothing satisfies.
    assert_eq!(kind("app/gone.h"), UnresolvedKind::External);
    assert_eq!(kind("lib/dup.h"), UnresolvedKind::Missing);
    assert_eq!(kind("generated.h"), UnresolvedKind::Missing);
    let forms: Vec<_> = p.includes.unresolved.iter().map(|u| u.form).collect();
    assert!(forms.contains(&IncludeForm::Computed));
}

#[test]
fn relative_quote_includes_climb_directories_and_the_graph_ignores_self_edges() {
    let p = project(&[
        (
            "a/b/x.cpp",
            "#include \"../c.h\"\n#include \"x.cpp\"\n#include \"../../outside.h\"\n",
        ),
        ("a/c.h", ""),
    ]);
    assert_eq!(edge_targets(&p, "a/b/x.cpp")[0], ("a/c.h".into(), false));
    assert_eq!(
        p.includes.graph["a/b/x.cpp"].iter().collect::<Vec<_>>(),
        ["a/c.h"]
    );
    assert_eq!(p.includes.edges.len(), 2);
    assert_eq!(unresolved(&p, "a/b/x.cpp").len(), 1);
}

#[test]
fn roles_follow_paths_names_frameworks_and_reachability() {
    let p = project(&[
        ("CMakeLists.txt", "project(p)\n"),
        ("src/a.cpp", "#include \"a.h\"\n"),
        ("src/a.h", ""),
        ("src/a_test.cpp", ""),
        ("src/test_b.cpp", ""),
        ("tests/c.cpp", ""),
        ("src/d.cpp", "#include <gtest/gtest.h>\n"),
        ("src/e.cc", ""),
    ]);
    let role = |f: &str| p.files[f].role;
    assert_eq!(role("src/a.cpp"), FileRole::Source);
    assert_eq!(role("src/a.h"), FileRole::Source);
    assert_eq!(role("src/e.cc"), FileRole::Source);
    for t in [
        "src/a_test.cpp",
        "src/test_b.cpp",
        "tests/c.cpp",
        "src/d.cpp",
    ] {
        assert_eq!(role(t), FileRole::Test, "{t}");
    }
    assert!(p.files["src/d.cpp"].items().all(|i| i.in_test));
}

#[test]
fn a_header_outside_every_unit_is_live_when_a_source_includes_it() {
    let p = project(&[
        ("proj/CMakeLists.txt", "project(p)\n"),
        ("proj/a.cpp", "#include \"../shared/s.h\"\n"),
        ("shared/s.h", "#include \"t.h\"\n"),
        ("shared/t.h", ""),
        ("stray/u.h", ""),
        ("proj/tests/t_user.cpp", "#include \"../../stray/u.h\"\n"),
    ]);
    assert_eq!(p.files["shared/s.h"].role, FileRole::Source);
    assert_eq!(p.files["shared/t.h"].role, FileRole::Source);
    // Reached only through a test file: not live.
    assert_eq!(p.files["stray/u.h"].role, FileRole::Unwired);
}

#[test]
fn only_c_and_cpp_extensions_are_read() {
    let p = project(&[
        ("a.c", ""),
        ("b.h", ""),
        ("c.cc", ""),
        ("d.cpp", ""),
        ("e.cxx", ""),
        ("f.hpp", ""),
        ("g.hh", ""),
        ("h.hxx", ""),
        ("i.ipp", ""),
        ("j.inl", ""),
        ("k.rs", ""),
        ("l.txt", ""),
    ]);
    assert_eq!(p.files.len(), 10);
}

#[test]
fn an_exported_cmake_include_directory_resolves_other_units_includes_heuristically() {
    let p = project(&[
        ("CMakeLists.txt", "project(top)\n"),
        (
            "common/CMakeLists.txt",
            "add_library(common x.cpp)\ntarget_include_directories(common PUBLIC .)\n",
        ),
        ("common/common.h", ""),
        ("backend/common.h", ""),
        ("app/CMakeLists.txt", "add_executable(app main.cpp)\n"),
        (
            "app/main.cpp",
            "#include \"common.h\"\n#include \"backend/common.h\"\n",
        ),
    ]);
    // `common.h` has two suffix matches, but only one lives in a declared include directory.
    assert_eq!(
        edge_targets(&p, "app/main.cpp"),
        [
            ("common/common.h".into(), true),
            ("backend/common.h".into(), true),
        ]
    );
}

#[test]
fn a_directory_part_with_no_headers_here_is_external_not_missing() {
    let p = project(&[
        (
            "src/ov/op/add.cpp",
            "#include <ov/op/add.hpp>\n#include \"sycl/sycl.hpp\"\n#include \"../gen/cfg.h\"\n",
        ),
        ("src/gen/other.h", ""),
    ]);
    let got = unresolved(&p, "src/ov/op/add.cpp");
    assert_eq!(
        got,
        [
            ("ov/op/add.hpp".into(), UnresolvedKind::External),
            ("sycl/sycl.hpp".into(), UnresolvedKind::External),
            ("../gen/cfg.h".into(), UnresolvedKind::Missing),
        ]
    );
}

const BRANCHY: &str = "#if defined(FAST)\nint run(int a) {\n#else\nint run(int a, int b) {\n#endif\n  return 0;\n}\n#ifdef _WIN32\n#include \"win.h\"\n#else\n#include \"posix.h\"\n#endif\n";

fn db(command: &str) -> String {
    format!(r#"[{{"directory": "/repo", "command": "{command}", "file": "/repo/src/a.cpp"}}]"#)
}

#[test]
fn a_d_flag_from_compile_commands_removes_the_other_branch_end_to_end() {
    let with = project(&[
        ("compile_commands.json", &db("c++ -DFAST -c src/a.cpp")),
        ("src/a.cpp", BRANCHY),
    ]);
    let a = &with.files["src/a.cpp"];
    // The `#else` arm is blanked, so the two openings no longer collide.
    assert!(!a.parsed.has_errors);
    let runs: Vec<_> = a.parsed.items.iter().filter(|i| i.name == "run").collect();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].span.start_line, 2);
    // Without the flag nothing is proven: the file is read as before.
    let without = project(&[
        ("compile_commands.json", &db("c++ -c src/a.cpp")),
        ("src/a.cpp", BRANCHY),
    ]);
    assert!(without.files["src/a.cpp"].parsed.has_errors);
}

#[test]
fn the_platform_of_an_entry_removes_includes_that_are_not_compiled() {
    let includes = |p: &CppProject| -> Vec<(String, u32)> {
        p.files["src/a.cpp"]
            .parsed
            .includes
            .iter()
            .map(|i| (i.spec.clone(), i.line))
            .collect()
    };
    let gcc = project(&[
        ("compile_commands.json", &db("/usr/bin/gcc -c src/a.cpp")),
        ("src/a.cpp", BRANCHY),
    ]);
    assert_eq!(includes(&gcc), [("posix.h".to_string(), 11)]);
    let cl = project(&[
        ("compile_commands.json", &db("C:/VS/cl.exe /c src/a.cpp")),
        ("src/a.cpp", BRANCHY),
    ]);
    assert_eq!(includes(&cl), [("win.h".to_string(), 9)]);
}

#[test]
fn files_without_an_entry_only_use_their_own_defines() {
    let p = project(&[
        ("src/a.cpp", "#ifdef _WIN32\nint w;\n#else\nint p;\n#endif\n#define ON 0\n#if ON\nint dead;\n#endif\n"),
        ("src/b.cpp", "#if ON\nint kept;\n#endif\n"),
    ]);
    let a = &p.files["src/a.cpp"].parsed;
    assert_eq!(a.items.iter().filter(|i| i.name == "dead").count(), 0);
    assert_eq!(a.items.iter().filter(|i| i.name == "ON").count(), 1);
    let b = &p.files["src/b.cpp"].parsed;
    assert!(b.items.is_empty() || !b.has_errors);
}

#[test]
fn unbalanced_directives_still_parse_from_the_raw_text() {
    let p = project(&[
        ("compile_commands.json", &db("/usr/bin/gcc -c src/a.cpp")),
        ("src/a.cpp", "#endif\nvoid f() {}\n#if 1\n"),
    ]);
    let a = &p.files["src/a.cpp"].parsed;
    assert!(a.items.iter().any(|i| i.name == "f"));
}

fn walk_sources(root: &Path, dir: &Path, out: &mut Vec<String>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let path = e.path();
        let name = e.file_name().to_string_lossy().to_string();
        if path.is_dir() {
            if name != ".git" && !name.starts_with("build") {
                walk_sources(root, &path, out);
            }
        } else if let Ok(rel) = path.strip_prefix(root) {
            let rel = rel.to_string_lossy().to_string();
            if syntax::Dialect::of(&rel).is_some() {
                out.push(rel);
            }
        }
    }
}

/// Share of C/C++ files with tree-sitter errors, raw text against the conditional pass.
///
/// `BONSAI_CPP_MEASURE_ROOT=<repo> BONSAI_CPP_MEASURE_DB=<repo-relative compile_commands.json>
/// cargo test -p bonsai-arch-lang --release measure_parse_error_share -- --ignored --nocapture`
#[test]
#[ignore = "reads a repository named by BONSAI_CPP_MEASURE_ROOT"]
fn measure_parse_error_share() {
    let Ok(root) = std::env::var("BONSAI_CPP_MEASURE_ROOT") else {
        return;
    };
    let root = Path::new(&root);
    let mut files = Vec::new();
    walk_sources(root, root, &mut files);
    if let Ok(db) = std::env::var("BONSAI_CPP_MEASURE_DB") {
        files.push(db);
    }
    let project = CppProject::load(root, &files);
    let (mut raw_err, mut now_err, mut removed, mut total) = (0, 0, 0, 0);
    let mut compiled = (0, 0, 0);
    for (path, file) in &project.files {
        let Some(dialect) = syntax::Dialect::of(path) else {
            continue;
        };
        let before = syntax::parse(&file.text, dialect).has_errors;
        let after = file.parsed.has_errors;
        total += 1;
        raw_err += usize::from(before);
        now_err += usize::from(after);
        if file.flags.platform.is_some() {
            compiled.0 += 1;
            compiled.1 += usize::from(before);
            compiled.2 += usize::from(after);
        }
        removed += usize::from(
            conditionals::active_text(&file.text, &cond_expr::MacroEnv::new())
                .1
                .lines_removed
                > 0,
        );
    }
    let pct = |n: usize, d: usize| 100.0 * n as f64 / d.max(1) as f64;
    println!(
        "files: {total}  with a compile_commands entry: {}",
        compiled.0
    );
    println!("errors before: {raw_err} ({:.2}%)", pct(raw_err, total));
    println!("errors after:  {now_err} ({:.2}%)", pct(now_err, total));
    println!(
        "entry files: before {} ({:.2}%), after {} ({:.2}%)",
        compiled.1,
        pct(compiled.1, compiled.0),
        compiled.2,
        pct(compiled.2, compiled.0)
    );
    println!("files changed by in-file defines alone: {removed}");
}
