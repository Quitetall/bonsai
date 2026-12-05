//! Rust syntax facts from one file, via tree-sitter-rust.

use crate::item::{DocState, Item, ItemKind, Span, Visibility};
use tree_sitter::{Node, Parser};

/// Everything Bonsai reads from one `.rs` file.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ParsedFile {
    pub items: Vec<Item>,
    /// Every `mod` item, inline or declared, at any inline nesting.
    pub mod_decls: Vec<ModDecl>,
    /// The file documents its own module (`//!`, `/*!`, `#![doc = …]`).
    pub inner_doc: bool,
    /// tree-sitter could not parse part of the file; facts from it are best-effort.
    pub has_errors: bool,
    /// Every identifier inside a macro invocation's or an attribute's token tree
    /// (`stream! { … SSE_POLL … }`, `#[arg(value_parser = parse_duration)]`). rust-analyzer's
    /// SCIP output records no reference for many of these, so they are uses by name.
    pub token_idents: std::collections::BTreeSet<String>,
}

/// One `mod name;` or `mod name { … }`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModDecl {
    pub name: String,
    /// Inline modules enclosing the declaration, outermost first.
    pub inline_modules: Vec<String>,
    /// The `#[path = "…"]` value, if any.
    pub path_attr: Option<String>,
    /// `mod name { … }` rather than `mod name;`.
    pub inline: bool,
    /// `#[cfg(test)]` on the declaration or an enclosing inline module.
    pub in_test: bool,
    pub visibility: Visibility,
    /// Docs attached to the declaration, or inner docs of an inline body.
    pub doc: DocState,
    pub line: u32,
}

/// Parses `text`. `file_in_test` marks every item as test code (a file under a test target).
pub fn parse(text: &str, file_in_test: bool) -> ParsedFile {
    let mut parser = Parser::new();
    parser
        .set_language(&tree_sitter_rust::LANGUAGE.into())
        .expect("tree-sitter-rust matches the tree-sitter version");
    let Some(tree) = parser.parse(text, None) else {
        return ParsedFile {
            has_errors: true,
            ..ParsedFile::default()
        };
    };
    let root = tree.root_node();
    let mut out = ParsedFile {
        inner_doc: has_inner_doc(&root, text),
        has_errors: root.has_error(),
        ..ParsedFile::default()
    };
    let ctx = Ctx {
        src: text.as_bytes(),
        inline_modules: Vec::new(),
        in_test: file_in_test,
        container: Container::Module,
        trait_name: None,
    };
    visit_list(&root, &ctx, &mut out);
    out.token_idents = token_idents(&root, text.as_bytes());
    out
}

/// Identifiers in every token tree of the file (macro arguments and attribute arguments).
fn token_idents(root: &Node<'_>, src: &[u8]) -> std::collections::BTreeSet<String> {
    let mut names = std::collections::BTreeSet::new();
    let mut stack = vec![(*root, false)];
    while let Some((node, in_tree)) = stack.pop() {
        let in_tree = in_tree || node.kind() == "token_tree";
        if in_tree && node.kind() == "identifier" {
            if let Ok(t) = node.utf8_text(src) {
                names.insert(t.to_string());
            }
        }
        let mut cursor = node.walk();
        stack.extend(node.children(&mut cursor).map(|c| (c, in_tree)));
    }
    names
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Container {
    Module,
    Impl,
    Trait,
    Extern,
}

#[derive(Clone)]
struct Ctx<'a> {
    src: &'a [u8],
    inline_modules: Vec<String>,
    in_test: bool,
    container: Container,
    trait_name: Option<String>,
}

impl Ctx<'_> {
    fn text(&self, node: &Node<'_>) -> String {
        node.utf8_text(self.src).unwrap_or_default().to_string()
    }
}

fn visit_list(list: &Node<'_>, ctx: &Ctx<'_>, out: &mut ParsedFile) {
    let mut cursor = list.walk();
    for node in list.named_children(&mut cursor) {
        let Some(kind) = item_kind(&node, ctx.container) else {
            if node.kind() == "foreign_mod_item" {
                if let Some(body) = node.child_by_field_name("body") {
                    let inner = Ctx {
                        container: Container::Extern,
                        ..ctx.clone()
                    };
                    visit_list(&body, &inner, out);
                }
            }
            continue;
        };
        let lead = leading(&node, ctx);
        let in_test = ctx.in_test
            || lead.attrs.iter().any(|a| is_cfg_test(a))
            || (matches!(kind, ItemKind::Function | ItemKind::Method)
                && lead.attrs.iter().any(|a| is_test_attr(a)));
        let name = item_name(&node, kind, ctx);
        let body = node.child_by_field_name("body");
        let mut string_refs: Vec<String> = lead.attrs.iter().flat_map(|a| serde_refs(a)).collect();
        collect_nested_attr_refs(&node, ctx, &mut string_refs);
        let item = Item {
            kind,
            name: name.clone(),
            inline_modules: ctx.inline_modules.clone(),
            span: Span::of(&node),
            body: body.as_ref().map(Span::of),
            visibility: visibility(&node, ctx),
            doc: if lead.documented {
                DocState::Outer
            } else {
                DocState::Missing
            },
            in_test,
            attrs: lead.attrs.clone(),
            string_refs,
            trait_name: match kind {
                ItemKind::Impl => node.child_by_field_name("trait").map(|t| ctx.text(&t)),
                ItemKind::Method => ctx.trait_name.clone(),
                _ => None,
            },
            bases: Vec::new(),
        };
        let visibility = item.visibility;
        let doc = item.doc;
        out.items.push(item);

        match kind {
            ItemKind::Impl | ItemKind::Trait => {
                if let Some(body) = body {
                    let inner = Ctx {
                        in_test,
                        container: if kind == ItemKind::Impl {
                            Container::Impl
                        } else {
                            Container::Trait
                        },
                        trait_name: node.child_by_field_name("trait").map(|t| ctx.text(&t)),
                        ..ctx.clone()
                    };
                    visit_list(&body, &inner, out);
                }
            }
            ItemKind::Module => {
                let inline_doc = body
                    .as_ref()
                    .is_some_and(|b| has_inner_doc(b, &String::from_utf8_lossy(ctx.src)));
                out.mod_decls.push(ModDecl {
                    name: name.clone(),
                    inline_modules: ctx.inline_modules.clone(),
                    path_attr: lead.attrs.iter().find_map(|a| path_attr(a)),
                    inline: body.is_some(),
                    in_test,
                    visibility,
                    doc: if doc.is_documented() {
                        doc
                    } else if inline_doc {
                        DocState::Inner
                    } else {
                        DocState::Missing
                    },
                    line: node.start_position().row as u32 + 1,
                });
                if let Some(body) = body {
                    let mut inline_modules = ctx.inline_modules.clone();
                    inline_modules.push(name);
                    let inner = Ctx {
                        inline_modules,
                        in_test,
                        container: Container::Module,
                        trait_name: None,
                        ..ctx.clone()
                    };
                    visit_list(&body, &inner, out);
                }
            }
            _ => {}
        }
    }
}

fn item_kind(node: &Node<'_>, container: Container) -> Option<ItemKind> {
    Some(match node.kind() {
        "function_item" => match container {
            Container::Impl => ItemKind::Method,
            Container::Trait => ItemKind::TraitMethod,
            Container::Module | Container::Extern => ItemKind::Function,
        },
        "function_signature_item" => match container {
            Container::Trait => ItemKind::TraitMethod,
            _ => ItemKind::Function,
        },
        "struct_item" => ItemKind::Struct,
        "enum_item" => ItemKind::Enum,
        "union_item" => ItemKind::Union,
        "trait_item" => ItemKind::Trait,
        "impl_item" => ItemKind::Impl,
        "type_item" => ItemKind::TypeAlias,
        "const_item" => ItemKind::Const,
        "static_item" => ItemKind::Static,
        "mod_item" => ItemKind::Module,
        "macro_definition" => ItemKind::Macro,
        "use_declaration" => ItemKind::Use,
        _ => return None,
    })
}

fn item_name(node: &Node<'_>, kind: ItemKind, ctx: &Ctx<'_>) -> String {
    let field = match kind {
        ItemKind::Impl => "type",
        ItemKind::Use => "argument",
        _ => "name",
    };
    node.child_by_field_name(field)
        .map(|n| ctx.text(&n))
        .unwrap_or_default()
}

fn visibility(node: &Node<'_>, ctx: &Ctx<'_>) -> Visibility {
    let mut cursor = node.walk();
    let found = node
        .children(&mut cursor)
        .find(|c| c.kind() == "visibility_modifier");
    match found.map(|v| ctx.text(&v).split_whitespace().collect::<String>()) {
        None => Visibility::Private,
        Some(v) if v == "pub" => Visibility::Public,
        Some(v) if v == "pub(crate)" || v == "crate" => Visibility::Crate,
        Some(_) => Visibility::Restricted,
    }
}

struct Lead {
    attrs: Vec<String>,
    documented: bool,
}

/// Attributes and doc comments written before an item. A plain comment between a doc
/// comment and the item does not detach the doc.
fn leading(node: &Node<'_>, ctx: &Ctx<'_>) -> Lead {
    let mut attrs = Vec::new();
    let mut documented = false;
    let mut prev = node.prev_sibling();
    while let Some(p) = prev {
        match p.kind() {
            "attribute_item" => {
                let text = ctx.text(&p);
                if is_doc_attr(&text) {
                    documented = true;
                }
                attrs.push(text);
            }
            "line_comment" | "block_comment" => {
                if p.child_by_field_name("outer").is_some() {
                    documented = true;
                } else if p.child_by_field_name("inner").is_some() {
                    break;
                }
            }
            _ => break,
        }
        prev = p.prev_sibling();
    }
    attrs.reverse();
    Lead { attrs, documented }
}

/// Inner docs among the direct children of `list` (a file or an inline module body).
fn has_inner_doc(list: &Node<'_>, text: &str) -> bool {
    let src = text.as_bytes();
    let mut cursor = list.walk();
    let found = list.named_children(&mut cursor).any(|c| match c.kind() {
        "line_comment" | "block_comment" => c.child_by_field_name("inner").is_some(),
        "inner_attribute_item" => {
            let t: String = c
                .utf8_text(src)
                .unwrap_or_default()
                .split_whitespace()
                .collect();
            t.starts_with("#![doc=")
        }
        _ => false,
    });
    found
}

fn collect_nested_attr_refs(node: &Node<'_>, ctx: &Ctx<'_>, out: &mut Vec<String>) {
    // Field and variant attributes live inside the item; nested items are visited on
    // their own, so stop at bodies that hold items.
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        match child.kind() {
            "attribute_item" => out.extend(serde_refs(&ctx.text(&child))),
            "declaration_list" | "block" => {}
            _ => collect_nested_attr_refs(&child, ctx, out),
        }
    }
}

fn squash(attr: &str) -> String {
    attr.split_whitespace().collect()
}

fn is_doc_attr(attr: &str) -> bool {
    squash(attr).starts_with("#[doc=")
}

/// `#[cfg(test)]`, or `#[cfg(all(…, test, …))]` without a `not`. `any(test, …)` is not
/// test-only, so it does not count.
pub(crate) fn is_cfg_test(attr: &str) -> bool {
    let s = squash(attr);
    let Some(inner) = s.strip_prefix("#[cfg(").and_then(|r| r.strip_suffix(")]")) else {
        return false;
    };
    if inner == "test" {
        return true;
    }
    let tokens: Vec<&str> = inner
        .split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .filter(|t| !t.is_empty())
        .collect();
    inner.starts_with("all(") && tokens.contains(&"test") && !tokens.contains(&"not")
}

/// `#[test]`, `#[tokio::test]`, `#[rstest]`, `#[bench]` and their argument forms.
fn is_test_attr(attr: &str) -> bool {
    let s = squash(attr);
    let Some(body) = s.strip_prefix("#[") else {
        return false;
    };
    let path = body.split(['(', ']', '=']).next().unwrap_or_default();
    let last = path.rsplit("::").next().unwrap_or_default();
    matches!(last, "test" | "rstest" | "bench")
}

fn path_attr(attr: &str) -> Option<String> {
    let s = attr.trim();
    let rest = s.strip_prefix("#[")?.trim_start().strip_prefix("path")?;
    let rest = rest.trim_start().strip_prefix('=')?.trim_start();
    let rest = rest.strip_prefix('"')?;
    Some(rest[..rest.find('"')?].to_string())
}

const SERDE_REF_KEYS: &[&str] = &[
    "default",
    "with",
    "serialize_with",
    "deserialize_with",
    "skip_serializing_if",
    "getter",
];

/// Function and module paths named as strings in a `#[serde(…)]` attribute.
fn serde_refs(attr: &str) -> Vec<String> {
    if !squash(attr).starts_with("#[serde(") {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut rest = attr;
    while let Some(open) = rest.find('"') {
        let before = rest[..open].trim_end();
        let after = &rest[open + 1..];
        let Some(close) = after.find('"') else {
            break;
        };
        if let Some(key_part) = before.strip_suffix('=') {
            let key: String = key_part
                .trim_end()
                .chars()
                .rev()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect::<String>()
                .chars()
                .rev()
                .collect();
            if SERDE_REF_KEYS.contains(&key.as_str()) {
                out.push(after[..close].to_string());
            }
        }
        rest = &after[close + 1..];
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn items(text: &str) -> Vec<Item> {
        parse(text, false).items
    }

    fn find<'a>(items: &'a [Item], name: &str) -> &'a Item {
        items
            .iter()
            .find(|i| i.name == name)
            .unwrap_or_else(|| panic!("no item {name}"))
    }

    #[test]
    fn cfg_test_import_does_not_hide_later_items() {
        // BLUT #6: a `#[cfg(test)] use` near the top hid every later function.
        let text = "#[cfg(test)]\nuse std::fmt;\n\npub fn real() -> u32 { 1 }\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn t() {}\n}\n";
        let items = items(text);
        assert!(find(&items, "std::fmt").in_test);
        assert!(!find(&items, "real").in_test);
        assert!(find(&items, "tests").in_test);
        assert!(find(&items, "t").in_test);
    }

    #[test]
    fn test_attributes_mark_functions() {
        let items = items("#[tokio::test(flavor = \"multi_thread\")]\nasync fn a() {}\n#[rstest]\nfn b() {}\nfn c() {}\n");
        assert!(find(&items, "a").in_test);
        assert!(find(&items, "b").in_test);
        assert!(!find(&items, "c").in_test);
    }

    #[test]
    fn cfg_forms() {
        assert!(is_cfg_test("#[cfg(test)]"));
        assert!(is_cfg_test("#[cfg( test )]"));
        assert!(is_cfg_test("#[cfg(all(test, feature = \"x\"))]"));
        assert!(!is_cfg_test("#[cfg(any(test, feature = \"x\"))]"));
        assert!(!is_cfg_test("#[cfg(not(test))]"));
        assert!(!is_cfg_test("#[cfg(feature = \"testing\")]"));
    }

    #[test]
    fn docs_attach_through_attributes_and_plain_comments() {
        let text = "/// Documented.\n#[derive(Debug)]\npub struct A;\n\n/// Documented.\n// TODO: a plain note\npub fn b() {}\n\n#[doc = \"attr doc\"]\npub fn c() {}\n\n/** block */\npub fn d() {}\n\n// not a doc\npub fn e() {}\n\n//// four slashes is not a doc\npub fn f() {}\n";
        let items = items(text);
        for name in ["A", "b", "c", "d"] {
            assert_eq!(find(&items, name).doc, DocState::Outer, "{name}");
        }
        assert_eq!(find(&items, "e").doc, DocState::Missing);
        assert_eq!(find(&items, "f").doc, DocState::Missing);
    }

    #[test]
    fn inner_docs_below_inner_attributes_count() {
        // BLUT #11: `//!` docs below a `#![...]` attribute were not seen.
        let parsed = parse(
            "#![allow(dead_code)]\n//! Module docs.\npub fn x() {}\n",
            false,
        );
        assert!(parsed.inner_doc);
        assert!(parse("#![doc = \"x\"]\n", false).inner_doc);
        assert!(!parse("// plain\npub fn x() {}\n", false).inner_doc);
    }

    #[test]
    fn visibility_levels() {
        let items = items("pub fn a() {}\npub(crate) fn b() {}\npub(super) fn c() {}\nfn d() {}\npub(in crate::x) fn e() {}\n");
        assert_eq!(find(&items, "a").visibility, Visibility::Public);
        assert_eq!(find(&items, "b").visibility, Visibility::Crate);
        assert_eq!(find(&items, "c").visibility, Visibility::Restricted);
        assert_eq!(find(&items, "d").visibility, Visibility::Private);
        assert_eq!(find(&items, "e").visibility, Visibility::Restricted);
    }

    #[test]
    fn impl_and_trait_members() {
        let text = "pub trait T { fn id(&self) -> u32; fn d(&self) {} }\nstruct S;\nimpl T for S { fn id(&self) -> u32 { 1 } }\nimpl S { pub fn new() -> Self { S } }\n";
        let items = items(text);
        let kinds: Vec<_> = items.iter().map(|i| (i.kind, i.name.as_str())).collect();
        assert!(kinds.contains(&(ItemKind::TraitMethod, "id")));
        assert!(kinds.contains(&(ItemKind::TraitMethod, "d")));
        assert!(kinds.contains(&(ItemKind::Method, "new")));
        let method = items
            .iter()
            .find(|i| i.kind == ItemKind::Method && i.name == "id")
            .unwrap();
        assert_eq!(method.trait_name.as_deref(), Some("T"));
    }

    #[test]
    fn serde_string_references() {
        let text = "#[derive(Deserialize)]\n#[serde(default = \"Cfg::fallback\")]\npub struct Cfg {\n    #[serde(default = \"default_port\", skip_serializing_if = \"Option::is_none\")]\n    port: Option<u16>,\n    #[serde(with = \"hex_key\")]\n    key: [u8; 32],\n    #[serde(rename = \"not_a_ref\")]\n    x: u8,\n}\n";
        let items = items(text);
        let refs = &find(&items, "Cfg").string_refs;
        assert_eq!(
            refs,
            &[
                "Cfg::fallback",
                "default_port",
                "Option::is_none",
                "hex_key"
            ]
        );
    }

    #[test]
    fn module_declarations() {
        let text = "#[path = \"x_tests.rs\"]\n#[cfg(test)]\nmod tests;\n/// Docs.\npub mod a;\nmod b {\n    //! Inner.\n    pub mod c;\n}\n";
        let decls = parse(text, false).mod_decls;
        let tests = decls.iter().find(|d| d.name == "tests").unwrap();
        assert_eq!(tests.path_attr.as_deref(), Some("x_tests.rs"));
        assert!(tests.in_test);
        let a = decls.iter().find(|d| d.name == "a").unwrap();
        assert_eq!(a.doc, DocState::Outer);
        let b = decls.iter().find(|d| d.name == "b").unwrap();
        assert!(b.inline);
        assert_eq!(b.doc, DocState::Inner);
        let c = decls.iter().find(|d| d.name == "c").unwrap();
        assert_eq!(c.inline_modules, ["b"]);
    }

    #[test]
    fn identifiers_in_macro_and_attribute_token_trees_are_collected() {
        let text = "#[derive(Parser)]\n#[command(about = CLI_ABOUT)]\nstruct Cli {\n    #[arg(value_parser = parse_duration)]\n    d: u8,\n}\nfn f() {\n    let s = stream! { sleep(SSE_POLL).await; };\n    let plain = not_in_a_tree();\n}\n";
        let ids = parse(text, false).token_idents;
        for name in ["CLI_ABOUT", "parse_duration", "SSE_POLL", "sleep"] {
            assert!(ids.contains(name), "{name} missing from {ids:?}");
        }
        assert!(!ids.contains("not_in_a_tree"));
    }
}
