//! GitHub compliance for Bonsai: a small policy interface over a deliberately narrow remote
//! adapter.
//!
//! Local Bonsai stays offline; this crate is the only 1.0 crate that speaks HTTP, and only
//! [`client`] touches the HTTP library. Incomplete remote observations are `unknown`, never
//! compliance.
//!
//! | Module | Concern |
//! |---|---|
//! | [`profile`] | the policy (`[github]` in `bonsai.toml`) and its validation |
//! | [`observation`] | what was observed about a repository |
//! | [`checks`] | one module per check family, and the evaluator over them |
//! | [`report`] | the compliance report and its verdict |
//! | [`managed`] | the files Bonsai owns in a repository, and `init` |
//! | [`client`] | the GitHub REST adapter (`observe`, `apply`) |
//! | [`standard_ruleset`] | the ruleset `apply` writes, and when it may be replaced |
//! | [`parse`] | pure JSON-to-observation parsing |
//! | [`output`] | text and JSON rendering |
//! | [`cli`] | the `bonsai-github` command line |

/// Compliance checks, one module per family.
pub mod checks;
/// The `bonsai-github` command line.
pub mod cli;
/// The GitHub REST client (the only network code).
pub mod client;
/// Managed files and the workflow template.
pub mod managed;
/// What was observed about a repository.
pub mod observation;
/// Text and JSON rendering of reports.
pub mod output;
/// Parsing GitHub API responses.
pub mod parse;
/// Compliance profiles and the `[github]` policy.
pub mod profile;
/// Compliance reports.
pub mod report;
/// The standard branch ruleset.
pub mod standard_ruleset;
