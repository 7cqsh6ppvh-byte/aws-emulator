// SPDX-License-Identifier: CC0-1.0

//! End-to-end test that a job definition READ BACK and re-submitted unchanged is a FIXED
//! POINT of the write: the members the service filled in — the `PythonVersion` nested in the
//! command above all — are reported again unchanged rather than re-defaulted to something
//! else.
//!
//! The rule under test: the version the service fills into a `JobCommand` that named none
//! follows the `GlueVersion` THE WRITE ITSELF STATED (which value that is, per stated
//! version, is the table in [`crate::job_command_defaults`]), so a definition a client read
//! from `GetJob` and hands straight back to `UpdateJob` — command, filled Python version and
//! Glue version included — must come back identical. That is what a client reconciling a
//! stored definition against the one it holds does on every pass, and a definition that is
//! not a fixed point produces a spurious difference on each of them.
//!
//! The rows differ along what the rule generalises over: the Glue version the create states
//! (none at all, the literal that leaves the choice to the service, a version whose runtime
//! still carried Python 2 and one whose runtime carries Python 3 alone), the command the job
//! runs, and whether the create's command named a Python version itself or left it to the
//! service — including the Ray command, for which nothing is filled in at all.
//!
//! Every call goes over the wire through the shared [`crate::wire`] harness, so what is
//! asserted is HTTP behaviour and not a direct call into a handler.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::wire::{emulator, ok};

/// The IAM role every job of this suite runs as.
const ROLE_ARN: &str = "arn:aws:iam::000000000000:role/service-role/GlueJobRole";

/// The script every command of this suite points at.
const SCRIPT_LOCATION: &str = "s3://etl-scripts/etl.py";

/// The `Job` `GetJob` reports for `name`.
async fn job_of(router: &MultiServiceRouter, case: &str, name: &str) -> Value {
    let body = ok(router, "GetJob", &json!({ "JobName": name })).await;
    body.get("Job")
        .cloned()
        .unwrap_or_else(|| panic!("case {case}: GetJob must report a Job, got {body}"))
}

/// One row: the definition a create submits.
struct FixedPointRow {
    /// What this row varies, named in every assertion it drives.
    case: &'static str,
    /// The `Command` the create submits.
    command: Value,
    /// The `GlueVersion` the create states, or `None` where it states none.
    stated: Option<&'static str>,
}

/// The rows: each command whose Python version the member states, with and without the
/// create naming one, across the Glue versions either side of the boundary between the
/// runtimes that still carried Python 2 and those that carry Python 3 alone — plus the Ray
/// command, whose versions its `Runtime` states.
fn fixed_point_rows() -> Vec<FixedPointRow> {
    let etl = json!({ "Name": "glueetl", "ScriptLocation": SCRIPT_LOCATION });
    let shell = json!({ "Name": "pythonshell", "ScriptLocation": SCRIPT_LOCATION });
    let streaming = json!({ "Name": "gluestreaming", "ScriptLocation": SCRIPT_LOCATION });
    vec![
        FixedPointRow {
            case: "an ETL job whose create stated no Glue version",
            command: etl.clone(),
            stated: None,
        },
        FixedPointRow {
            case: "an ETL job that left the Glue version to the service",
            command: etl.clone(),
            stated: Some("auto"),
        },
        FixedPointRow {
            case: "a Python shell job on a runtime that still carried Python 2",
            command: shell.clone(),
            stated: Some("1.0"),
        },
        FixedPointRow {
            case: "a Python shell job on a runtime that carries Python 3 alone",
            command: shell,
            stated: Some("4.0"),
        },
        FixedPointRow {
            case: "a streaming job whose command named a version itself",
            command: json!({
                "Name": "gluestreaming",
                "ScriptLocation": SCRIPT_LOCATION,
                "PythonVersion": "3.9",
            }),
            stated: Some("4.0"),
        },
        FixedPointRow {
            case: "a streaming job naming the older version on a modern runtime",
            command: json!({
                "Name": "gluestreaming",
                "ScriptLocation": SCRIPT_LOCATION,
                "PythonVersion": "2",
            }),
            stated: Some("5.0"),
        },
        FixedPointRow {
            case: "a streaming job whose create stated no Glue version",
            command: streaming,
            stated: None,
        },
        FixedPointRow {
            case: "a Ray job, for which no Python version is filled in",
            command: json!({
                "Name": "glueray",
                "ScriptLocation": SCRIPT_LOCATION,
                "Runtime": "Ray2.4",
            }),
            stated: Some("4.0"),
        },
    ]
}

/// The definition `GetJob` reports is a fixed point of `UpdateJob`: handing it straight back
/// changes neither the command the service filled in nor the Glue version it is stored on,
/// however often it is handed back.
#[tokio::test]
async fn a_definition_read_back_and_re_submitted_unchanged_is_a_fixed_point() {
    let router = emulator();

    for (index, row) in fixed_point_rows().into_iter().enumerate() {
        let case = row.case;
        let job = format!("fixed-point-{index}");
        let mut create = json!({ "Name": job, "Role": ROLE_ARN, "Command": row.command });
        if let Some(stated) = row.stated {
            create["GlueVersion"] = json!(stated);
        }
        ok(&router, "CreateJob", &create).await;

        let stored = job_of(&router, case, &job).await;
        let command = stored
            .get("Command")
            .cloned()
            .unwrap_or_else(|| panic!("case {case}: a read reports the job's Command, got {stored}"));
        let glue_version = stored
            .get("GlueVersion")
            .cloned()
            .unwrap_or_else(|| panic!("case {case}: a read reports the job's GlueVersion, got {stored}"));

        // The definition exactly as the read reported it, handed straight back — twice, so a
        // value that moved on the second pass is caught too.
        for pass in 0..2 {
            ok(
                &router,
                "UpdateJob",
                &json!({
                    "JobName": job,
                    "JobUpdate": {
                        "Role": ROLE_ARN,
                        "Command": command.clone(),
                        "GlueVersion": glue_version.clone(),
                    },
                }),
            )
            .await;

            let after = job_of(&router, case, &job).await;
            assert_eq!(
                after.get("Command"),
                Some(&command),
                "case {case}: pass {pass} of re-submitting the definition the read reported \
                 must leave its Command unchanged, expected {command}, got {after}"
            );
            assert_eq!(
                after.get("GlueVersion"),
                Some(&glue_version),
                "case {case}: pass {pass} of re-submitting the definition must leave its \
                 GlueVersion unchanged, expected {glue_version}, got {after}"
            );
        }
    }
}
