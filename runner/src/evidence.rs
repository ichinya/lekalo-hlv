use super::{Result, Snapshots};
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Component, Path, PathBuf};

/// Check each existing component, including dangling links. A new log or
/// manifest need not exist yet. Call again after executing project commands.
pub fn project_path(root: &Path, relative: &Path) -> Result<PathBuf> {
    let mut path = root.to_path_buf();
    for part in relative.components() {
        let name = match part {
            Component::CurDir => continue,
            Component::Normal(name) => name,
            _ => return Err("expected a relative project path".into()),
        };
        path.push(name);
        match path.symlink_metadata() {
            Ok(meta) if meta.is_symlink() => return Err("symlink in evidence path".into()),
            Ok(_) => {}
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    if path == root {
        return Err("expected a relative project path".into());
    }
    Ok(path)
}

pub fn output_path(root: &Path) -> Result<PathBuf> {
    let base = if root.join("project.yaml").is_file() {
        Path::new("")
    } else {
        Path::new(".hlv")
    };
    let config = project_path(root, &base.join("project.yaml"))?;
    let config: Value = serde_saphyr::from_slice(&fs::read(config)?)?;
    let relative = config["execution_evidence"]["path"]
        .as_str()
        .ok_or("missing execution_evidence.path")?;
    let path = project_path(&root.join(base), Path::new(relative))?;
    Ok(path.strip_prefix(root)?.to_owned())
}

#[derive(Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Outcome {
    Passed,
    Failed,
    Skipped,
    Incomplete,
}

#[derive(Serialize)]
pub struct Run<'a> {
    snapshot: Value,
    code_revision: &'a str,
    run_id: &'a str,
    outcome: Outcome,
    finished_at: String,
    artifact_ref: String,
}

impl<'a> Run<'a> {
    pub fn new(
        snapshot: Value,
        run_id: &'a str,
        code_revision: &'a str,
        outcome: Outcome,
        log: &Path,
    ) -> Self {
        Self {
            snapshot,
            code_revision,
            run_id,
            outcome,
            finished_at: format!("{:.6}", jiff::Timestamp::now()).replace('Z', "+00:00"),
            artifact_ref: log.to_string_lossy().replace('\\', "/"),
        }
    }

    fn binding(&self) -> &str {
        self.snapshot["binding"]
            .as_str()
            .expect("validated snapshot")
    }
}

#[derive(Serialize)]
pub struct Manifest<'a> {
    schema_version: u8,
    runs: Vec<Run<'a>>,
}

impl<'a> Manifest<'a> {
    pub fn new(runs: Vec<Run<'a>>) -> Self {
        Self {
            schema_version: 1,
            runs,
        }
    }

    pub fn reconcile(&mut self, first: &Snapshots, last: &Snapshots) -> Result<()> {
        if !first.keys().eq(last.keys()) {
            return Err("the configured HLV binding set changed during execution".into());
        }
        for run in &mut self.runs {
            if last.get(run.binding()) != Some(&run.snapshot) {
                run.outcome = Outcome::Incomplete;
            }
        }
        Ok(())
    }

    pub fn publish(&self, root: &Path, relative: &Path) -> Result<Vec<u8>> {
        let output = project_path(root, relative)?;
        if output.try_exists()? {
            let previous: Value = serde_saphyr::from_slice(&fs::read(&output)?)?;
            if previous["schema_version"] != 1 || !previous["runs"].is_array() {
                return Err("existing evidence file is not an HLV v1 run manifest".into());
            }
        }
        let mut encoded = serde_json::to_vec_pretty(self)?;
        encoded.push(b'\n');
        let mut file = tempfile::NamedTempFile::new_in(output.parent().ok_or("no output parent")?)?;
        file.write_all(&encoded)?;
        file.as_file().sync_all()?;
        file.persist(output)?;
        Ok(encoded)
    }

    pub fn accepted(&self, report: &Value) -> bool {
        let evidence = &report["execution_evidence"];
        let Some(rows) = evidence["bindings"].as_array() else {
            return false;
        };
        if evidence["status"] != "passed" || rows.len() != self.runs.len() {
            return false;
        }
        let mut pending: BTreeMap<_, _> = self.runs.iter().map(|r| (r.binding(), r)).collect();
        for row in rows {
            let Some(run) = row["binding"].as_str().and_then(|id| pending.remove(id)) else {
                return false;
            };
            if run.outcome != Outcome::Passed
                || row["status"] != "passed"
                || row["run_id"] != run.run_id
                || row["code_revision"] != run.code_revision
            {
                return false;
            }
        }
        pending.is_empty()
    }
}
