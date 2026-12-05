//! `bonsai index --generate` for Python and TypeScript against the real indexers.
//!
//! Needs network (or installed scip-python / scip-typescript) and Node, so it is `#[ignore]`:
//! run it with `cargo test -p bonsai-arch --test index_generate -- --ignored`.

use std::process::Command;

fn write(root: &std::path::Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

#[test]
#[ignore = "runs scip-python and scip-typescript through npx: needs Node and network"]
fn generates_python_and_typescript_indexes_that_measure_their_packages() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    write(
        root,
        "py/pyproject.toml",
        "[project]\nname = \"tinypy\"\nversion = \"0.1.0\"\n",
    );
    write(
        root,
        "py/tinypy/__init__.py",
        "from .core import greet\n\n__all__ = [\"greet\"]\n",
    );
    write(
        root,
        "py/tinypy/core.py",
        "def greet(name: str) -> str:\n    return helper(name)\n\n\ndef helper(name: str) -> str:\n    return \"hi \" + name\n",
    );
    write(
        root,
        "web/package.json",
        "{\"name\":\"tinyweb\",\"version\":\"1.0.0\",\"main\":\"src/index.ts\"}\n",
    );
    write(
        root,
        "web/tsconfig.json",
        "{\"compilerOptions\":{\"target\":\"es2020\",\"module\":\"commonjs\",\"strict\":true},\"include\":[\"src\"]}\n",
    );
    write(
        root,
        "web/src/index.ts",
        "import { double } from \"./util\";\nexport const four = double(2);\n",
    );
    write(
        root,
        "web/src/util.ts",
        "export function double(n: number): number {\n  return n * 2;\n}\n",
    );

    let bonsai = env!("CARGO_BIN_EXE_bonsai");
    let out = Command::new(bonsai)
        .args([
            "index",
            "--generate",
            "--lang",
            "python,typescript",
            "--root",
        ])
        .arg(root)
        .output()
        .expect("run bonsai");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "stdout:\n{stdout}\nstderr:\n{stderr}");
    assert!(
        stdout.contains("wrote 2 of 2 index(es)"),
        "{stdout}\n{stderr}"
    );
    let indexes = root.join(".bonsai/indexes");
    assert!(indexes.join("python-py.scip").is_file());
    assert!(indexes.join("typescript-web.scip").is_file());

    // Their documents are loaded, and both packages count as measured.
    let model = bonsai_arch_model::RepoModel::load(root).expect("load model");
    let coverage = bonsai_arch_model::coverage::coverage(&model);
    let unmeasured: Vec<_> = coverage.unindexed().map(|p| &p.name).collect();
    assert!(unmeasured.is_empty(), "unmeasured: {unmeasured:?}");
    assert_eq!(coverage.measured(), 2, "{coverage:?}");
}
