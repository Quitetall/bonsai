//! TypeScript and JavaScript moves: every specifier form follows the file, the program still
//! type-checks (tsc) or runs (node) afterwards, a hidden reference rolls back to an identical
//! tree, and each precondition refuses.
//!
//! The tsc tests need `tsc` on PATH (or `BONSAI_TEST_TSC` naming it); the node tests need
//! `node`. Without the tool they print SKIPPED and pass, unless `BONSAI_REQUIRE_TS_TOOLS=1`.

mod common;

use bonsai_arch_refactor::{apply, prepare, EditSource, LspMode, Precondition, RefactorError};
use common::{options, options_verifying, Repo};
use std::process::Command;
use std::time::Duration;

fn required() -> bool {
    std::env::var("BONSAI_REQUIRE_TS_TOOLS").is_ok_and(|v| v == "1")
}

/// Whether `program --version` runs; a missing tool is a skip unless tools are required.
fn have(program: &str) -> bool {
    let ok = Command::new(program)
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success());
    if !ok {
        assert!(
            !required(),
            "BONSAI_REQUIRE_TS_TOOLS=1 but `{program}` is not installed"
        );
        eprintln!("SKIPPED: `{program}` is not installed");
    }
    ok
}

fn refused(e: RefactorError) -> Precondition {
    match e {
        RefactorError::Precondition(p) => p,
        other => panic!("expected a precondition, got: {other}"),
    }
}

/// A TypeScript package with every specifier form naming `src/util/shape.ts`.
fn ts_files() -> Vec<(&'static str, &'static str)> {
    vec![
        (
            "package.json",
            "{ \"name\": \"app\", \"version\": \"0.1.0\", \"type\": \"module\" }\n",
        ),
        (
            "tsconfig.json",
            r#"{
  // comments are allowed
  "compilerOptions": {
    "strict": true,
    "module": "ESNext",
    "moduleResolution": "bundler",
    "target": "ES2022",
    "noEmit": true,
    "allowImportingTsExtensions": true,
    "baseUrl": ".",
    "paths": { "@/*": ["src/*"] },
  },
  "include": ["src"],
}
"#,
        ),
        (
            "src/core/base.ts",
            "export const base = (): number => 2;\nexport type Unit = 'm';\n",
        ),
        (
            "src/util/shape.ts",
            "import { base } from '../core/base';\nimport type { Unit } from \"../core/base.js\";\n\nexport const area = (n: number): number => n * base();\nexport type Shape = { unit: Unit };\n",
        ),
        (
            "src/main.ts",
            r#"import { area } from './util/shape';
import type { Shape } from "./util/shape.js";
import './util/shape';
import * as aliased from '@/util/shape';
export { area as area2 } from './util/shape';
export * from './util/shape.ts';

declare const require: (p: string) => unknown;
declare const jest: { mock(p: string): void };

export async function run(): Promise<number> {
  const dyn = await import('./util/shape.js');
  const req = require('./util/shape') as typeof import('./util/shape');
  jest.mock('./util/shape');
  const s: Shape = { unit: 'm' };
  return area(1) + dyn.area(2) + aliased.area(3) + req.area(0) + (s.unit === 'm' ? 0 : 1);
}
"#,
        ),
        (
            "src/refs.ts",
            "/// <reference path=\"./util/shape.ts\" />\nexport const r = 1;\n",
        ),
    ]
}

fn tsc_program() -> Option<String> {
    let program = std::env::var("BONSAI_TEST_TSC").unwrap_or_else(|_| "tsc".to_string());
    have(&program).then_some(program)
}

fn tsc_passes(repo: &Repo, tsc: &str) {
    let out = Command::new(tsc)
        .args(["--noEmit", "-p", "tsconfig.json"])
        .current_dir(repo.root())
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "tsc: {}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn every_specifier_form_follows_the_move_and_tsc_passes() {
    let Some(tsc) = tsc_program() else { return };
    let repo = Repo::new(&ts_files());
    tsc_passes(&repo, &tsc);
    let mut o = options();
    if tsc != "tsc" {
        o.verify = Some(format!("{tsc} --noEmit -p tsconfig.json"));
    }
    let report = apply(
        repo.root(),
        "src/util/shape.ts",
        "src/geo/flat/shape.ts",
        &o,
        true,
    )
    .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(report.edit.source, EditSource::Syntax);
    let verified_by = report.applied.unwrap().verified_by;
    assert!(verified_by.contains("--noEmit"), "{verified_by}");
    assert!(!repo.exists("src/util/shape.ts"));
    let main = repo.read("src/main.ts");
    for expected in [
        "import { area } from './geo/flat/shape';\n",
        "import type { Shape } from \"./geo/flat/shape.js\";\n",
        "import './geo/flat/shape';\n",
        "import * as aliased from '@/geo/flat/shape';\n",
        "export { area as area2 } from './geo/flat/shape';\n",
        "export * from './geo/flat/shape.ts';\n",
        "await import('./geo/flat/shape.js')",
        "require('./geo/flat/shape') as typeof import('./geo/flat/shape')",
        "jest.mock('./geo/flat/shape')",
    ] {
        assert!(main.contains(expected), "missing {expected:?} in:\n{main}");
    }
    assert!(!main.contains("util/shape"), "{main}");
    assert!(repo
        .read("src/refs.ts")
        .starts_with("/// <reference path=\"./geo/flat/shape.ts\" />\n"));
    let moved = repo.read("src/geo/flat/shape.ts");
    assert!(
        moved.starts_with(
            "import { base } from '../../core/base';\nimport type { Unit } from \"../../core/base.js\";\n"
        ),
        "{moved}"
    );
    tsc_passes(&repo, &tsc);
}

/// A JavaScript package run by node, with no tsconfig.
fn js_files(hidden: bool) -> Vec<(&'static str, &'static str)> {
    let main = if hidden {
        "import { greet } from './lib/greet.mjs';\nconst name = 'greet.mjs';\nconst hidden = await import('./lib/' + name);\nconsole.log(greet(), hidden.greet());\n"
    } else {
        "import { greet } from './lib/greet.mjs';\nimport './lib/greet.mjs';\nexport { greet as g2 } from './lib/greet.mjs';\nimport legacy from './legacy.cjs';\nconst dyn = await import('./lib/greet.mjs');\nconst url = import.meta.resolve('./lib/greet.mjs');\nconsole.log(greet(), dyn.greet(), legacy(), url.endsWith('greet.mjs'));\n"
    };
    vec![
        (
            "package.json",
            "{ \"name\": \"web\", \"version\": \"0.1.0\", \"type\": \"module\" }\n",
        ),
        ("src/lib/name.mjs", "export const name = 'bob';\n"),
        (
            "src/lib/greet.mjs",
            "import { name } from './name.mjs';\n\nexport const greet = () => 'hi ' + name;\n",
        ),
        (
            "src/legacy.cjs",
            "const path = require('node:path');\nmodule.exports = () => path.basename(require.resolve('./lib/greet.mjs'));\n",
        ),
        ("src/main.mjs", main),
    ]
}

fn run_node(repo: &Repo) -> Result<String, String> {
    let out = Command::new("node")
        .arg("src/main.mjs")
        .current_dir(repo.root())
        .output()
        .unwrap();
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).into_owned())
    }
}

#[test]
fn a_javascript_move_keeps_the_program_running() {
    if !have("node") {
        return;
    }
    let repo = Repo::new(&js_files(false));
    let before = run_node(&repo).unwrap();
    let report = apply(
        repo.root(),
        "src/lib/greet.mjs",
        "src/text/greet.mjs",
        &options(),
        true,
    )
    .unwrap_or_else(|e| panic!("{e}"));
    let verified_by = report.applied.unwrap().verified_by;
    assert!(verified_by.starts_with("node --check"), "{verified_by}");
    assert_eq!(
        run_node(&repo).unwrap(),
        before,
        "the program behaves the same"
    );
    let main = repo.read("src/main.mjs");
    assert_eq!(main.matches("'./text/greet.mjs'").count(), 5, "{main}");
    assert!(repo
        .read("src/legacy.cjs")
        .contains("require.resolve('./text/greet.mjs')"));
    assert!(repo
        .read("src/text/greet.mjs")
        .starts_with("import { name } from '../lib/name.mjs';"));
}

#[test]
fn a_hidden_reference_fails_verify_and_the_tree_is_restored() {
    if !have("node") {
        return;
    }
    let repo = Repo::new(&js_files(true));
    run_node(&repo).unwrap();
    let before = repo.hashes();
    let status = repo.status();
    let e = apply(
        repo.root(),
        "src/lib/greet.mjs",
        "src/text/greet.mjs",
        &options_verifying("node src/main.mjs"),
        true,
    )
    .unwrap_err();
    assert!(matches!(e, RefactorError::VerifyFailed { .. }), "{e}");
    assert_eq!(repo.hashes(), before, "every byte is back");
    assert_eq!(repo.status(), status);
    assert!(!repo.exists("src/text"), "the created directory is gone");
    run_node(&repo).unwrap();
}

/// A package for the refusals: no tool runs, every check is a precondition.
fn refusal_files() -> Vec<(&'static str, &'static str)> {
    let mut files = ts_files();
    files.extend([
        (
            "package.json",
            "{ \"name\": \"app\", \"type\": \"module\", \"exports\": \"./src/entry.ts\" }\n",
        ),
        ("src/entry.ts", "export const e = 1;\n"),
        ("src/core/index.ts", "export * from './base';\n"),
        ("src/geo/thing/index.ts", "export const t = 1;\n"),
        (
            "src/uses_thing.ts",
            "import { t } from './geo/thing';\nexport const u = t;\n",
        ),
        (
            "src/self.ts",
            "import { area } from 'app/util/shape';\nexport const s = area;\n",
        ),
        ("src/strings.ts", "export const p = './util/other';\n"),
        ("src/util/other.ts", "export const o = 1;\n"),
        ("src/util/other.test.ts", "import { o } from './other';\n"),
        (
            "other/package.json",
            "{ \"name\": \"other\", \"type\": \"module\" }\n",
        ),
        (
            "other/src/peer.ts",
            "import { v } from '../../src/util/peer';\nexport const w = v;\n",
        ),
        ("src/util/peer.ts", "export const v = 1;\n"),
    ]);
    files
}

#[test]
fn typescript_preconditions_refuse_and_touch_nothing() {
    let repo = Repo::new(&refusal_files());
    let before = repo.hashes();
    let refuse =
        |from: &str, to: &str| refused(apply(repo.root(), from, to, &options(), true).unwrap_err());
    let p = refuse("src/util/shape.ts", "src/geo/shape.js");
    assert!(matches!(p, Precondition::ExtensionChange { .. }), "{p}");
    let p = refuse("src/util/shape.ts", "src/core/base.ts");
    assert!(matches!(p, Precondition::DestinationExists(_)), "{p}");
    let p = refuse("src/core/index.ts", "src/geo/core.ts");
    assert!(matches!(p, Precondition::UnsupportedModule(_)), "{p}");
    let p = refuse("src/core/base.ts", "src/geo/index.ts");
    assert!(matches!(p, Precondition::DestinationIndex(_)), "{p}");
    let p = refuse("src/entry.ts", "src/geo/entry.ts");
    assert!(matches!(p, Precondition::EntryPoint { .. }), "{p}");
    let p = refuse("src/core/base.ts", "other/src/base.ts");
    assert!(matches!(p, Precondition::CrossPackage { .. }), "{p}");
    let p = refuse("src/core/base.ts", "src/geo/base.test.ts");
    assert!(matches!(p, Precondition::RoleChange { .. }), "{p}");
    let p = refuse("src/core/base.ts", "src/__tests__/base.ts");
    assert!(matches!(p, Precondition::RoleChange { .. }), "{p}");
    let p = refuse("src/util/other.test.ts", "src/geo/other.test.ts");
    assert!(matches!(p, Precondition::RoleChange { .. }), "{p}");
    let p = refuse("src/core/base.ts", "dist/base.ts");
    assert!(matches!(p, Precondition::OutsideSourceRoots(_)), "{p}");
    // A package self-reference names the file by the package's name: refused, not left broken.
    let p = refuse("src/util/shape.ts", "src/geo/shape.ts");
    assert!(
        matches!(&p, Precondition::UnrewritableReference { at, .. }
            if at.file == "src/self.ts" && at.spec == "app/util/shape"),
        "{p}"
    );
    // A string outside any import that names the file.
    let p = refuse("src/util/other.ts", "src/geo/other.ts");
    assert!(
        matches!(&p, Precondition::UnrewritableReference { at, .. } if at.file == "src/strings.ts"),
        "{p}"
    );
    // An importer in another package: a move edits only its own package.
    let p = refuse("src/util/peer.ts", "src/geo/peer.ts");
    assert!(
        matches!(&p, Precondition::UnrewritableReference { at, why }
            if at.file == "other/src/peer.ts" && why.contains("outside package")),
        "{p}"
    );
    // The destination would capture `./geo/thing`, which names `geo/thing/index.ts` now.
    let p = refuse("src/core/base.ts", "src/geo/thing.ts");
    assert!(
        matches!(&p, Precondition::ResolutionChange { at, .. } if at.file == "src/uses_thing.ts"),
        "{p}"
    );
    assert_eq!(repo.hashes(), before);
    assert_eq!(repo.status(), "");
}

#[test]
fn an_exact_paths_alias_is_refused() {
    let mut files = ts_files();
    files.push((
        "tsconfig.json",
        "{ \"compilerOptions\": { \"baseUrl\": \".\", \"paths\": { \"shape\": [\"src/util/shape.ts\"] } } }\n",
    ));
    files.push((
        "src/alias.ts",
        "import { area } from 'shape';\nexport const a = area;\n",
    ));
    let repo = Repo::new(&files);
    let p = refused(
        apply(
            repo.root(),
            "src/util/shape.ts",
            "src/geo/shape.ts",
            &options(),
            true,
        )
        .unwrap_err(),
    );
    assert!(
        matches!(&p, Precondition::UnrewritableReference { at, .. } if at.spec == "shape"),
        "{p}"
    );
}

#[test]
fn without_a_verifier_the_move_is_refused() {
    // TypeScript with no tsconfig: `node --check` cannot read it, so nothing can verify.
    let repo = Repo::new(&[
        ("package.json", "{ \"name\": \"bare\" }\n"),
        ("src/a.ts", "export const a = 1;\n"),
        (
            "src/b.ts",
            "import { a } from './a';\nexport const b = a;\n",
        ),
    ]);
    let before = repo.hashes();
    let p = refused(apply(repo.root(), "src/a.ts", "src/c/a.ts", &options(), true).unwrap_err());
    assert!(matches!(p, Precondition::NoVerifier(_)), "{p}");
    assert_eq!(repo.hashes(), before);
    assert_eq!(repo.status(), "");
    // A configured verify command replaces the default and the move goes through.
    let report = apply(
        repo.root(),
        "src/a.ts",
        "src/c/a.ts",
        &options_verifying("true"),
        true,
    )
    .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(report.applied.unwrap().verified_by, "true");
    assert!(repo.read("src/b.ts").contains("from './c/a'"));
}

#[test]
fn a_dirty_tree_is_refused() {
    let repo = Repo::new(&ts_files());
    repo.write("src/scratch.ts", "export {};\n");
    let p = refused(
        apply(
            repo.root(),
            "src/util/shape.ts",
            "src/geo/shape.ts",
            &options(),
            true,
        )
        .unwrap_err(),
    );
    assert!(matches!(p, Precondition::DirtyTree(_)), "{p}");
}

#[test]
fn a_dry_run_shows_the_edits_and_writes_nothing() {
    let repo = Repo::new(&ts_files());
    let before = repo.hashes();
    let report = prepare(
        repo.root(),
        "src/util/shape.ts",
        "src/geo/shape.ts",
        &options(),
        true,
    )
    .unwrap_or_else(|e| panic!("{e}"));
    assert!(
        report
            .diff
            .contains("+ import { area } from './geo/shape';"),
        "{}",
        report.diff
    );
    let tm = report.plan.typescript.as_ref().unwrap();
    assert_eq!(tm.tsconfig.as_deref(), Some("tsconfig.json"));
    assert_eq!(tm.non_import_refs, 2, "jest.mock and /// <reference>");
    assert_eq!(repo.hashes(), before);
}

#[test]
fn typescript_language_server_answers_a_move() {
    let required = std::env::var("BONSAI_REQUIRE_LSP").is_ok_and(|v| v == "1");
    let installed = Command::new("typescript-language-server")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success());
    if !installed {
        assert!(
            !required,
            "BONSAI_REQUIRE_LSP=1 but typescript-language-server is not installed"
        );
        eprintln!("SKIPPED: typescript-language-server is not installed");
        return;
    }
    // Only import statements: a reference outside imports sends the move to the rewriter.
    let repo = Repo::new(&[
        (
            "package.json",
            "{ \"name\": \"app\", \"version\": \"0.1.0\", \"type\": \"module\" }\n",
        ),
        (
            "tsconfig.json",
            "{ \"compilerOptions\": { \"strict\": true, \"module\": \"ESNext\", \"moduleResolution\": \"bundler\", \"noEmit\": true }, \"include\": [\"src\"] }\n",
        ),
        ("src/core/base.ts", "export const base = (): number => 2;\n"),
        (
            "src/util/shape.ts",
            "import { base } from '../core/base';\nexport const area = (n: number): number => n * base();\n",
        ),
        (
            "src/main.ts",
            "import { area } from './util/shape';\nexport const run = (): number => area(1);\n",
        ),
    ]);
    let mut o = options_verifying("true");
    o.lsp = if required {
        LspMode::Require
    } else {
        LspMode::Auto
    };
    o.lsp_ready_timeout = Duration::from_secs(60);
    let report = apply(
        repo.root(),
        "src/util/shape.ts",
        "src/geo/flat/shape.ts",
        &o,
        true,
    )
    .unwrap_or_else(|e| panic!("{e}"));
    assert!(
        matches!(report.edit.source, EditSource::Lsp(_)),
        "{:?} {:?}",
        report.edit.source,
        report.notes
    );
    let main = repo.read("src/main.ts");
    assert!(main.contains("'./geo/flat/shape'"), "{main}");
    let moved = repo.read("src/geo/flat/shape.ts");
    assert!(moved.contains("'../../core/base'"), "{moved}");

    // References outside imports (`jest.mock`, `/// <reference>`) cannot be checked in the
    // server's answer, so the rewriter makes the edit even when the server is required.
    let repo = Repo::new(&ts_files());
    let report = prepare(
        repo.root(),
        "src/util/shape.ts",
        "src/geo/shape.ts",
        &o,
        true,
    )
    .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(report.edit.source, EditSource::Syntax, "{:?}", report.notes);
    assert!(
        report
            .notes
            .iter()
            .any(|n| n.contains("outside import statements")),
        "{:?}",
        report.notes
    );
}

/// `src/runs.mjs` is used by two files of `src/cli/` and uses them: it belongs there.
fn crowded_js() -> Vec<(&'static str, &'static str)> {
    vec![
        (
            "package.json",
            "{ \"name\": \"agree\", \"type\": \"module\", \"exports\": \"./src/main.mjs\" }\n",
        ),
        (
            "src/main.mjs",
            "import { fa } from './cli/index.mjs';\nconsole.log(fa());\n",
        ),
        (
            "src/runs.mjs",
            "import { fa } from './cli/a.mjs';\nimport { fb } from './cli/b.mjs';\n\nexport const r = () => fa() + fb();\n",
        ),
        ("src/cli/a.mjs", "export const fa = () => 1;\n"),
        (
            "src/cli/b.mjs",
            "import { fa } from './a.mjs';\nexport const fb = () => fa() + 1;\nexport const useR = async () => (await import('../runs.mjs')).r();\n",
        ),
        ("src/cli/index.mjs", "export * from './a.mjs';\n"),
    ]
}

#[test]
fn place_and_tidy_cover_scripts() {
    use bonsai_arch_model::RepoModel;
    use bonsai_arch_refactor::place::{movable, place};
    use bonsai_arch_refactor::tidy::{tidy, tidy_write};
    use bonsai_arch_refactor::{MoveOp, PlanOptions};

    let repo = Repo::new(&crowded_js());
    let model = RepoModel::load(repo.root()).unwrap();
    let files = movable(&model);
    assert!(files.contains(&"src/runs.mjs".to_string()), "{files:?}");
    assert!(
        !files
            .iter()
            .any(|f| f.ends_with("index.mjs") || f == "src/main.mjs"),
        "index files and entry points are skeleton: {files:?}"
    );
    let report = tidy(&model, &PlanOptions::default());
    assert!(report.sources.contains(&"typescript-imports"));
    assert_eq!(report.proposals.len(), 1, "{report:?}");
    assert_eq!(
        report.proposals[0].op,
        MoveOp {
            from: "src/runs.mjs".into(),
            to: "src/cli/runs.mjs".into()
        }
    );
    let placed = place(&model, "src/runs.mjs", &PlanOptions::default()).unwrap();
    assert_eq!(placed.advice.proposal.as_deref(), Some("src/cli"));
    if !have("node") {
        return;
    }
    let o = options();
    let done = tidy_write(repo.root(), &PlanOptions::default(), &mut |op| {
        apply(repo.root(), &op.from, &op.to, &o, false).map(|_| ())
    })
    .unwrap_or_else(|(_, e)| panic!("{e}"));
    assert_eq!(done.len(), 1);
    assert!(repo.exists("src/cli/runs.mjs") && !repo.exists("src/runs.mjs"));
    assert!(repo.read("src/cli/b.mjs").contains("import('./runs.mjs')"));
    assert!(repo
        .read("src/cli/runs.mjs")
        .starts_with("import { fa } from './a.mjs';\nimport { fb } from './b.mjs';\n"));
}
