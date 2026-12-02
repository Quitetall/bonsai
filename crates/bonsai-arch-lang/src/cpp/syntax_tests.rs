//! Item extraction: kinds, visibility, docs, bases, preprocessor handling, errors.

use super::includes::IncludeForm;
use super::syntax::{parse, Dialect, ParsedFile};
use crate::item::{DocState, Item, ItemKind, Visibility};

fn cpp(text: &str) -> ParsedFile {
    parse(text, Dialect::Cpp)
}

fn find<'a>(items: &'a [Item], name: &str) -> &'a Item {
    items
        .iter()
        .find(|i| i.name == name)
        .unwrap_or_else(|| panic!("no item {name}: {:?}", names(items)))
}

fn names(items: &[Item]) -> Vec<(ItemKind, &str)> {
    items
        .iter()
        .filter(|i| i.kind != ItemKind::Use)
        .map(|i| (i.kind, i.name.as_str()))
        .collect()
}

#[test]
fn every_declaration_kind_is_an_item() {
    let p = cpp("namespace ns { int f() { return 1; } }\nclass C {};\nstruct S {};\nunion U { int a; };\nenum E { A };\nenum class EC { B };\ntypedef int myint;\nusing alias = long;\n#define MAX 3\n#define SQ(x) ((x)*(x))\nvoid proto(int);\nint x = 3;\n");
    assert_eq!(
        names(&p.items),
        [
            (ItemKind::Module, "ns"),
            (ItemKind::Function, "f"),
            (ItemKind::Class, "C"),
            (ItemKind::Struct, "S"),
            (ItemKind::Union, "U"),
            (ItemKind::Enum, "E"),
            (ItemKind::Enum, "EC"),
            (ItemKind::TypeAlias, "myint"),
            (ItemKind::TypeAlias, "alias"),
            (ItemKind::Macro, "MAX"),
            (ItemKind::Macro, "SQ"),
            (ItemKind::Function, "proto"),
        ]
    );
    assert_eq!(find(&p.items, "f").inline_modules, ["ns"]);
    assert!(!p.has_errors);
}

#[test]
fn declarations_have_no_body_and_definitions_do() {
    let p =
        cpp("void decl(int);\nvoid def(int a) {\n  a++;\n}\nclass K { void m(); void n() {} };\n");
    assert!(find(&p.items, "decl").body.is_none());
    assert_eq!(find(&p.items, "def").body.unwrap().lines(), 3);
    assert!(find(&p.items, "m").body.is_none());
    assert!(find(&p.items, "n").body.is_some());
    assert_eq!(find(&p.items, "m").kind, ItemKind::Method);
}

#[test]
fn forward_declarations_and_variables_are_not_items() {
    let p = cpp("class Fwd;\nstruct Also;\nextern int counter;\nint table[4] = {1, 2, 3, 4};\nvoid (*callback)(int);\n");
    assert_eq!(names(&p.items), []);
}

#[test]
fn visibility_static_namespaces_and_access_specifiers() {
    let p = cpp("static int hidden() { return 0; }\nint shown() { return 1; }\nnamespace { void anon() {} }\nclass Widget {\n  void a();\npublic:\n  void b();\nprotected:\n  void c();\nprivate:\n  void d();\n};\nstruct Plain { void e(); };\n");
    let vis = |n: &str| find(&p.items, n).visibility;
    assert_eq!(vis("hidden"), Visibility::Private);
    assert_eq!(vis("shown"), Visibility::Public);
    assert_eq!(vis("anon"), Visibility::Private);
    assert_eq!(vis("(anonymous)"), Visibility::Private);
    assert_eq!(vis("a"), Visibility::Private);
    assert_eq!(vis("b"), Visibility::Public);
    assert_eq!(vis("c"), Visibility::Restricted);
    assert_eq!(vis("d"), Visibility::Private);
    assert_eq!(vis("e"), Visibility::Public);
    assert_eq!(find(&p.items, "b").inline_modules, ["Widget"]);
}

#[test]
fn a_nested_class_is_no_more_visible_than_its_access() {
    let p = cpp("class Outer {\n  struct Hidden { void f(); };\npublic:\n  struct Open { void g(); };\n};\n");
    assert_eq!(find(&p.items, "Hidden").visibility, Visibility::Private);
    assert_eq!(find(&p.items, "f").visibility, Visibility::Private);
    assert_eq!(find(&p.items, "Open").visibility, Visibility::Public);
    assert_eq!(find(&p.items, "g").inline_modules, ["Outer", "Open"]);
}

#[test]
fn bases_come_from_the_base_clause() {
    let p = cpp("class A : public Codec, protected ns::Mixin<int>, virtual private Other {};\nstruct B : Codec {};\nclass C {};\n");
    assert_eq!(
        find(&p.items, "A").bases,
        ["Codec", "ns::Mixin<int>", "Other"]
    );
    assert_eq!(find(&p.items, "B").bases, ["Codec"]);
    assert!(find(&p.items, "C").bases.is_empty());
}

#[test]
fn doxygen_comments_document_the_next_declaration() {
    let p = cpp("/** Block. */\nvoid a();\n/// Line.\nvoid b();\n//! Bang.\nvoid c();\n/*! Star-bang. */\nvoid d();\n// plain\nvoid e();\n/* plain block */\nvoid f();\n/** Far. */\n\nvoid g();\nint x; ///< trailing\nvoid h();\n");
    let doc = |n: &str| find(&p.items, n).doc;
    for n in ["a", "b", "c", "d"] {
        assert_eq!(doc(n), DocState::Outer, "{n}");
    }
    for n in ["e", "f", "g", "h"] {
        assert_eq!(doc(n), DocState::Missing, "{n}");
    }
}

#[test]
fn docs_sit_above_a_template_and_inside_classes() {
    let p = cpp("/// Documented.\ntemplate <typename T>\nT twice(T v) { return v + v; }\nclass K {\n  /// Method doc.\n  void m();\n  void n();\n};\n");
    assert_eq!(find(&p.items, "twice").doc, DocState::Outer);
    assert_eq!(find(&p.items, "m").doc, DocState::Outer);
    assert_eq!(find(&p.items, "n").doc, DocState::Missing);
}

#[test]
fn file_docs_are_separate_from_item_docs() {
    assert!(cpp("/** @file\n * Thing. */\nvoid a();\n").inner_doc);
    assert!(cpp("//! About this file.\nvoid a();\n").inner_doc);
    assert!(!cpp("/** Doc for a. */\nvoid a();\n").inner_doc);
    assert!(!cpp("void a();\n").inner_doc);
}

#[test]
fn out_of_line_members_are_methods_and_namespace_functions_are_not() {
    let p = cpp("void Widget::draw() {}\nWidget::Widget() {}\nWidget::~Widget() {}\nvoid util::helper() {}\nvoid lower::method() {}\n");
    let kind = |n: &str| find(&p.items, n).kind;
    assert_eq!(kind("draw"), ItemKind::Method);
    assert_eq!(find(&p.items, "draw").inline_modules, ["Widget"]);
    assert_eq!(kind("Widget"), ItemKind::Method);
    assert_eq!(kind("~Widget"), ItemKind::Method);
    assert_eq!(kind("helper"), ItemKind::Function);
    assert_eq!(kind("method"), ItemKind::Function);
}

#[test]
fn typedef_struct_and_extern_c() {
    let p = cpp("extern \"C\" {\ntypedef struct { int x; } Point;\ntypedef struct node node_t;\ntypedef void (*callback_t)(int);\nint c_api(void);\n}\n");
    assert_eq!(
        names(&p.items),
        [
            (ItemKind::Struct, "Point"),
            (ItemKind::TypeAlias, "Point"),
            (ItemKind::TypeAlias, "node_t"),
            (ItemKind::TypeAlias, "callback_t"),
            (ItemKind::Function, "c_api"),
        ]
    );
}

#[test]
fn c_files_use_the_c_grammar() {
    let p = parse(
        "struct point { int x; };\nstatic int helper(int new) { return new; }\nint api(void);\n#define N 1\n",
        Dialect::C,
    );
    assert!(!p.has_errors);
    assert_eq!(find(&p.items, "helper").visibility, Visibility::Private);
    assert_eq!(find(&p.items, "point").kind, ItemKind::Struct);
    assert_eq!(find(&p.items, "N").visibility, Visibility::Private);
}

#[test]
fn a_header_with_cpp_keywords_as_identifiers_falls_back_to_c() {
    let text = "int template(int x);\nint other(void);\n";
    assert!(parse(text, Dialect::Cpp).has_errors);
    let h = parse(text, Dialect::Header);
    assert!(!h.has_errors);
    assert_eq!(find(&h.items, "template").kind, ItemKind::Function);
}

#[test]
fn include_guards_are_not_macros_and_if_zero_is_dead() {
    let p = cpp("#ifndef FOO_H\n#define FOO_H\n#define REAL 1\nvoid live();\n#if 0\nvoid dead();\n#include \"dead.h\"\n#else\nvoid other();\n#endif\n#endif\n");
    assert_eq!(
        names(&p.items),
        [
            (ItemKind::Macro, "REAL"),
            (ItemKind::Function, "live"),
            (ItemKind::Function, "other"),
        ]
    );
    assert!(p.includes.is_empty());
}

#[test]
fn both_arms_of_a_conditional_are_read_but_if_one_drops_the_else() {
    let p = cpp("#ifdef WIN\nvoid win();\n#else\nvoid unix_();\n#endif\n#if 1\nvoid on();\n#else\nvoid off();\n#endif\n");
    assert_eq!(
        names(&p.items),
        [
            (ItemKind::Function, "win"),
            (ItemKind::Function, "unix_"),
            (ItemKind::Function, "on"),
        ]
    );
}

#[test]
fn every_include_form_is_collected() {
    let p = cpp("#include \"local.h\"\n#include <vector>\n#include <sys/types.h>\n#define HDR \"x.h\"\n#include HDR\nnamespace n {\n#include \"inner.inc\"\n}\n");
    let got: Vec<(&str, IncludeForm, u32)> = p
        .includes
        .iter()
        .map(|i| (i.spec.as_str(), i.form, i.line))
        .collect();
    assert_eq!(
        got,
        [
            ("local.h", IncludeForm::Quote, 1),
            ("vector", IncludeForm::Angle, 2),
            ("sys/types.h", IncludeForm::Angle, 3),
            ("HDR", IncludeForm::Computed, 5),
            ("inner.inc", IncludeForm::Quote, 7),
        ]
    );
}

#[test]
fn syntax_errors_set_has_errors_but_items_survive() {
    let p = cpp("void good() {}\nvoid bad( {{{ \nvoid after() {}\n");
    assert!(p.has_errors);
    assert_eq!(find(&p.items, "good").kind, ItemKind::Function);
}

#[test]
fn macro_prefixed_declarations_are_recovered() {
    let p =
        cpp("#define API\nAPI void exported(int a);\nclass API Thing { public: void run(); };\n");
    assert!(p.items.iter().any(|i| i.name == "API"));
    let found = p
        .items
        .iter()
        .any(|i| i.name == "exported" || i.name == "Thing");
    assert!(found, "{:?}", names(&p.items));
}
