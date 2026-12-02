//! Survey of the Python adapter on a real checkout. Skipped unless `BONSAI_COMPAT_LAMQUANT`
//! names the repository root; prints what it finds (run with `--nocapture`).

use bonsai_arch_lang::python::modules::UnresolvedKind;
use bonsai_arch_lang::python::PythonProject;
use bonsai_arch_lang::walk;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Instant;

#[test]
fn survey_lamquant_python() {
    let Some(root) = std::env::var_os("BONSAI_COMPAT_LAMQUANT").map(PathBuf::from) else {
        eprintln!("BONSAI_COMPAT_LAMQUANT not set: skipping");
        return;
    };
    let skip: Vec<String> = [
        "target",
        ".venv",
        "node_modules",
        "__pycache__",
        "site-packages",
    ]
    .map(String::from)
    .into();
    let listing = walk::files(&root, &skip);
    let start = Instant::now();
    let p = PythonProject::load(&root, &listing);
    let elapsed = start.elapsed();

    println!("python files: {}", p.files.len());
    for proj in &p.projects {
        println!(
            "project {:<28} root={:<45} import_roots={:?} native={:?}",
            proj.name, proj.root, proj.import_roots, proj.native_modules
        );
    }
    let mut roles = BTreeMap::new();
    for f in p.files.values() {
        *roles.entry(format!("{:?}", f.role)).or_insert(0) += 1;
    }
    println!("roles: {roles:?}");
    let count = |k: UnresolvedKind| p.imports.unresolved.iter().filter(|u| u.kind == k).count();
    println!(
        "imports: resolved={} missing={} external={} beyond-top-level={}",
        p.imports.edges.len(),
        count(UnresolvedKind::Missing),
        count(UnresolvedKind::External),
        count(UnresolvedKind::BeyondTopLevel)
    );
    let errors: Vec<&str> = p
        .files
        .values()
        .filter(|f| f.parsed.has_errors)
        .map(|f| f.path.as_str())
        .collect();
    println!("parse errors: {} {errors:?}", errors.len());
    println!("load time: {elapsed:?}");

    for kind in [UnresolvedKind::Missing, UnresolvedKind::BeyondTopLevel] {
        let mut by_spec: BTreeMap<(&str, bool), (usize, &str)> = BTreeMap::new();
        for u in p.imports.unresolved.iter().filter(|u| u.kind == kind) {
            let e = by_spec
                .entry((u.spec.as_str(), u.guarded))
                .or_insert((0, &u.file));
            e.0 += 1;
        }
        let mut top: Vec<_> = by_spec.into_iter().collect();
        top.sort_by_key(|(_, (n, _))| std::cmp::Reverse(*n));
        println!("-- top {kind:?} (spec, guarded): count, example importer");
        for ((spec, guarded), (n, file)) in top.into_iter().take(40) {
            println!("{n:>4}  {spec:<50} guarded={guarded:<5} {file}");
        }
    }
    assert!(!p.files.is_empty());
}
