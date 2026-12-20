use super::{Check, Result, Severity, valid};
use serde::Deserialize;
use std::{collections::BTreeMap, fs, path::PathBuf};

#[derive(Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Ci {
    workflow: PathBuf,
    job: String,
}

#[derive(Deserialize)]
struct Workflow {
    defaults: Option<serde_yaml_ng::Value>,
    jobs: BTreeMap<String, serde_yaml_ng::Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
struct Job {
    defaults: Option<serde_yaml_ng::Value>,
    #[serde(rename = "if")]
    condition: Option<serde_yaml_ng::Value>,
    steps: Vec<Step>,
    #[serde(default)]
    continue_on_error: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
struct Step {
    #[serde(rename = "if")]
    condition: Option<serde_yaml_ng::Value>,
    run: Option<String>,
    uses: Option<String>,
    working_directory: Option<PathBuf>,
    #[serde(default)]
    continue_on_error: bool,
}

impl Ci {
    pub(super) fn validate(&self, checks: &BTreeMap<String, Check>) -> Result<()> {
        if !valid(&self.workflow) || self.job.trim().is_empty() {
            return Err("ci needs a repository-relative workflow and job name".into());
        }
        let path = self.workflow.display();
        let text = fs::read_to_string(&self.workflow).map_err(|e| format!("{path}: {e}"))?;
        self.compare(&text, checks)
            .map_err(|e| format!("ci/parity {path} job {}: {e}", self.job))
    }

    pub(super) fn discover(
        path: PathBuf,
        selected: Option<&str>,
    ) -> Result<(Self, Vec<Vec<String>>)> {
        let text = fs::read_to_string(&path).map_err(|e| e.to_string())?;
        let workflow: Workflow = serde_yaml_ng::from_str(&text).map_err(|e| e.to_string())?;
        let job = match selected {
            Some(name) => name.to_owned(),
            None if workflow.jobs.len() == 1 => workflow.jobs.keys().next().unwrap().clone(),
            None => {
                return Err(format!(
                    "{}: use stst init --job NAME to select one of {:?}",
                    path.display(),
                    workflow.jobs.keys().collect::<Vec<_>>()
                ));
            }
        };
        let ci = Self {
            workflow: path,
            job,
        };
        let mut commands = Vec::new();
        for (cwd, command) in ci.commands(workflow)? {
            if cwd != std::path::Path::new(".") {
                return Err("set cwd explicitly in a manual plan for nested CI commands".into());
            }
            commands.push(command);
        }
        Ok((ci, commands))
    }

    fn commands(&self, mut workflow: Workflow) -> Result<Vec<(PathBuf, Vec<String>)>> {
        let selected = workflow.jobs.remove(&self.job).ok_or("job not found")?;
        let job: Job = serde_yaml_ng::from_value(selected).map_err(|e| e.to_string())?;
        if workflow.defaults.is_some() || job.defaults.is_some() || job.condition.is_some() {
            return Err("use an unconditional job with explicit run steps and no defaults".into());
        }
        if job.continue_on_error {
            return Err("remove continue-on-error from the verification job".into());
        }
        let mut commands = Vec::new();
        for step in job.steps {
            let Some(script) = step.run else {
                if step.uses.is_some() {
                    continue;
                }
                return Err("expected a run or uses step".into());
            };
            let command = script.trim();
            if command.is_empty()
                || command.contains(['\n', '\r'])
                || !command
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b" ._-/+:=@".contains(&b))
            {
                return Err(format!("use one literal command per run step: {command}"));
            }
            if step.condition.is_some() {
                return Err(format!("use an unconditional run step for {command}"));
            }
            if step.continue_on_error {
                return Err(format!("remove continue-on-error from {command}"));
            }
            let cwd = step.working_directory.unwrap_or_else(|| ".".into());
            commands.push((
                cwd,
                command
                    .split_ascii_whitespace()
                    .map(str::to_owned)
                    .collect(),
            ));
        }
        if commands.is_empty() {
            return Err("no run steps to verify".into());
        }
        Ok(commands)
    }

    fn compare(&self, text: &str, checks: &BTreeMap<String, Check>) -> Result<()> {
        let workflow = serde_yaml_ng::from_str(text).map_err(|e| e.to_string())?;
        let mut required: BTreeMap<_, _> = checks
            .iter()
            .filter(|(_, check)| check.severity == Severity::Error)
            .collect();
        for (cwd, command) in self.commands(workflow)? {
            let Some(id) = required.iter().find_map(|(id, check)| {
                (check.cwd() == cwd && check.command == command).then_some(*id)
            }) else {
                return Err(format!(
                    "add a blocking check for {} in {}",
                    command.join(" "),
                    cwd.display()
                ));
            };
            required.remove(id);
        }
        if let Some((id, check)) = required.first_key_value() {
            return Err(format!(
                "add a run step for checks.{id}: {}",
                check.command.join(" ")
            ));
        }
        Ok(())
    }
}
