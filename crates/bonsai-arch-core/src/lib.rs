//! The types every Bonsai crate shares: a [`Finding`] produced by a rule, the [`RuleMeta`]
//! that describes the rule, and the [`Report`] renderers for JSON, SARIF 2.1.0 and text.
//!
//! A finding refers to its rule by `&'static RuleMeta`, never by a free string, so it can only
//! carry an id that some rule declared. The JSON layout is a public contract (OpenWarrant
//! parses it): `{tool, version, findings: [{rule, severity, message, location, related?, fix?}]}`.

mod finding;
mod report;
mod rule;

pub use finding::{Finding, Location, Severity};
pub use report::Report;
pub use rule::{Category, RuleMeta, Scope};
