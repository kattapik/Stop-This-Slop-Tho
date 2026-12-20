use crate::Diagnostic;
use regex::Regex;
use serde::Deserialize;
use std::collections::BTreeMap;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Custom {
    include: Vec<String>,
    pattern: Option<String>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Definition {
    Preset(String),
    Custom(Custom),
}

#[derive(Deserialize)]
#[serde(try_from = "Definition")]
pub(crate) struct Inventory {
    files: globset::GlobSet,
    pattern: Option<Regex>,
}

impl TryFrom<Definition> for Inventory {
    type Error = String;

    fn try_from(def: Definition) -> Result<Self, String> {
        let def = match def {
            Definition::Custom(custom) => custom,
            Definition::Preset(name) if name == "rust" => Custom {
                include: vec!["src/**/*.rs".into(), "tests/**/*.rs".into()],
                pattern: Some(r"(?m)^[ \t]*#\[test\]\s+fn\s+(?P<name>\w+)\s*\(".into()),
            },
            Definition::Preset(name) => {
                return Err(format!("unknown test_inventory preset {name}"));
            }
        };
        if def.include.is_empty() {
            return Err("test_inventory requires at least one include glob".into());
        }
        let pattern = def
            .pattern
            .as_deref()
            .map(Regex::new)
            .transpose()
            .map_err(|e| e.to_string())?;
        if let Some(re) = &pattern
            && !re.capture_names().any(|name| name == Some("name"))
        {
            return Err("test_inventory pattern needs a (?P<name>...) capture".into());
        }
        Ok(Self {
            files: crate::rules::globs(&def.include)?,
            pattern,
        })
    }
}

impl Inventory {
    pub(crate) fn matches(&self, path: &str) -> bool {
        self.files.is_match(path)
    }

    fn cases<'a>(&self, text: &'a str) -> Result<BTreeMap<&'a str, usize>, String> {
        let mut cases = BTreeMap::new();
        if let Some(pattern) = &self.pattern {
            for row in pattern.captures_iter(text) {
                let name = row
                    .name("name")
                    .map(|m| m.as_str().trim())
                    .filter(|s| !s.is_empty())
                    .ok_or("test_inventory matched without a test name")?;
                *cases.entry(name).or_default() += 1;
            }
        } else if !text.trim().is_empty() {
            cases.insert("test file", 1);
        }
        Ok(cases)
    }

    pub(super) fn check(
        &self,
        old: &str,
        new: &str,
        out: &mut Vec<Diagnostic>,
    ) -> Result<(), String> {
        let before = self.cases(old)?;
        if before.is_empty() {
            return Ok(());
        }
        let after = self.cases(new)?;
        for (name, count) in before {
            let remaining = after.get(name).copied().unwrap_or(0);
            if remaining < count {
                out.push(Diagnostic::new(
                    "test/removed",
                    0,
                    &format!(
                        "Lost {} occurrence(s) of {name} from the trusted test inventory.",
                        count - remaining
                    ),
                    &format!("Restore {name} in this file and rerun integrity."),
                ));
            }
        }
        Ok(())
    }
}
