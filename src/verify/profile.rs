use super::{BTreeMap, Check, Path, PathBuf, Result, Severity, proof, proof_files};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Runner {
    Node,
    Pytest,
    Unittest,
    Cargo,
    Custom,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Profile {
    pub runner: Runner,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    pub sources: Vec<String>,
    pub tests: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub support: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub command: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
}

impl Profile {
    pub fn check(&self) -> Result<Check> {
        let cwd = self.cwd.as_deref().map(PathBuf::from);
        let dir = cwd.as_deref().unwrap_or(Path::new("."));
        let paths = |roots: &[String]| -> Result<Vec<PathBuf>> {
            roots
                .iter()
                .map(|p| {
                    let inner = proof_files::normalize(Path::new(p))?;
                    proof_files::normalize(&dir.join(inner))
                })
                .collect()
        };
        let sources = paths(&self.sources)?;
        let tests = paths(&self.tests)?;
        let mut inputs = paths(&self.support)?;
        if sources.is_empty() || tests.is_empty() || self.timeout_ms == Some(0) {
            return Err("provide sources, tests and a positive timeout for proof".into());
        }
        for support in &inputs {
            if sources
                .iter()
                .chain(&tests)
                .any(|p| p.starts_with(support) || support.starts_with(p))
            {
                return Err(format!(
                    "support must be outside sources and tests: {}",
                    support.display()
                ));
            }
        }
        inputs.extend(sources.iter().chain(&tests).cloned());
        if self.runner != Runner::Custom && !self.command.is_empty() {
            return Err("only a custom proof runner accepts a command".into());
        }
        let mut command = match self.runner {
            Runner::Node => vec!["node".into()],
            Runner::Pytest | Runner::Unittest => vec![
                "python".into(),
                "-B".into(),
                "-c".into(),
                include_str!("../../examples/python-proof.py").into(),
                if self.runner == Runner::Pytest {
                    "pytest"
                } else {
                    "unittest"
                }
                .into(),
            ],
            Runner::Cargo => vec!["cargo".into(), "test".into()],
            Runner::Custom => {
                if self.command.first().is_none_or(|c| c.trim().is_empty()) {
                    return Err("a custom proof runner needs a command".into());
                }
                self.command.clone()
            }
        };
        if matches!(
            self.runner,
            Runner::Node | Runner::Pytest | Runner::Unittest
        ) {
            command.extend(self.tests.iter().cloned());
        }
        let check = Check {
            command,
            cwd,
            inputs,
            proof_tests: tests,
            proof_sources: sources,
            timeout_ms: self.timeout_ms,
            severity: Severity::Error,
            baseline: None,
            share: false,
            adapter: None,
            mutate: Vec::new(),
            bundled: (self.runner != Runner::Custom).then_some(self.runner),
        };
        proof::validate(&check)?;
        Ok(check)
    }
}

pub(super) fn read<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<BTreeMap<String, Check>, D::Error> {
    BTreeMap::<String, Profile>::deserialize(d)?
        .into_iter()
        .map(|(id, p)| {
            if id.trim().is_empty() {
                return Err(serde::de::Error::custom("empty proof name"));
            }
            let check = p
                .check()
                .map_err(|e| serde::de::Error::custom(format!("proof.{id}: {e}")))?;
            Ok((id, check))
        })
        .collect()
}
