use super::*;
use serde_json::json;

#[test]
fn plans_require_nonempty_arguments_without_nul() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("plan.json");
    for invalid in [
        json!([]),
        json!("test"),
        json!([""]),
        json!(["a\0b"]),
        json!([null]),
    ] {
        fs::write(&file, json!({"a":invalid}).to_string()).unwrap();
        assert!(read_plan(&file).is_err());
    }
    fs::write(&file, br#"{"z": null, "a": ["test", "one arg"]}"#).unwrap();
    let plan = read_plan(&file).unwrap();
    assert_eq!(plan.keys().collect::<Vec<_>>(), ["a", "z"]);
    assert!(plan["z"].is_none());
}

#[test]
fn snapshots_require_unique_bindings_and_inputs() {
    let row = json!({"binding":"demo","inputs":{"src":"digest"}});
    for rows in [
        json!([]),
        json!([row, row]),
        json!([{"binding":"demo","inputs":{}}]),
    ] {
        assert!(parse_snapshots(0, json!({"schema_version":1,"snapshots":rows})).is_err());
    }
    let doc = json!({"schema_version":1,"snapshots":[row]});
    assert!(parse_snapshots(1, doc.clone()).is_err());
    assert_eq!(parse_snapshots(0, doc).unwrap()["demo"], row);
}

fn passed(id: &str) -> Run<'static> {
    Run::new(
        json!({"binding":id,"inputs":{"src":"one"}}),
        "job",
        "revision",
        Outcome::Passed,
        Path::new("log"),
    )
}

#[test]
fn late_input_changes_revoke_a_previous_pass_and_binding_changes_abort() {
    let dir = tempfile::tempdir().unwrap();
    let mut manifest = Manifest::new(vec![passed("a"), passed("b")]);
    let first = parse_snapshots(
        0,
        json!({"schema_version":1,"snapshots":[
        {"binding":"a","inputs":{"src":"one"}},{"binding":"b","inputs":{"src":"one"}}]}),
    )
    .unwrap();
    let mut last = first.clone();
    last.get_mut("a").unwrap()["inputs"]["src"] = json!("two");
    manifest.reconcile(&first, &last).unwrap();
    let bytes = manifest
        .publish(dir.path(), Path::new("runs.yaml"))
        .unwrap();
    let doc: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(doc["runs"][0]["outcome"], "incomplete");
    assert_eq!(doc["runs"][1]["outcome"], "passed");
    last.remove("b");
    assert!(manifest.reconcile(&first, &last).is_err());
}

#[test]
fn a_green_report_must_cover_the_exact_run_and_revision_once() {
    let manifest = Manifest::new(vec![passed("a"), passed("b")]);
    let row = |id: &str| json!({"binding":id,"run_id":"job","code_revision":"revision","status":"passed"});
    let report = json!({"execution_evidence":{"status":"passed","bindings":[row("b"),row("a")]}});
    assert!(manifest.accepted(&report));
    for (field, invalid) in [
        ("binding", "b"),
        ("binding", "other"),
        ("run_id", "old"),
        ("code_revision", "old"),
        ("status", "failed"),
    ] {
        let mut bad = report.clone();
        bad["execution_evidence"]["bindings"][1][field] = json!(invalid);
        assert!(!manifest.accepted(&bad));
    }
}

#[test]
fn hidden_project_accepts_yaml_manifests_and_preserves_unrelated_files() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir(root.join(".hlv")).unwrap();
    fs::write(
        root.join(".hlv/project.yaml"),
        "execution_evidence:\n  path: runs.yaml\n",
    )
    .unwrap();
    let relative = evidence::output_path(root).unwrap();
    assert_eq!(relative, Path::new(".hlv/runs.yaml"));
    let file = root.join(&relative);
    let manifest = Manifest::new(vec![passed("demo")]);
    for foreign in [
        "unrelated: data",
        "schema_version: 2\nruns: []",
        "schema_version: 1\nruns: {}",
    ] {
        fs::write(&file, foreign).unwrap();
        assert!(manifest.publish(root, &relative).is_err());
        assert_eq!(fs::read_to_string(&file).unwrap(), foreign);
    }
    fs::write(&file, "schema_version: 1\nruns: []").unwrap();
    assert_eq!(
        manifest.publish(root, &relative).unwrap(),
        fs::read(&file).unwrap()
    );
    assert!(project_path(root, Path::new("../out")).is_err());
    assert!(project_path(root, &file).is_err());
}

#[cfg(unix)]
#[test]
fn publishing_rechecks_the_output_directory_after_the_runner() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let relative = Path::new("out/manifest.yaml");
    fs::create_dir(root.join("out")).unwrap();
    assert!(project_path(root, relative).is_ok());
    fs::rename(root.join("out"), root.join("elsewhere")).unwrap();
    std::os::unix::fs::symlink("elsewhere", root.join("out")).unwrap();
    assert!(Manifest::new(vec![passed("demo")])
        .publish(root, relative)
        .is_err());
    assert!(!root.join("elsewhere/manifest.yaml").exists());
}

#[test]
fn plans_reject_duplicate_binding_ids_before_execution() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("plan.json");
    for invalid in [
        r#"{"demo":["false"],"demo":["true"]}"#,
        r#"{"demo":null,"d\u0065mo":["true"]}"#,
        r#"{"demo":["true"],"demo":null}"#,
        r#"{"demo":null} {}"#,
    ] {
        fs::write(&file, invalid).unwrap();
        assert!(read_plan(&file).is_err(), "{invalid}");
    }
}
