//! A set of findings and its three renderings. The JSON and SARIF layouts are byte-for-byte
//! what Bonsai 0.1 printed; `tests/legacy_equivalence.rs` holds them to that.

use crate::finding::{Finding, Location, Severity};
use crate::rule::RuleMeta;
use serde::Serialize;

/// Findings plus the version of the tool that produced them.
#[derive(Debug, Clone)]
pub struct Report {
    pub tool_version: String,
    pub findings: Vec<Finding>,
}

impl Report {
    pub fn new(tool_version: impl Into<String>, findings: Vec<Finding>) -> Self {
        Report {
            tool_version: tool_version.into(),
            findings,
        }
    }

    /// True if any finding is an error; `check` exits 1 exactly then.
    pub fn has_errors(&self) -> bool {
        self.findings.iter().any(|f| f.severity == Severity::Error)
    }

    /// (errors, warnings, infos).
    pub fn counts(&self) -> (usize, usize, usize) {
        let count = |s| self.findings.iter().filter(|f| f.severity == s).count();
        (
            count(Severity::Error),
            count(Severity::Warning),
            count(Severity::Info),
        )
    }

    /// One line per finding, then a summary line.
    pub fn to_text(&self) -> String {
        let mut out = String::new();
        for f in &self.findings {
            out.push_str(&format!(
                "{} [{}] {} — {}\n",
                f.severity.glyph(),
                f.rule.id,
                f.location.render(),
                f.message
            ));
            for r in &f.related {
                out.push_str(&format!("      ↔ {}\n", r.render()));
            }
            if let Some(fix) = &f.fix {
                out.push_str(&format!("      ↳ fix: {fix}\n"));
            }
        }
        let (e, w, i) = self.counts();
        out.push_str(&format!("\n{e} error(s), {w} warning(s), {i} info\n"));
        out
    }

    /// `{tool, version, findings}`, pretty-printed. Callers print it with a trailing newline.
    pub fn to_json(&self) -> String {
        #[derive(Serialize)]
        struct Doc<'a> {
            tool: &'static str,
            version: &'a str,
            findings: &'a [Finding],
        }
        pretty(&Doc {
            tool: "bonsai",
            version: &self.tool_version,
            findings: &self.findings,
        })
    }

    /// SARIF 2.1.0. `rules` is the registry: every rule that can appear in `results`.
    pub fn to_sarif(&self, rules: &[&'static RuleMeta]) -> String {
        let doc = sarif::Log {
            schema: "https://json.schemastore.org/sarif-2.1.0.json",
            version: "2.1.0",
            runs: [sarif::Run {
                tool: sarif::Tool {
                    driver: sarif::Driver {
                        name: "bonsai",
                        version: &self.tool_version,
                        information_uri: "https://github.com/QuiteTall/bonsai",
                        rules: rules
                            .iter()
                            .map(|r| sarif::Rule {
                                id: r.id,
                                short_description: sarif::Text {
                                    text: r.summary.to_string(),
                                },
                            })
                            .collect(),
                    },
                },
                results: self.findings.iter().map(sarif::Result::from).collect(),
            }],
        };
        pretty(&doc)
    }
}

fn pretty<T: Serialize>(value: &T) -> String {
    serde_json::to_string_pretty(value).expect("report types always serialize")
}

/// SARIF 2.1.0 types, limited to the fields Bonsai emits, in its key order.
mod sarif {
    use super::*;

    #[derive(Serialize)]
    pub struct Log<'a> {
        #[serde(rename = "$schema")]
        pub schema: &'static str,
        pub version: &'static str,
        pub runs: [Run<'a>; 1],
    }

    #[derive(Serialize)]
    pub struct Run<'a> {
        pub tool: Tool<'a>,
        pub results: Vec<Result<'a>>,
    }

    #[derive(Serialize)]
    pub struct Tool<'a> {
        pub driver: Driver<'a>,
    }

    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct Driver<'a> {
        pub name: &'static str,
        pub version: &'a str,
        pub information_uri: &'static str,
        pub rules: Vec<Rule>,
    }

    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct Rule {
        pub id: &'static str,
        pub short_description: Text,
    }

    #[derive(Serialize)]
    pub struct Text {
        pub text: String,
    }

    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct Result<'a> {
        pub rule_id: &'static str,
        pub level: &'static str,
        pub message: Text,
        pub locations: [LocationWrap<'a>; 1],
        #[serde(skip_serializing_if = "Vec::is_empty")]
        pub related_locations: Vec<LocationWrap<'a>>,
    }

    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct LocationWrap<'a> {
        pub physical_location: Physical<'a>,
    }

    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct Physical<'a> {
        pub artifact_location: Artifact<'a>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub region: Option<Region>,
    }

    #[derive(Serialize)]
    pub struct Artifact<'a> {
        pub uri: &'a str,
    }

    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct Region {
        pub start_line: u32,
    }

    impl<'a> From<&'a Finding> for Result<'a> {
        fn from(f: &'a Finding) -> Self {
            // The fix rides in the message text: every SARIF consumer shows the message,
            // few render a full `fixes` descriptor.
            let text = match &f.fix {
                Some(fix) => format!("{} (fix: {fix})", f.message),
                None => f.message.clone(),
            };
            Result {
                rule_id: f.rule.id,
                level: f.severity.sarif_level(),
                message: Text { text },
                locations: [LocationWrap {
                    physical_location: Physical {
                        artifact_location: Artifact {
                            uri: &f.location.file,
                        },
                        region: f.location.line.map(|l| Region {
                            start_line: l.max(1),
                        }),
                    },
                }],
                related_locations: f.related.iter().map(related).collect(),
            }
        }
    }

    // Related locations carry the file only, as Bonsai 0.1 printed them.
    fn related(l: &Location) -> LocationWrap<'_> {
        LocationWrap {
            physical_location: Physical {
                artifact_location: Artifact { uri: &l.file },
                region: None,
            },
        }
    }
}
