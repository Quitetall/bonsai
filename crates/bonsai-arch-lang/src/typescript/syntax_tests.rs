//! Item extraction: kinds, visibility, docs, decorators, bases, test files.

use super::syntax::{parse, Dialect, ParsedFile};
use crate::item::{DocState, Item, ItemKind, Visibility};

fn ts(text: &str) -> ParsedFile {
    parse(text, Dialect::TypeScript, false)
}

fn find<'a>(items: &'a [Item], name: &str) -> &'a Item {
    items
        .iter()
        .find(|i| i.name == name)
        .unwrap_or_else(|| panic!("no item {name}"))
}

fn named(p: &ParsedFile) -> Vec<(ItemKind, &str)> {
    p.items
        .iter()
        .filter(|i| i.kind != ItemKind::Use)
        .map(|i| (i.kind, i.name.as_str()))
        .collect()
}

#[test]
fn every_declaration_kind_is_an_item() {
    let p = ts("function f() {}\nexport const g = () => 1;\nconst h = function () {};\nclass C {}\ninterface I {}\ntype T = string;\nenum E { A }\nconst K = 1;\nlet v = 2;\nvar w = 3;\nconst { d1, d2 } = obj;\nnamespace N { export const inner = 1; }\ndeclare module 'm' { export function z(): void; }\n");
    assert_eq!(
        named(&p),
        [
            (ItemKind::Function, "f"),
            (ItemKind::Function, "g"),
            (ItemKind::Function, "h"),
            (ItemKind::Class, "C"),
            (ItemKind::Trait, "I"),
            (ItemKind::TypeAlias, "T"),
            (ItemKind::Enum, "E"),
            (ItemKind::Const, "K"),
            (ItemKind::Static, "v"),
            (ItemKind::Static, "w"),
            (ItemKind::Module, "N"),
            (ItemKind::Const, "inner"),
            (ItemKind::Module, "m"),
            (ItemKind::Function, "z"),
        ]
    );
    assert_eq!(find(&p.items, "inner").inline_modules, ["N"]);
    assert_eq!(find(&p.items, "g").body.map(|b| b.lines()), Some(1));
}

#[test]
fn visibility_follows_exports() {
    let p = ts("export function a() {}\nfunction b() {}\nfunction c() {}\nconst d = 1;\nexport { c, d as renamed };\nexport default function main() {}\nexport default class {}\nfunction later() {}\nexport default later;\nexport * from './x';\nexport { y } from './y';\nimport z from './z';\n");
    let vis = |n: &str| find(&p.items, n).visibility;
    assert_eq!(vis("a"), Visibility::Public);
    assert_eq!(vis("b"), Visibility::Private);
    assert_eq!(vis("c"), Visibility::Public);
    assert_eq!(vis("d"), Visibility::Public);
    assert_eq!(vis("main"), Visibility::Public);
    assert_eq!(vis("default"), Visibility::Public);
    assert_eq!(vis("later"), Visibility::Public);
    let uses: Vec<(&str, Visibility)> = p
        .items
        .iter()
        .filter(|i| i.kind == ItemKind::Use)
        .map(|i| (i.name.as_str(), i.visibility))
        .collect();
    assert_eq!(
        uses,
        [
            ("./x", Visibility::Public),
            ("./y", Visibility::Public),
            ("./z", Visibility::Private)
        ]
    );
}

#[test]
fn commonjs_exports_make_names_public() {
    let p = parse(
        "function a() {}\nfunction b() {}\nfunction c() {}\nmodule.exports = { a, other: b };\nexports.c = c;\n",
        Dialect::Tsx,
        false,
    );
    for n in ["a", "b", "c"] {
        assert_eq!(find(&p.items, n).visibility, Visibility::Public, "{n}");
    }
}

#[test]
fn class_members_honour_modifiers() {
    let p = ts("export class C { m() {} private p() {} protected q() {} public r() {} #s() {} static t = () => 1; field = 1; constructor() {} get g() { return 1; } abstract u(): void; }\nclass Hidden { v() {} }\nexport interface I { m(): void; prop: number }\n");
    let member = |n: &str| find(&p.items, n);
    assert_eq!(member("m").kind, ItemKind::Method);
    assert_eq!(member("m").inline_modules, ["C"]);
    assert_eq!(member("m").visibility, Visibility::Public);
    for n in ["p", "q", "#s"] {
        assert_eq!(member(n).visibility, Visibility::Restricted, "{n}");
    }
    assert_eq!(member("r").visibility, Visibility::Public);
    assert_eq!(member("t").kind, ItemKind::Method);
    assert_eq!(member("g").kind, ItemKind::Method);
    assert_eq!(member("u").kind, ItemKind::Method);
    assert!(p
        .items
        .iter()
        .all(|i| i.name != "field" && i.name != "constructor"));
    assert_eq!(member("v").visibility, Visibility::Private);
    let i_method = p
        .items
        .iter()
        .find(|i| i.kind == ItemKind::TraitMethod)
        .unwrap();
    assert_eq!(
        (i_method.name.as_str(), i_method.visibility),
        ("m", Visibility::Public)
    );
}

#[test]
fn bases_cover_extends_and_implements() {
    let p = ts("export class A<T> extends B<T> implements I, ns.J {}\nclass P {}\ninterface X extends Y, Z<number> {}\n");
    assert_eq!(find(&p.items, "A").bases, ["B", "I", "ns.J"]);
    assert!(find(&p.items, "P").bases.is_empty());
    assert_eq!(find(&p.items, "X").bases, ["Y", "Z<number>"]);
}

#[test]
fn jsdoc_attaches_to_the_declaration_below() {
    let p = ts("/** a */\nexport function a() {}\n\n/** b */\n// eslint-disable-next-line\nfunction b() {}\n\n/** detached */\n\nfunction c() {}\n// plain\nfunction d() {}\n/* block */\nfunction e() {}\n/** k */\nexport const k = 1;\n/**\n * class doc\n */\n@Component({})\nexport class Z {\n  /** m */\n  @Input() m() {}\n  n() {}\n}\n");
    let doc = |n: &str| find(&p.items, n).doc;
    assert_eq!(doc("a"), DocState::Outer);
    assert_eq!(doc("b"), DocState::Outer);
    assert_eq!(doc("c"), DocState::Missing);
    assert_eq!(doc("d"), DocState::Missing);
    assert_eq!(doc("e"), DocState::Missing);
    assert_eq!(doc("k"), DocState::Outer);
    assert_eq!(doc("Z"), DocState::Outer);
    assert_eq!(doc("m"), DocState::Outer);
    assert_eq!(doc("n"), DocState::Missing);
}

#[test]
fn decorators_become_attrs() {
    let p = ts("@Injectable()\nexport class S { @Input() x = 1; @HostListener('click') on() {} }\n@Plain class Q {}\n");
    assert_eq!(find(&p.items, "S").attrs, ["@Injectable()"]);
    assert_eq!(find(&p.items, "on").attrs, ["@HostListener('click')"]);
    assert_eq!(find(&p.items, "Q").attrs, ["@Plain"]);
}

#[test]
fn overloads_collapse_to_one_function() {
    let p = ts("/** doc */\nexport function o(a: string): void;\nexport function o(a: number): void;\nexport function o(a: any) {}\ndeclare function d(): void;\n");
    let os: Vec<&Item> = p.items.iter().filter(|i| i.name == "o").collect();
    assert_eq!(os.len(), 1);
    assert_eq!(os[0].doc, DocState::Outer);
    assert!(os[0].body.is_some());
    assert_eq!(find(&p.items, "d").kind, ItemKind::Function);
}

#[test]
fn test_blocks_are_not_items_and_test_files_mark_everything() {
    let src = "describe('x', () => {\n  function helper() {}\n  it('y', () => { const z = 1; });\n});\ntest('t', () => {});\nexport function real() {}\n";
    let p = ts(src);
    assert_eq!(named(&p), [(ItemKind::Function, "real")]);
    assert!(!find(&p.items, "real").in_test);
    let t = parse(src, Dialect::TypeScript, true);
    assert!(t.items.iter().all(|i| i.in_test));
}

#[test]
fn file_level_docs() {
    assert!(ts("/** @fileoverview hi */\nexport const a = 1;\n").inner_doc);
    assert!(ts("/**\n * About this file.\n */\n\nexport const a = 1;\n").inner_doc);
    assert!(!ts("/** a */\nexport const a = 1;\n").inner_doc);
    assert!(!ts("// note\nexport const a = 1;\n").inner_doc);
}
