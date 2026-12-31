//! Execute an explicit HLV binding plan without involving the trace mapping service.
mod evidence;
#[cfg(test)]
mod tests;

use clap::Parser;
use evidence::{project_path, Manifest, Outcome, Run};
use serde::de::{Deserializer, MapAccess, Visitor};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
type Plan = BTreeMap<String, Option<Vec<String>>>;
type Snapshots = BTreeMap<String, Value>;

#[derive(Parser)]
#[command(about = "Produce HLV v1 evidence from a complete, explicitly selected set of runners.")]
struct Args {
    #[arg(long)]
    root: PathBuf,
    #[arg(long)]
    plan: PathBuf,
    #[arg(long)]
    run_id: String,
    #[arg(long)]
    revision: String,
    #[arg(long, default_value = "hlv")]
    hlv: PathBuf,
}

struct Hlv<'a> {
    root: &'a Path,
    program: &'a Path,
}

impl Hlv<'_> {
    fn invoke(&self, args: &[&str]) -> Result<(i32, Value)> {
        let output = Command::new(self.program)
            .args(args)
            .arg("--root")
            .arg(self.root)
            .current_dir(self.root)
            .stderr(Stdio::inherit())
            .output()?;
        let code = output.status.code().ok_or("HLV terminated by signal")?;
        Ok((code, serde_json::from_slice(&output.stdout)?))
    }

    fn check(&self, structural: bool) -> Result<(i32, Value)> {
        let mut args = vec!["check", "--strict", "--json"];
        if structural {
            args.push("--structural-only");
        }
        let (code, report) = self.invoke(&args)?;
        if report["structural_only"] != structural || report["exit_code"] != code {
            return Err("incompatible HLV check result".into());
        }
        Ok((code, report))
    }

    fn snapshots(&self) -> Result<Snapshots> {
        let (code, doc) = self.invoke(&["evidence", "snapshot"])?;
        parse_snapshots(code, doc)
    }
}

fn parse_snapshots(code: i32, doc: Value) -> Result<Snapshots> {
    if code != 0 || doc["schema_version"] != 1 {
        return Err("HLV snapshot failed".into());
    }
    let mut result = Snapshots::new();
    let rows = doc["snapshots"].as_array().ok_or("invalid HLV snapshots")?;
    for row in rows {
        let id = row["binding"].as_str().ok_or("invalid binding")?;
        if row["inputs"]
            .as_object()
            .is_none_or(|inputs| inputs.is_empty())
            || result.insert(id.to_owned(), row.clone()).is_some()
        {
            return Err("duplicate binding or empty input snapshot".into());
        }
    }
    if result.is_empty() {
        return Err("HLV has no execution bindings".into());
    }
    Ok(result)
}

// Decode the map directly so duplicate IDs cannot replace earlier commands.
struct PlanVisitor;

impl<'de> Visitor<'de> for PlanVisitor {
    type Value = Plan;

    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a runner plan with unique binding IDs")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> std::result::Result<Plan, A::Error> {
        let mut plan = Plan::new();
        while let Some((id, command)) = map.next_entry()? {
            if plan.insert(id, command).is_some() {
                return Err(serde::de::Error::custom("duplicate runner binding ID"));
            }
        }
        Ok(plan)
    }
}

fn read_plan(path: &Path) -> Result<Plan> {
    let invalid = "each binding needs a direct command array or null for skipped";
    let bytes = fs::read(path)?;
    let mut decoder = serde_json::Deserializer::from_slice(&bytes);
    let plan = decoder.deserialize_map(PlanVisitor)?;
    decoder.end()?;
    for argv in plan.values().flatten() {
        if argv.is_empty() || argv.iter().any(|arg| arg.is_empty() || arg.contains('\0')) {
            return Err(invalid.into());
        }
    }
    Ok(plan)
}

fn execute(root: &Path, command: Option<&[String]>, log: &Path) -> Result<Outcome> {
    let mut stream = File::create_new(log)?;
    let Some(argv) = command else {
        writeln!(stream, "Binding explicitly skipped by the runner plan.")?;
        return Ok(Outcome::Skipped);
    };
    let status = Command::new(&argv[0])
        .args(&argv[1..])
        .current_dir(root)
        .stdin(Stdio::null())
        .stdout(stream.try_clone()?)
        .stderr(stream.try_clone()?)
        .status();
    Ok(match status {
        Ok(status) if status.success() => Outcome::Passed,
        Ok(_) => Outcome::Failed,
        Err(error) => {
            writeln!(stream, "Runner unavailable: {error}")?;
            Outcome::Incomplete
        }
    })
}

fn run(args: Args) -> Result<bool> {
    if args.run_id.trim().is_empty() || args.revision.trim().is_empty() {
        return Err("run identity and revision must be non-empty".into());
    }
    let root = args.root.canonicalize()?;
    let hlv = Hlv {
        root: &root,
        program: &args.hlv,
    };
    let output = evidence::output_path(&root)?;
    let plan = read_plan(&args.plan)?;
    let (code, preflight) = hlv.check(true)?;
    if code != 0 || preflight["structural_status"] != "passed" {
        return Err("strict HLV structural check failed".into());
    }
    let first = hlv.snapshots()?;
    if !first.keys().eq(plan.keys()) {
        return Err("runner plan must cover the configured HLV binding IDs exactly".into());
    }
    let reports = project_path(&root, Path::new(".lekalo/hlv-runs"))?;
    fs::create_dir_all(&reports)?;
    let directory = tempfile::tempdir_in(reports)?.keep();
    let relative = directory.strip_prefix(&root)?;
    let mut runs = Vec::with_capacity(plan.len());
    for (index, (binding, command)) in plan.iter().enumerate() {
        let before = hlv
            .snapshots()?
            .remove(binding)
            .ok_or("binding disappeared")?;
        let log = relative.join(format!("{index}.log"));
        let mut outcome = execute(&root, command.as_deref(), &project_path(&root, &log)?)?;
        if first[binding] != before || hlv.snapshots()?.get(binding) != Some(&before) {
            outcome = Outcome::Incomplete;
        }
        runs.push(Run::new(
            before,
            &args.run_id,
            &args.revision,
            outcome,
            &log,
        ));
    }

    // A later command can also change the inputs of a completed binding.
    let mut manifest = Manifest::new(runs);
    manifest.reconcile(&first, &hlv.snapshots()?)?;
    let encoded = manifest.publish(&root, &output)?;
    let (code, report) = hlv.check(false)?;
    println!("{report}");
    Ok(code == 0
        && manifest.accepted(&report)
        && fs::read(project_path(&root, &output)?)? == encoded)
}

fn main() -> ExitCode {
    match run(Args::parse()) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(error) => {
            eprintln!("HLV evidence unavailable: {error}");
            ExitCode::from(2)
        }
    }
}
