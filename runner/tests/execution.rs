//! Exercise the real CLI and pinned upstream HLV project on the Unix CI worker.
#![cfg(unix)]

use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn copy_project(source: &Path, target: &Path) {
    fs::create_dir(target).unwrap();
    for entry in source.read_dir().unwrap() {
        let entry = entry.unwrap();
        let path = target.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_project(&entry.path(), &path);
        } else {
            fs::copy(entry.path(), path).unwrap();
        }
    }
}

#[test]
#[ignore = "requires HLV_BIN and HLV_FIXTURE from the execution CI job"]
fn outcomes_are_bound_to_actual_inputs_and_processes() {
    let source = std::env::var_os("HLV_FIXTURE").expect("HLV_FIXTURE");
    let hlv = std::env::var_os("HLV_BIN").expect("HLV_BIN");
    // Some shell-based rustc wrappers drop environment names containing hyphens.
    let runner = option_env!("CARGO_BIN_EXE_lekalo-hlv-run")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            let test = std::env::current_exe().unwrap();
            let deps = test.parent().unwrap();
            assert!(deps.ends_with("deps"));
            deps.parent().unwrap().join("lekalo-hlv-run")
        });
    let cases = [
        (json!(["grep", "-q", "1", "llm/src/value.sh"]), "passed", 0),
        (json!(["false"]), "failed", 1),
        (Value::Null, "skipped", 1),
        (
            json!(["cp", "llm/tests/check.sh", "llm/src/value.sh"]),
            "incomplete",
            1,
        ),
        (json!(["./missing-program"]), "incomplete", 1),
        (json!(["printf", "%s", "$(false) ; *"]), "passed", 0),
    ];
    for (command, outcome, code) in cases {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("sample project");
        copy_project(Path::new(&source), &root);
        let plan = temp.path().join("runners.json");
        fs::write(&plan, json!({"demo": command}).to_string()).unwrap();
        let result = Command::new(&runner)
            .arg("--root")
            .arg(&root)
            .arg("--plan")
            .arg(&plan)
            .args(["--run-id", "ci-job", "--revision", "test-revision"])
            .arg("--hlv")
            .arg(&hlv)
            .output()
            .unwrap();
        assert_eq!(result.status.code(), Some(code), "{command}: {result:?}");
        let report: Value = serde_json::from_slice(&result.stdout).unwrap();
        assert_eq!(report["structural_only"], false);
        assert_eq!(
            report["execution_evidence"]["status"] == "passed",
            code == 0
        );
        let bytes = fs::read(root.join("validation/execution-evidence.yaml")).unwrap();
        let manifest: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(manifest["schema_version"], 1);
        let record = &manifest["runs"][0];
        assert_eq!(record["snapshot"]["binding"], "demo");
        assert_eq!(record["run_id"], "ci-job");
        assert_eq!(record["code_revision"], "test-revision");
        assert_eq!(record["outcome"], outcome);
        let log = record["artifact_ref"].as_str().unwrap();
        assert!(log.starts_with(".lekalo/hlv-runs/") && log.ends_with("/0.log"));
        let body = fs::read_to_string(root.join(log)).unwrap();
        match command[0].as_str() {
            Some("printf") => assert_eq!(body, "$(false) ; *"),
            Some("./missing-program") => assert!(body.starts_with("Runner unavailable:")),
            None => assert_eq!(body, "Binding explicitly skipped by the runner plan.\n"),
            _ => {}
        }
    }
}
