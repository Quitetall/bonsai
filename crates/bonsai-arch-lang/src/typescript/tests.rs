//! Adapter-level tests: packages, tsconfig, import forms and resolution, roles.

use super::imports::ImportForm;
use super::modules::UnresolvedKind;
use super::tsconfig::strip_jsonc;
use super::*;
use crate::item::FileRole;

fn project(files: &[(&str, &str)]) -> TypeScriptProject {
    let list: Vec<String> = files.iter().map(|(p, _)| p.to_string()).collect();
    let map: BTreeMap<String, String> = files
        .iter()
        .map(|(p, t)| (p.to_string(), t.to_string()))
        .collect();
    TypeScriptProject::load_with(&list, &|p| map.get(p).cloned())
}

fn edges(p: &TypeScriptProject, from: &str) -> Vec<String> {
    p.imports
        .edges
        .iter()
        .filter(|e| e.from == from)
        .map(|e| e.to.clone())
        .collect()
}

fn unresolved(p: &TypeScriptProject, from: &str) -> Vec<(String, UnresolvedKind)> {
    p.imports
        .unresolved
        .iter()
        .filter(|u| u.file == from)
        .map(|u| (u.spec.clone(), u.kind))
        .collect()
}

#[test]
fn jsonc_comments_and_trailing_commas_are_stripped() {
    let text = "\u{feff}{\n // line\n \"a\": \"x // not a comment\", /* block */\n \"b\": [1, 2,],\n \"c\": {\"d\": \"e\\\"/*\",},\n}";
    let v: serde_json::Value = serde_json::from_str(&strip_jsonc(text)).unwrap();
    assert_eq!(v["a"], "x // not a comment");
    assert_eq!(v["b"], serde_json::json!([1, 2]));
    assert_eq!(v["c"]["d"], "e\"/*");
}

#[test]
fn packages_record_entries_in_every_exports_form() {
    let p = project(&[
        (
            "package.json",
            r#"{"name":"root","workspaces":["packages/*"]}"#,
        ),
        (
            "packages/a/package.json",
            r#"{"name":"@x/a","main":"./dist/index.js","types":"dist/index.d.ts","module":"./dist/index.mjs",
                "exports":{".":{"types":"./dist/index.d.ts","import":"./dist/index.mjs","require":"./dist/index.cjs"},
                           "./feature":"./dist/feature.js","./utils/*":["./dist/utils/*.js"]}}"#,
        ),
        (
            "packages/b/package.json",
            r#"{"name":"b","exports":"./src/main.ts"}"#,
        ),
        ("packages/c/package.json", r#"{"version":"1.0.0"}"#),
        (
            "pnpm-workspace.yaml",
            "packages:\n  - 'apps/*'\n  - \"libs/*\" # c\nother: 1\n  - nope\n",
        ),
    ]);
    assert_eq!(p.packages.len(), 3, "unnamed package.json is not a package");
    let a = p.packages.iter().find(|p| p.name == "@x/a").unwrap();
    assert_eq!(a.root, "packages/a");
    let entry = |sub: &str, cond: &str| {
        a.entries
            .iter()
            .any(|e| e.subpath == sub && e.conditions.join("/") == cond)
    };
    assert!(entry(".", "main") && entry(".", "module") && entry(".", "types"));
    assert!(entry(".", "types") && entry(".", "import") && entry(".", "require"));
    assert!(entry("./feature", "") && entry("./utils/*", ""));
    let targets: Vec<&str> = a.entries.iter().map(|e| e.target.as_str()).collect();
    assert!(targets.contains(&"packages/a/dist/feature.js"));
    let b = p.packages.iter().find(|p| p.name == "b").unwrap();
    assert_eq!(b.entries[0].target, "packages/b/src/main.ts");
    let globs: Vec<_> = p.workspaces.iter().map(|w| w.globs.clone()).collect();
    assert!(globs.contains(&vec!["packages/*".to_string()]));
    assert!(globs.contains(&vec!["apps/*".to_string(), "libs/*".to_string()]));
}

#[test]
fn tsconfig_extends_chain_paths_and_base_url() {
    let p = project(&[
        ("package.json", r#"{"name":"app"}"#),
        (
            "tsconfig.base.json",
            "{\n // shared\n \"compilerOptions\": {\"baseUrl\": \"./src\", \"paths\": {\"@lib/*\": [\"lib/*\"],}, \"outDir\": \"dist\"},\n}",
        ),
        (
            "configs/mid.json",
            r#"{"extends":"../tsconfig.base","compilerOptions":{"rootDir":"../src"}}"#,
        ),
        (
            "tsconfig.json",
            r#"{"extends":["./tsconfig.base.json","./configs/mid.json"]}"#,
        ),
        (
            "src/app/tsconfig.json",
            r#"{"extends":"../../tsconfig.json","compilerOptions":{"paths":{"~/*":["./app/*"]}}}"#,
        ),
        ("src/lib/util.ts", "export const u = 1;"),
        ("src/app/page.ts", "import '@lib/util';\nimport '@lib/zzz';\nimport 'lib/util';\nimport '~/page2';\nimport '~/page3';"),
        ("src/app/page3.ts", ""),
        ("src/page.ts", "import '@lib/util';\nimport '~/page3';"),
    ]);
    let cfg = &p.configs["tsconfig.json"];
    assert_eq!(cfg.extends, ["tsconfig.base.json", "configs/mid.json"]);
    assert_eq!(cfg.base_url.as_deref(), Some("src"));
    assert_eq!(cfg.root_dir.as_deref(), Some("src"));
    assert_eq!(cfg.out_dir.as_deref(), Some("dist"));
    assert_eq!(cfg.paths[0].targets, ["src/lib/*"]);
    // The nearest config of `src/app/` replaces `paths` (as TypeScript does) and keeps the
    // inherited baseUrl, which anchors `~/*` at `src/app/*`.
    assert_eq!(
        p.configs["src/app/tsconfig.json"].paths[0].targets,
        ["src/app/*"]
    );
    assert_eq!(
        edges(&p, "src/app/page.ts"),
        ["src/lib/util.ts", "src/app/page3.ts"]
    );
    assert_eq!(
        unresolved(&p, "src/app/page.ts"),
        [
            ("@lib/util".to_string(), UnresolvedKind::External),
            ("@lib/zzz".to_string(), UnresolvedKind::External),
            ("~/page2".to_string(), UnresolvedKind::Missing),
        ]
    );
    // From `src/page.ts` the root config applies: `@lib/*` resolves, `~/*` is just a name.
    assert_eq!(edges(&p, "src/page.ts"), ["src/lib/util.ts"]);
    assert_eq!(
        unresolved(&p, "src/page.ts"),
        [("~/page3".to_string(), UnresolvedKind::External)]
    );
}

#[test]
fn paths_without_base_url_anchor_at_the_defining_config() {
    let p = project(&[
        ("tsconfig.json", r#"{"extends":"./cfg/base.json"}"#),
        (
            "cfg/base.json",
            r##"{"compilerOptions":{"paths":{"#a":["./a.ts"]}}}"##,
        ),
        ("cfg/a.ts", ""),
        ("main.ts", "import '#a';"),
    ]);
    assert_eq!(edges(&p, "main.ts"), ["cfg/a.ts"]);
}

#[test]
fn relative_resolution_probes_extensions_and_rewrites_js() {
    let p = project(&[
        ("a.ts", "import './b.js'; import './c'; import './dir'; import './d/'; import './e.js'; import './f.mjs'; import './g.json'; import './h.ts'; import './x.svg?raw'; import '.'; import './nope';"),
        ("b.ts", ""),
        ("c.tsx", ""),
        ("dir/index.ts", ""),
        ("d/index.js", ""),
        ("e.js", ""),
        ("f.mts", ""),
        ("g.json", "{}"),
        ("h.ts", ""),
        ("x.svg", ""),
        ("index.d.ts", ""),
    ]);
    assert_eq!(
        edges(&p, "a.ts"),
        [
            "b.ts",
            "c.tsx",
            "dir/index.ts",
            "d/index.js",
            "e.js",
            "f.mts",
            "g.json",
            "h.ts",
            "x.svg",
            "index.d.ts"
        ]
    );
    assert_eq!(
        unresolved(&p, "a.ts"),
        [("./nope".to_string(), UnresolvedKind::Missing)]
    );
}

#[test]
fn import_forms_and_type_only() {
    let p = project(&[
        (
            "a.ts",
            "import x from './t';\nimport type { T } from './t';\nimport { type A } from './t';\nimport { type B, c } from './t';\nexport * from './t';\nexport type { T } from './t';\nconst m = import('./t');\nconst r = require('./t');\nimport q = require('./t');\ntype Z = typeof import('./t');\nimport(`./${x}`);\nimport(v);\nimport 'fs';\n",
        ),
        ("t.ts", ""),
    ]);
    let got: Vec<(u32, ImportForm, bool)> = p
        .imports
        .edges
        .iter()
        .map(|e| (e.line, e.form, e.type_only))
        .collect();
    assert_eq!(
        got,
        [
            (1, ImportForm::Import, false),
            (2, ImportForm::Import, true),
            (3, ImportForm::Import, true),
            (4, ImportForm::Import, false),
            (5, ImportForm::ReExport, false),
            (6, ImportForm::ReExport, true),
            (7, ImportForm::Dynamic, false),
            (8, ImportForm::Require, false),
            (9, ImportForm::Require, false),
            (10, ImportForm::Dynamic, true),
        ]
    );
    assert_eq!(
        unresolved(&p, "a.ts"),
        [("fs".to_string(), UnresolvedKind::External)]
    );
}

#[test]
fn workspace_packages_resolve_through_exports_main_and_src() {
    let p = project(&[
        ("package.json", r#"{"name":"root"}"#),
        ("tsconfig.base.json", r#"{"compilerOptions":{"outDir":"dist"}}"#),
        (
            "packages/core/package.json",
            r#"{"name":"@x/core","exports":{".":{"types":"./dist/index.d.ts","default":"./dist/index.js"},"./util":"./dist/util.js","./f/*":"./dist/f/*.js"}}"#,
        ),
        ("packages/core/tsconfig.json", r#"{"extends":"../../tsconfig.base.json","compilerOptions":{"rootDir":"src"}}"#),
        ("packages/core/src/index.ts", ""),
        ("packages/core/src/util.ts", ""),
        ("packages/core/src/f/one.ts", ""),
        ("packages/main/package.json", r#"{"name":"main-pkg","main":"lib/entry.js"}"#),
        ("packages/main/lib/entry.ts", ""),
        ("packages/main/src/deep/thing.ts", ""),
        ("packages/bare/package.json", r#"{"name":"bare"}"#),
        ("packages/bare/src/index.ts", ""),
        (
            "apps/web/src/a.ts",
            "import '@x/core'; import '@x/core/util'; import '@x/core/f/one'; import 'main-pkg'; import 'main-pkg/deep/thing'; import 'bare'; import '@x/core/nope'; import 'react'; import '@x/other'; import 'node:fs';",
        ),
    ]);
    assert_eq!(
        edges(&p, "apps/web/src/a.ts"),
        [
            "packages/core/src/index.ts",
            "packages/core/src/util.ts",
            "packages/core/src/f/one.ts",
            "packages/main/lib/entry.ts",
            "packages/main/src/deep/thing.ts",
            "packages/bare/src/index.ts",
        ]
    );
    assert_eq!(
        unresolved(&p, "apps/web/src/a.ts"),
        [
            ("@x/core/nope".to_string(), UnresolvedKind::Missing),
            ("react".to_string(), UnresolvedKind::External),
            ("@x/other".to_string(), UnresolvedKind::External),
            ("node:fs".to_string(), UnresolvedKind::External),
        ]
    );
    let core = p.packages.iter().find(|p| p.name == "@x/core").unwrap();
    assert_eq!(
        core.tsconfig.as_deref(),
        Some("packages/core/tsconfig.json")
    );
    assert!(core
        .entry_files
        .contains(&"packages/core/src/index.ts".to_string()));
}

#[test]
fn subpath_imports_use_the_package_imports_map() {
    let p = project(&[
        (
            "package.json",
            r##"{"name":"p","imports":{"#internal/*":"./src/internal/*.js"}}"##,
        ),
        ("src/internal/x.ts", ""),
        ("src/a.ts", "import '#internal/x'; import '#missing';"),
    ]);
    assert_eq!(edges(&p, "src/a.ts"), ["src/internal/x.ts"]);
    assert_eq!(
        unresolved(&p, "src/a.ts"),
        [("#missing".to_string(), UnresolvedKind::Missing)]
    );
}

#[test]
fn roles_follow_names_packages_and_reachability() {
    let p = project(&[
        ("vite.config.ts", ""),
        (".eslintrc.cjs", ""),
        ("src/a.test.ts", ""),
        ("src/b.spec.tsx", ""),
        ("src/__tests__/c.ts", ""),
        ("test/d.js", ""),
        ("tests/e.js", ""),
        ("src/other.ts", ""),
        ("loose/types.d.ts", ""),
        (
            "packages/p/package.json",
            r#"{"name":"p","main":"index.js"}"#,
        ),
        ("packages/p/index.js", "require('../../outside/used');"),
        ("packages/p/eslint.config.mjs", ""),
        ("packages/p/src/deep/vite.config.ts", ""),
        ("outside/used.js", "import './test/skip';"),
        ("outside/test/skip.js", ""),
        ("outside/dead.js", ""),
        ("node_modules/x/index.js", ""),
        ("dist/out.js", ""),
        ("build/out.js", ""),
        (".next/out.js", ""),
    ]);
    let role = |f: &str| p.files[f].role;
    assert_eq!(role("vite.config.ts"), FileRole::Build);
    assert_eq!(role(".eslintrc.cjs"), FileRole::Build);
    assert_eq!(role("packages/p/eslint.config.mjs"), FileRole::Build);
    assert_eq!(role("packages/p/src/deep/vite.config.ts"), FileRole::Source);
    for t in [
        "src/a.test.ts",
        "src/b.spec.tsx",
        "src/__tests__/c.ts",
        "test/d.js",
        "tests/e.js",
    ] {
        assert_eq!(role(t), FileRole::Test, "{t}");
    }
    assert_eq!(role("src/other.ts"), FileRole::Unwired);
    assert_eq!(role("loose/types.d.ts"), FileRole::Source);
    assert_eq!(role("packages/p/index.js"), FileRole::Source);
    assert_eq!(role("outside/used.js"), FileRole::Source);
    assert_eq!(role("outside/test/skip.js"), FileRole::Test);
    assert_eq!(role("outside/dead.js"), FileRole::Unwired);
    for skipped in [
        "node_modules/x/index.js",
        "dist/out.js",
        "build/out.js",
        ".next/out.js",
    ] {
        assert!(!p.files.contains_key(skipped), "{skipped}");
    }
}

#[test]
fn a_root_package_makes_everything_under_it_source() {
    let p = project(&[
        ("package.json", r#"{"name":"root"}"#),
        ("src/index.ts", ""),
        ("shared/helper.ts", ""),
    ]);
    assert_eq!(p.files["shared/helper.ts"].role, FileRole::Source);
    assert_eq!(p.files["src/index.ts"].package, Some(0));
}

#[test]
fn syntax_errors_are_flagged_and_items_best_effort() {
    let p = project(&[(
        "a.ts",
        "export function ok() {}\nexport const = ;\nfunction (( {{",
    )]);
    let f = &p.files["a.ts"];
    assert!(f.parsed.has_errors);
    assert!(f.items().any(|i| i.name == "ok"));
    assert!(
        !project(&[("b.ts", "export const fine = 1;")]).files["b.ts"]
            .parsed
            .has_errors
    );
}

#[test]
fn export_type_star_is_recovered_from_the_error_node() {
    let p = project(&[
        (
            "a.ts",
            "export type * from './t';\nexport type * as ns from './t';\nexport * from './t';\n",
        ),
        ("t.ts", ""),
    ]);
    let got: Vec<(u32, ImportForm, bool)> = p
        .imports
        .edges
        .iter()
        .map(|e| (e.line, e.form, e.type_only))
        .collect();
    assert_eq!(
        got,
        [
            (1, ImportForm::ReExport, true),
            (2, ImportForm::ReExport, true),
            (3, ImportForm::ReExport, false)
        ]
    );
    assert!(
        p.files["a.ts"].parsed.has_errors,
        "the grammar limit is not hidden"
    );
}

#[test]
fn jsx_in_plain_js_files_parses_without_errors() {
    let p = project(&[(
        "a.js",
        "import React from 'react';\nexport const A = () => <div className=\"x\">{1}</div>;\n",
    )]);
    assert!(!p.files["a.js"].parsed.has_errors);
    assert_eq!(p.files["a.js"].parsed.imports.len(), 1);
}

#[test]
fn a_cyclic_extends_chain_terminates() {
    let p = project(&[
        (
            "tsconfig.json",
            r#"{"extends":"./b.json","compilerOptions":{"baseUrl":"."}}"#,
        ),
        ("b.json", r#"{"extends":"./tsconfig.json"}"#),
        ("a.ts", ""),
    ]);
    assert_eq!(p.configs["tsconfig.json"].base_url.as_deref(), Some(""));
}
