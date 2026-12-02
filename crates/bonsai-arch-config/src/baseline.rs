//! `bonsai.lean.json`: the committed ceilings of the leanness ratchet.
//!
//! Repositories keep free-text explanations next to the numbers under keys that start with
//! `_` (LamQuant has several). They are not configuration, but they are the audit trail for
//! every ceiling that moved, so [`BaselineFile`] keeps every key it does not own, in order,
//! and rewrites only the numbers.

use crate::error::{read, Error, Result};
use serde::de::{Deserializer, MapAccess, Visitor};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;

/// The ratchet ceilings. A measurement may improve on them but never regress past them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LeanBaseline {
    pub min_score: f64,
    pub max_dup_files: usize,
    pub max_empty_dirs: usize,
    /// Only present once dead code has been measured.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_dead: Option<usize>,
    /// Only present once misplacement has been measured.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_misplaced: Option<usize>,
    /// Redundant function copies (3 copies of one body count 2). Enforced only when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_clone_copies: Option<usize>,
}

const OWNED_KEYS: &[&str] = &[
    "min_score",
    "max_dup_files",
    "max_empty_dirs",
    "max_dead",
    "max_misplaced",
    "max_clone_copies",
];

/// A loaded baseline and every other top-level key of its file, in file order.
#[derive(Debug, Clone, PartialEq)]
pub struct BaselineFile {
    pub baseline: LeanBaseline,
    entries: Vec<(String, Value)>,
}

impl BaselineFile {
    pub fn load(path: &Path) -> Result<Self> {
        Self::parse_at(path, &read(path)?)
    }

    /// Parses `text`; `path` is used in error messages only.
    pub fn parse_at(path: &Path, text: &str) -> Result<Self> {
        let baseline: LeanBaseline =
            serde_json::from_str(text).map_err(|e| Error::parse(path, e))?;
        let OrderedObject(entries) =
            serde_json::from_str(text).map_err(|e| Error::parse(path, e))?;
        Ok(BaselineFile { baseline, entries })
    }

    /// A new file holding only `baseline`.
    pub fn new(baseline: LeanBaseline) -> Self {
        BaselineFile {
            baseline,
            entries: Vec::new(),
        }
    }

    /// Keys this type does not own (notes), in file order.
    pub fn notes(&self) -> impl Iterator<Item = (&str, &Value)> {
        self.entries
            .iter()
            .filter(|(k, _)| !OWNED_KEYS.contains(&k.as_str()))
            .map(|(k, v)| (k.as_str(), v))
    }

    /// The file text: owned keys hold `baseline`'s values in their original positions, new
    /// owned keys follow the last one, notes stay where they were. Ends with a newline.
    pub fn to_text(&self) -> String {
        let Value::Object(owned) =
            serde_json::to_value(&self.baseline).expect("baseline serializes")
        else {
            unreachable!("LeanBaseline serializes to an object")
        };
        let mut out: Vec<(String, Value)> = Vec::new();
        let mut placed = Vec::new();
        for (key, value) in &self.entries {
            if OWNED_KEYS.contains(&key.as_str()) {
                if let Some(v) = owned.get(key) {
                    out.push((key.clone(), v.clone()));
                    placed.push(key.as_str());
                }
            } else {
                out.push((key.clone(), value.clone()));
            }
        }
        // Owned keys missing from the file go after the last owned key (or first).
        let insert_at = out
            .iter()
            .rposition(|(k, _)| OWNED_KEYS.contains(&k.as_str()))
            .map_or(0, |i| i + 1);
        let missing: Vec<_> = OWNED_KEYS
            .iter()
            .filter(|k| !placed.contains(k))
            .filter_map(|k| owned.get(*k).map(|v| (k.to_string(), v.clone())))
            .collect();
        out.splice(insert_at..insert_at, missing);
        let mut text = serde_json::to_string_pretty(&OrderedRef(&out)).expect("JSON serializes");
        text.push('\n');
        text
    }
}

/// A JSON object read as its entries in file order.
struct OrderedObject(Vec<(String, Value)>);

impl<'de> Deserialize<'de> for OrderedObject {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = OrderedObject;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a JSON object")
            }
            fn visit_map<A: MapAccess<'de>>(
                self,
                mut map: A,
            ) -> std::result::Result<OrderedObject, A::Error> {
                let mut entries = Vec::new();
                while let Some(entry) = map.next_entry::<String, Value>()? {
                    entries.push(entry);
                }
                Ok(OrderedObject(entries))
            }
        }
        d.deserialize_map(V)
    }
}

struct OrderedRef<'a>(&'a [(String, Value)]);

impl Serialize for OrderedRef<'_> {
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut map = s.serialize_map(Some(self.0.len()))?;
        for (k, v) in self.0 {
            map.serialize_entry(k, v)?;
        }
        map.end()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WITH_NOTES: &str = r#"{
  "min_score": 0.9773,
  "max_dup_files": 101,
  "_max_dup_files_note": "why 101",
  "max_empty_dirs": 0,
  "_note_2026": "another"
}
"#;

    #[test]
    fn unchanged_file_round_trips_byte_for_byte() {
        let file = BaselineFile::parse_at(Path::new("x"), WITH_NOTES).unwrap();
        assert_eq!(file.baseline.max_dup_files, 101);
        assert_eq!(file.to_text(), WITH_NOTES);
    }

    #[test]
    fn notes_survive_a_rewrite_in_place() {
        let mut file = BaselineFile::parse_at(Path::new("x"), WITH_NOTES).unwrap();
        file.baseline.max_dup_files = 99;
        file.baseline.max_dead = Some(3);
        let text = file.to_text();
        assert_eq!(
            text,
            "{\n  \"min_score\": 0.9773,\n  \"max_dup_files\": 99,\n  \"_max_dup_files_note\": \"why 101\",\n  \"max_empty_dirs\": 0,\n  \"max_dead\": 3,\n  \"_note_2026\": \"another\"\n}\n"
        );
        let notes: Vec<_> = file.notes().map(|(k, _)| k).collect();
        assert_eq!(notes, ["_max_dup_files_note", "_note_2026"]);
    }

    #[test]
    fn removed_optional_ceiling_drops_its_key() {
        let text = "{\n  \"min_score\": 1.0,\n  \"max_dup_files\": 0,\n  \"max_empty_dirs\": 0,\n  \"max_dead\": 4\n}\n";
        let mut file = BaselineFile::parse_at(Path::new("x"), text).unwrap();
        file.baseline.max_dead = None;
        assert!(!file.to_text().contains("max_dead"));
    }

    #[test]
    fn missing_required_ceiling_is_an_error() {
        let err = BaselineFile::parse_at(Path::new("b.json"), "{\"min_score\": 1.0}").unwrap_err();
        assert!(err.to_string().contains("b.json"), "{err}");
    }
}
