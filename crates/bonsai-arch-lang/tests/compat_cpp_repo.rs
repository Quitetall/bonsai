//! Survey of the C/C++ adapter on a real checkout. Skipped unless `BONSAI_COMPAT_CPP_REPO`
//! names the repository root; prints what it finds (run with `--nocapture`).

use bonsai_arch_lang::cpp::includes::UnresolvedKind;
use bonsai_arch_lang::cpp::units::UnitKind;
use bonsai_arch_lang::cpp::CppProject;
use bonsai_arch_lang::walk;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Instant;

#[test]
fn survey_cpp_repo() {
    let Some(root) = std::env::var_os("BONSAI_COMPAT_CPP_REPO").map(PathBuf::from) else {
        eprintln!("BONSAI_COMPAT_CPP_REPO not set: skipping");
        return;
    };
    let skip: Vec<String> = ["target", "node_modules"].map(String::from).into();
    let listing = walk::files(&root, &skip);
    let start = Instant::now();
    let p = CppProject::load(&root, &listing);
    let elapsed = start.elapsed();

    let mut exts = BTreeMap::new();
    for f in p.files.keys() {
        let ext = f.rsplit_once('.').map_or("", |(_, e)| e);
        *exts.entry(ext).or_insert(0usize) += 1;
    }
    println!("files: {} by extension {exts:?}", p.files.len());
    let mut kinds = BTreeMap::new();
    for u in &p.units {
        *kinds.entry(format!("{:?}", u.kind)).or_insert(0usize) += 1;
    }
    println!("build units: {} {kinds:?}", p.units.len());
    for u in p
        .units
        .iter()
        .filter(|u| u.kind != UnitKind::Directory)
        .take(12)
    {
        println!(
            "unit {:?} dir={:?} name={} targets={} include_dirs={} compiled={}",
            u.kind,
            u.dir,
            u.name,
            u.targets.len(),
            u.include_dirs.len(),
            u.files.len()
        );
    }
    let mut roles = BTreeMap::new();
    for f in p.files.values() {
        *roles.entry(format!("{:?}", f.role)).or_insert(0usize) += 1;
    }
    println!("roles: {roles:?}");
    let inc = &p.includes;
    let heuristic = inc.edges.iter().filter(|e| e.heuristic).count();
    let count = |k: UnresolvedKind| inc.unresolved.iter().filter(|u| u.kind == k).count();
    println!(
        "includes: resolved={} (by search path={}, heuristic={heuristic}) missing={} external={}",
        inc.edges.len(),
        inc.edges.len() - heuristic,
        count(UnresolvedKind::Missing),
        count(UnresolvedKind::External)
    );
    let errors: Vec<&str> = p
        .files
        .values()
        .filter(|f| f.parsed.has_errors)
        .map(|f| f.path.as_str())
        .collect();
    println!(
        "parse errors: {} of {} files {:?}",
        errors.len(),
        p.files.len(),
        &errors[..errors.len().min(15)]
    );
    let items: usize = p.files.values().map(|f| f.parsed.items.len()).sum();
    let in_error_files: usize = p
        .files
        .values()
        .filter(|f| f.parsed.has_errors)
        .map(|f| f.parsed.items.len())
        .sum();
    println!("items: {items} (in files with parse errors: {in_error_files})");
    println!("load time: {elapsed:?}");

    for kind in [UnresolvedKind::Missing, UnresolvedKind::External] {
        let mut by_spec: BTreeMap<&str, (usize, &str, u32)> = BTreeMap::new();
        for u in inc.unresolved.iter().filter(|u| u.kind == kind) {
            let e = by_spec
                .entry(u.spec.as_str())
                .or_insert((0, &u.file, u.line));
            e.0 += 1;
        }
        let mut top: Vec<_> = by_spec.into_iter().collect();
        top.sort_by_key(|(_, (n, _, _))| std::cmp::Reverse(*n));
        println!("-- top {kind:?}: count, spec, example includer");
        for (spec, (n, file, line)) in top.into_iter().take(30) {
            println!("{n:>4}  {spec:<50} {file}:{line}");
        }
    }
    assert!(!p.files.is_empty());
}
