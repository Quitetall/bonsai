//! `[[contract]]` rules: a level's members implement its anchor (`contract-anchor`), never
//! reach for forbidden text (`contract-forbid`), and its sealed seam keeps existing
//! (`contract-seal`, with `abstraction-premature` when the seal has under two implementers).
//!
//! Members are the Rust, Python, TypeScript and C/C++ files under the contract's path.
//! Implementations and type definitions come from syntax items: in Rust `impl Anchor for T`, in
//! Python, TypeScript and C++ a class with `Anchor` among its bases (`extends`/`implements`,
//! `class X : public Anchor`). So `impl CodecExt` no longer counts as `impl Codec`, and a
//! commented-out `trait Codec` no longer keeps a seal. `when_defines` and `forbid` stay plain
//! text matches, as configured.

use crate::registry::{ABSTRACTION_PREMATURE, CONTRACT_ANCHOR, CONTRACT_FORBID, CONTRACT_SEAL};
use bonsai_arch_config::Contract;
use bonsai_arch_core::{Finding, Location};
use bonsai_arch_lang::ItemKind;
use bonsai_arch_model::RepoModel;

/// What the contract rules need from one source file, whatever its language.
struct Source<'a> {
    path: &'a str,
    text: &'a str,
    /// Types (Rust structs and enums, Python classes) defined in the file.
    types: Vec<&'a str>,
    /// (anchor, implementing type) pairs: `impl A for T`, or `class T(A)`.
    implements: Vec<(&'a str, &'a str)>,
    /// Seal candidates defined here: Rust traits/structs/enums/aliases, Python classes.
    defines: Vec<&'a str>,
    /// Defined abstractions that implementations can target: Rust traits, Python classes.
    abstractions: Vec<&'a str>,
}

fn sources(model: &RepoModel) -> Vec<Source<'_>> {
    let mut out = Vec::new();
    for f in model.rust().files.values() {
        let items = &f.parsed.items;
        out.push(Source {
            path: &f.path,
            text: &f.text,
            types: items
                .iter()
                .filter(|i| matches!(i.kind, ItemKind::Struct | ItemKind::Enum))
                .map(|i| i.name.as_str())
                .collect(),
            implements: items
                .iter()
                .filter(|i| i.kind == ItemKind::Impl)
                .filter_map(|i| Some((base_name(i.trait_name.as_deref()?), base_name(&i.name))))
                .collect(),
            defines: items
                .iter()
                .filter(|i| {
                    matches!(
                        i.kind,
                        ItemKind::Trait | ItemKind::Struct | ItemKind::Enum | ItemKind::TypeAlias
                    )
                })
                .map(|i| i.name.as_str())
                .collect(),
            abstractions: items
                .iter()
                .filter(|i| i.kind == ItemKind::Trait)
                .map(|i| i.name.as_str())
                .collect(),
        });
    }
    for f in model.python().files.values() {
        let classes: Vec<_> = f
            .parsed
            .items
            .iter()
            .filter(|i| i.kind == ItemKind::Class)
            .collect();
        out.push(Source {
            path: &f.path,
            text: &f.text,
            types: classes.iter().map(|c| c.name.as_str()).collect(),
            implements: classes
                .iter()
                .flat_map(|c| c.bases.iter().map(move |b| (base_name(b), c.name.as_str())))
                .collect(),
            defines: classes.iter().map(|c| c.name.as_str()).collect(),
            abstractions: classes.iter().map(|c| c.name.as_str()).collect(),
        });
    }
    for f in model.typescript().files.values() {
        let items = &f.parsed.items;
        let classes: Vec<_> = items.iter().filter(|i| i.kind == ItemKind::Class).collect();
        out.push(Source {
            path: &f.path,
            text: &f.text,
            types: classes.iter().map(|c| c.name.as_str()).collect(),
            implements: classes
                .iter()
                .flat_map(|c| c.bases.iter().map(move |b| (base_name(b), c.name.as_str())))
                .collect(),
            defines: items
                .iter()
                .filter(|i| {
                    matches!(
                        i.kind,
                        ItemKind::Class | ItemKind::Trait | ItemKind::TypeAlias
                    )
                })
                .map(|i| i.name.as_str())
                .collect(),
            abstractions: items
                .iter()
                .filter(|i| matches!(i.kind, ItemKind::Class | ItemKind::Trait))
                .map(|i| i.name.as_str())
                .collect(),
        });
    }
    for f in model.cpp().files.values() {
        let items = &f.parsed.items;
        let is_type = |i: &&bonsai_arch_lang::Item| {
            matches!(i.kind, ItemKind::Class | ItemKind::Struct | ItemKind::Union)
        };
        let classes: Vec<_> = items.iter().filter(is_type).collect();
        out.push(Source {
            path: &f.path,
            text: &f.text,
            types: classes.iter().map(|c| c.name.as_str()).collect(),
            implements: classes
                .iter()
                .flat_map(|c| c.bases.iter().map(move |b| (base_name(b), c.name.as_str())))
                .collect(),
            defines: items
                .iter()
                .filter(|i| is_type(i) || matches!(i.kind, ItemKind::Enum | ItemKind::TypeAlias))
                .map(|i| i.name.as_str())
                .collect(),
            abstractions: classes.iter().map(|c| c.name.as_str()).collect(),
        });
    }
    out
}

/// Findings for every contract in the model's configuration.
pub fn evaluate(model: &RepoModel) -> Vec<Finding> {
    if model.config.contracts.is_empty() {
        return Vec::new();
    }
    let all = sources(model);
    let mut out = Vec::new();
    for contract in &model.config.contracts {
        let level = if contract.level.is_empty() {
            contract.path.as_str()
        } else {
            contract.level.as_str()
        };
        let members: Vec<&Source> = all
            .iter()
            .filter(|s| under(s.path, &contract.path))
            .collect();
        for file in &members {
            anchor(contract, level, file, &members, &mut out);
            forbidden(contract, level, file, &mut out);
        }
        sealed(contract, level, &all, &mut out);
    }
    out
}

/// True when `file` is `dir` or lies under it, by whole path components.
fn under(file: &str, dir: &str) -> bool {
    let dir = dir.trim_end_matches('/');
    dir.is_empty() || file == dir || file.starts_with(&format!("{dir}/"))
}

/// The last path segment of a type or trait reference, without generic arguments:
/// `crate::codec::Codec<T>` and `codecs.base.Codec[T]` are both `Codec`.
fn base_name(text: &str) -> &str {
    let no_generics = text.split(['<', '[', '(']).next().unwrap_or(text).trim();
    no_generics
        .rsplit("::")
        .next()
        .and_then(|s| s.rsplit('.').next())
        .unwrap_or(no_generics)
        .trim()
}

fn anchor(c: &Contract, level: &str, file: &Source, members: &[&Source], out: &mut Vec<Finding>) {
    let Some(tr) = &c.must_impl else { return };
    let triggered = c
        .when_defines
        .as_ref()
        .is_none_or(|marker| file.text.contains(marker.as_str()));
    if !triggered || file.implements.iter().any(|(a, _)| a == tr) {
        return;
    }
    // The implementation may live elsewhere under the path, for a type this file defines.
    let elsewhere = members.iter().any(|m| {
        m.implements
            .iter()
            .any(|(a, ty)| a == tr && file.types.contains(ty))
    });
    if elsewhere {
        return;
    }
    let because = c
        .when_defines
        .as_deref()
        .map(|m| format!("defines `{m}` but"))
        .unwrap_or_else(|| "is at this level but".to_string());
    let rel = file.path;
    out.push(
        Finding::new(
            &CONTRACT_ANCHOR,
            format!(
                "{level}: {rel} {because} has no `impl {tr}` — an addition here must fulfill the {tr} contract"
            ),
            Location::file(rel),
        )
        .with_fix(format!(
            "implement `{tr}` for the new type, or move it out of {}",
            c.path
        )),
    );
}

fn forbidden(c: &Contract, level: &str, file: &Source, out: &mut Vec<Finding>) {
    for pat in &c.forbid {
        if let Some(index) = file.text.lines().position(|l| l.contains(pat.as_str())) {
            out.push(
                Finding::new(
                    &CONTRACT_FORBID,
                    format!(
                        "{level}: forbidden `{pat}` under {} — not permitted at this level",
                        c.path
                    ),
                    Location::at(file.path, index as u32 + 1),
                )
                .with_fix("route through the level's abstraction instead of the escape hatch"),
            );
        }
    }
}

fn sealed(c: &Contract, level: &str, all: &[Source], out: &mut Vec<Finding>) {
    let Some(seal) = &c.sealed else { return };
    if !all.iter().any(|s| s.defines.contains(&seal.as_str())) {
        out.push(
            Finding::new(
                &CONTRACT_SEAL,
                format!(
                    "{level}: sealed abstraction `{seal}` was removed or renamed — extend the seam with a new impl, don't replace it"
                ),
                Location::file(c.path.clone()),
            )
            .with_fix(format!(
                "if this is deliberate, update the `sealed = \"{seal}\"` declaration to the new \
                 name (or add an `allow` exemption for the migration); otherwise restore `{seal}` \
                 and add capability as a new impl beneath it"
            )),
        );
        return;
    }
    if all.iter().any(|s| s.abstractions.contains(&seal.as_str())) {
        let impls = all
            .iter()
            .flat_map(|s| &s.implements)
            .filter(|(a, _)| a == seal)
            .count();
        if impls < 2 {
            out.push(
                Finding::new(
                    &ABSTRACTION_PREMATURE,
                    format!(
                        "{level}: sealed trait `{seal}` has {impls} impl(s) — an abstraction earns its seal by having ≥2 real users; this is speculative generality"
                    ),
                    Location::file(c.path.clone()),
                )
                .with_fix("inline the abstraction until a second implementer exists, or unseal it"),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(files: &[(&str, &str)]) -> RepoModel {
        let dir = tempfile::tempdir().unwrap();
        for (path, text) in files {
            let p = dir.path().join(path);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }
        let m = RepoModel::load(dir.path()).unwrap();
        // Parse now, while the files exist; the model then holds every text it needs.
        let _ = m.rust();
        let _ = m.python();
        let _ = m.typescript();
        let _ = m.cpp();
        drop(dir);
        m
    }

    const CONTRACT: &str = "[[contract]]\npath = \"src/core\"\nlevel = \"core\"\nwhen_defines = \"MAGIC\"\nmust_impl = \"Codec\"\nforbid = [\"unsafe \"]\nsealed = \"Codec\"\n";

    fn ids(findings: &[Finding]) -> Vec<&str> {
        findings.iter().map(|f| f.rule.id).collect()
    }

    #[test]
    fn satisfied_contract_is_silent() {
        let m = model(&[
            ("bonsai.toml", CONTRACT),
            (
                "src/core/codec.rs",
                "pub trait Codec {}\npub struct A;\nimpl Codec for A {}\n",
            ),
            (
                "src/core/b.rs",
                "pub const MAGIC: u32 = 1;\npub struct B;\n",
            ),
            ("src/core/b_impl.rs", "impl Codec for B {}\n"),
        ]);
        assert!(evaluate(&m).is_empty(), "{:?}", ids(&evaluate(&m)));
    }

    #[test]
    fn violations() {
        let m = model(&[
            ("bonsai.toml", CONTRACT),
            ("src/core/codec.rs", "pub trait Codec {}\npub struct A;\nimpl Codec for A {}\n"),
            ("src/core/new.rs", "pub const MAGIC: u32 = 1;\npub fn f() { unsafe {} }\npub struct N;\nimpl CodecExt for N {}\n"),
            ("src/corextra/x.rs", "pub fn g() { unsafe {} }\n"),
        ]);
        let f = evaluate(&m);
        assert_eq!(
            ids(&f),
            [
                "contract-anchor",
                "contract-forbid",
                "abstraction-premature"
            ]
        );
        assert_eq!(f[1].location, Location::at("src/core/new.rs", 2));
    }

    #[test]
    fn commented_out_seal_does_not_count() {
        let m = model(&[
            ("bonsai.toml", CONTRACT),
            (
                "src/core/codec.rs",
                "// pub trait Codec {}\npub trait Kodec {}\n",
            ),
        ]);
        assert_eq!(ids(&evaluate(&m)), ["contract-seal"]);
    }

    const PY_CONTRACT: &str = "[[contract]]\npath = \"codecs\"\nwhen_defines = \"MAGIC\"\nmust_impl = \"Codec\"\nforbid = [\"import ctypes\"]\nsealed = \"Codec\"\n";

    #[test]
    fn python_members_are_judged_by_class_bases() {
        let m = model(&[
            ("bonsai.toml", PY_CONTRACT),
            ("codecs/base.py", "class Codec:\n    pass\n"),
            (
                "codecs/a.py",
                "MAGIC = 1\nfrom codecs.base import Codec\nclass A(Codec):\n    pass\n",
            ),
            ("codecs/b.py", "MAGIC = 2\nclass B(base.Codec):\n    pass\n"),
        ]);
        assert!(evaluate(&m).is_empty(), "{:?}", ids(&evaluate(&m)));

        let m = model(&[
            ("bonsai.toml", PY_CONTRACT),
            ("codecs/base.py", "class Kodec:\n    pass\n"),
            (
                "codecs/c.py",
                "MAGIC = 3\nimport ctypes\nclass C(CodecExt):\n    pass\n",
            ),
        ]);
        let f = evaluate(&m);
        assert_eq!(
            ids(&f),
            ["contract-anchor", "contract-forbid", "contract-seal"]
        );
        assert_eq!(f[1].location, Location::at("codecs/c.py", 2));
    }

    #[test]
    fn typescript_members_are_judged_by_extends_and_implements() {
        let contract = "[[contract]]\npath = \"src/codecs\"\nwhen_defines = \"MAGIC\"\nmust_impl = \"Codec\"\nforbid = [\"eval(\"]\nsealed = \"Codec\"\n";
        let m = model(&[
            ("bonsai.toml", contract),
            ("package.json", "{\"name\": \"app\"}"),
            ("src/codecs/codec.ts", "export interface Codec { encode(): void }\n"),
            ("src/codecs/a.ts", "export const MAGIC = 1;\nexport class A implements Codec { encode() {} }\n"),
            ("src/codecs/b.ts", "export const MAGIC = 2;\nexport class B extends Base implements Codec { encode() {} }\n"),
        ]);
        assert!(evaluate(&m).is_empty(), "{:?}", ids(&evaluate(&m)));
        let m = model(&[
            ("bonsai.toml", contract),
            ("package.json", "{\"name\": \"app\"}"),
            ("src/codecs/codec.ts", "export interface Kodec {}\n"),
            (
                "src/codecs/c.ts",
                "export const MAGIC = 3;\neval(\"1\");\nexport class C {}\n",
            ),
        ]);
        assert_eq!(
            ids(&evaluate(&m)),
            ["contract-anchor", "contract-forbid", "contract-seal"]
        );
    }

    #[test]
    fn cpp_members_are_judged_by_base_classes() {
        let contract = "[[contract]]\npath = \"src/codecs\"\nwhen_defines = \"MAGIC\"\nmust_impl = \"Codec\"\nforbid = [\"goto \"]\nsealed = \"Codec\"\n";
        let m = model(&[
            ("bonsai.toml", contract),
            ("CMakeLists.txt", "project(app)\n"),
            (
                "src/codecs/codec.hpp",
                "class Codec { public: virtual void encode() = 0; };\n",
            ),
            (
                "src/codecs/a.hpp",
                "#define MAGIC 1\nclass A : public Codec { void encode() override {} };\n",
            ),
            (
                "src/codecs/b.hpp",
                "#define MAGIC 2\nclass B : public Base, private ns::Codec<int> {};\n",
            ),
        ]);
        assert!(evaluate(&m).is_empty(), "{:?}", ids(&evaluate(&m)));
        let m = model(&[
            ("bonsai.toml", contract),
            ("CMakeLists.txt", "project(app)\n"),
            ("src/codecs/codec.hpp", "class Kodec {};\n"),
            (
                "src/codecs/c.c",
                "#define MAGIC 3\nint f(void) { goto end; end: return 0; }\n",
            ),
            ("src/codecs/d.cpp", "class D : public CodecExt {};\n"),
        ]);
        let f = evaluate(&m);
        assert_eq!(
            ids(&f),
            ["contract-anchor", "contract-forbid", "contract-seal"],
            "{f:?}"
        );
        assert_eq!(f[1].location, Location::at("src/codecs/c.c", 2));
    }
}
