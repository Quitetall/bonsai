//! Survey of the TypeScript adapter on a real checkout. Skipped unless `BONSAI_COMPAT_TS_REPO`
//! names the repository root; prints what it finds (run with `--nocapture`).

use bonsai_arch_lang::typescript::modules::UnresolvedKind;
use bonsai_arch_lang::typescript::TypeScriptProject;
use bonsai_arch_lang::walk;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Instant;

#[test]
fn survey_typescript_repo() {
    let Some(root) = std::env::var_os("BONSAI_COMPAT_TS_REPO").map(PathBuf::from) else {
        eprintln!("BONSAI_COMPAT_TS_REPO not set: skipping");
        return;
    };
    let skip: Vec<String> = ["node_modules", "dist", "build", ".next", "target"]
        .map(String::from)
        .into();
    let listing = walk::files(&root, &skip);
    let start = Instant::now();
    let p = TypeScriptProject::load(&root, &listing);
    let elapsed = start.elapsed();

    let count_ext = |exts: &[&str]| {
        p.files
            .keys()
            .filter(|f| exts.iter().any(|e| f.ends_with(e)))
            .count()
    };
    println!(
        "files: .ts={} .tsx={} .js={} (.mts/.cts/.mjs/.cjs/.jsx={}) total={}",
        count_ext(&[".ts"]) - count_ext(&[".d.ts"]),
        count_ext(&[".tsx"]),
        count_ext(&[".js"]),
        count_ext(&[".mts", ".cts", ".mjs", ".cjs", ".jsx"]),
        p.files.len()
    );
    println!("tsconfigs: {}", p.configs.len());
    for w in &p.workspaces {
        println!("workspace {} globs={:?}", w.manifest, w.globs);
    }
    for pkg in &p.packages {
        let entries: Vec<String> = pkg
            .entries
            .iter()
            .map(|e| format!("{}[{}]->{}", e.subpath, e.conditions.join("/"), e.target))
            .collect();
        println!(
            "package {:<28} root={:<26} tsconfig={:?} entries={:?} entry_files={:?}",
            pkg.name, pkg.root, pkg.tsconfig, entries, pkg.entry_files
        );
    }
    let mut roles = BTreeMap::new();
    for f in p.files.values() {
        *roles.entry(format!("{:?}", f.role)).or_insert(0) += 1;
    }
    println!("roles: {roles:?}");
    let count = |k: UnresolvedKind| p.imports.unresolved.iter().filter(|u| u.kind == k).count();
    println!(
        "imports: resolved={} missing={} external={}",
        p.imports.edges.len(),
        count(UnresolvedKind::Missing),
        count(UnresolvedKind::External)
    );
    let errors: Vec<&str> = p
        .files
        .values()
        .filter(|f| f.parsed.has_errors)
        .map(|f| f.path.as_str())
        .collect();
    println!("parse errors: {} {errors:?}", errors.len());
    let items: usize = p.files.values().map(|f| f.parsed.items.len()).sum();
    println!("items: {items}");
    println!("load time: {elapsed:?}");

    for kind in [UnresolvedKind::Missing, UnresolvedKind::External] {
        let mut by_spec: BTreeMap<&str, (usize, &str, u32)> = BTreeMap::new();
        for u in p.imports.unresolved.iter().filter(|u| u.kind == kind) {
            let e = by_spec
                .entry(u.spec.as_str())
                .or_insert((0, &u.file, u.line));
            e.0 += 1;
        }
        let mut top: Vec<_> = by_spec.into_iter().collect();
        top.sort_by_key(|(_, (n, _, _))| std::cmp::Reverse(*n));
        println!("-- top {kind:?}: count, spec, example importer");
        for (spec, (n, file, line)) in top.into_iter().take(40) {
            println!("{n:>4}  {spec:<50} {file}:{line}");
        }
    }
    assert!(!p.files.is_empty());
}
