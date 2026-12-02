//! `[[contract]]` rules: a level's members implement its anchor trait (`contract-anchor`),
//! never reach for forbidden text (`contract-forbid`), and its sealed seam keeps existing
//! (`contract-seal`, with `abstraction-premature` when the seal has under two implementers).
//!
//! Trait implementations and type definitions come from syntax items, so `impl CodecExt`
//! no longer counts as `impl Codec`, and a commented-out `trait Codec` no longer keeps a seal.
//! `when_defines` and `forbid` stay plain text matches, as configured.

use crate::registry::{ABSTRACTION_PREMATURE, CONTRACT_ANCHOR, CONTRACT_FORBID, CONTRACT_SEAL};
use bonsai_arch_config::Contract;
use bonsai_arch_core::{Finding, Location};
use bonsai_arch_lang::rust::RustFile;
use bonsai_arch_lang::{Item, ItemKind};
use bonsai_arch_model::RepoModel;

/// Findings for every contract in the model's configuration.
pub fn evaluate(model: &RepoModel) -> Vec<Finding> {
    let mut out = Vec::new();
    for contract in &model.config.contracts {
        let level = if contract.level.is_empty() {
            contract.path.as_str()
        } else {
            contract.level.as_str()
        };
        let members: Vec<&RustFile> = model
            .rust()
            .files
            .values()
            .filter(|f| under(&f.path, &contract.path))
            .collect();
        for file in &members {
            anchor(contract, level, file, &members, &mut out);
            forbidden(contract, level, file, &mut out);
        }
        sealed(contract, level, model, &mut out);
    }
    out
}

/// True when `file` is `dir` or lies under it, by whole path components.
fn under(file: &str, dir: &str) -> bool {
    let dir = dir.trim_end_matches('/');
    dir.is_empty() || file == dir || file.starts_with(&format!("{dir}/"))
}

/// The last path segment of a type or trait reference, without generic arguments:
/// `crate::codec::Codec<T>` is `Codec`.
fn base_name(text: &str) -> &str {
    let no_generics = text.split('<').next().unwrap_or(text).trim();
    no_generics
        .rsplit("::")
        .next()
        .unwrap_or(no_generics)
        .trim()
}

fn impls_of<'a>(file: &'a RustFile, trait_name: &'a str) -> impl Iterator<Item = &'a Item> + 'a {
    file.parsed.items.iter().filter(move |i| {
        i.kind == ItemKind::Impl && i.trait_name.as_deref().map(base_name) == Some(trait_name)
    })
}

fn anchor(
    c: &Contract,
    level: &str,
    file: &RustFile,
    members: &[&RustFile],
    out: &mut Vec<Finding>,
) {
    let Some(tr) = &c.must_impl else { return };
    let triggered = c
        .when_defines
        .as_ref()
        .is_none_or(|marker| file.text.contains(marker.as_str()));
    if !triggered || impls_of(file, tr).next().is_some() {
        return;
    }
    // The implementation may live elsewhere under the path, for a type this file defines.
    let types: Vec<&str> = file
        .parsed
        .items
        .iter()
        .filter(|i| matches!(i.kind, ItemKind::Struct | ItemKind::Enum))
        .map(|i| i.name.as_str())
        .collect();
    let elsewhere = members
        .iter()
        .any(|m| impls_of(m, tr).any(|i| types.contains(&base_name(&i.name))));
    if elsewhere {
        return;
    }
    let because = c
        .when_defines
        .as_deref()
        .map(|m| format!("defines `{m}` but"))
        .unwrap_or_else(|| "is at this level but".to_string());
    let rel = &file.path;
    out.push(
        Finding::new(
            &CONTRACT_ANCHOR,
            format!(
                "{level}: {rel} {because} has no `impl {tr}` — an addition here must fulfill the {tr} contract"
            ),
            Location::file(rel.clone()),
        )
        .with_fix(format!(
            "implement `{tr}` for the new type, or move it out of {}",
            c.path
        )),
    );
}

fn forbidden(c: &Contract, level: &str, file: &RustFile, out: &mut Vec<Finding>) {
    for pat in &c.forbid {
        let hit = file.text.lines().position(|l| l.contains(pat.as_str()));
        if let Some(index) = hit {
            out.push(
                Finding::new(
                    &CONTRACT_FORBID,
                    format!(
                        "{level}: forbidden `{pat}` under {} — not permitted at this level",
                        c.path
                    ),
                    Location::at(file.path.clone(), index as u32 + 1),
                )
                .with_fix("route through the level's abstraction instead of the escape hatch"),
            );
        }
    }
}

fn sealed(c: &Contract, level: &str, model: &RepoModel, out: &mut Vec<Finding>) {
    let Some(seal) = &c.sealed else { return };
    let defined = |kinds: &[ItemKind]| {
        model.rust().files.values().any(|f| {
            f.parsed
                .items
                .iter()
                .any(|i| kinds.contains(&i.kind) && i.name == *seal)
        })
    };
    let type_kinds = [
        ItemKind::Trait,
        ItemKind::Struct,
        ItemKind::Enum,
        ItemKind::TypeAlias,
    ];
    if !defined(&type_kinds) {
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
    if defined(&[ItemKind::Trait]) {
        let impls: usize = model
            .rust()
            .files
            .values()
            .map(|f| impls_of(f, seal).count())
            .sum();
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
}
