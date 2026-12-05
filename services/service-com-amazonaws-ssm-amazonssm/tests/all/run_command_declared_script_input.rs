// SPDX-License-Identifier: CC0-1.0

//! How a COMMAND DOCUMENT declares the script its step runs, driven end to end with Systems
//! Manager, Amazon EC2 and IAM on one engine.
//!
//! RULE under test: THE SCRIPT OF A SHELL-SCRIPT STEP IS THE ONE THE PLUGIN'S OWN INPUT
//! CARRIES — `aws:runShellScript` and `aws:runPowerShellScript` take their script in
//! `runCommand`, in a schema 2.x step's `inputs` and in a schema 1.2 `runtimeConfig` plugin
//! entry's `properties` alike, so the agent in the node's guest performs exactly those lines
//! whichever schema the document is written in, with the document's parameter references
//! resolved from what the send supplied and the defaults the document declares, and the
//! invocation reports that run's own status, exit code and output. A document whose script
//! the service cannot find would be delivered as a command with nothing to run and leave its
//! invocation `Pending` until the send's delivery timeout, which is why the input is read
//! under every spelling a document declares it with.
//!
//! Every case goes through the front door: `AmazonSSM.CreateDocument`,
//! `AmazonSSM.SendCommand` and `AmazonSSM.GetCommandInvocation` over `awsJson1_1`, with the
//! instance launched over EC2's `ec2Query` wire and its role and instance profile created
//! over IAM's `awsQuery` wire. The node is the managed node the launched instance became
//! (`tests/all/ec2_instance_managed_nodes.rs`).
//!
//! The rows span what the rule generalises over: which SCHEMA the document is written in
//! (2.2 and 1.2), which FORMAT it is authored in (JSON and YAML), how the script is written
//! (a list of lines and one line), which spelling carries it (`runCommand` and `commands`),
//! and where a `{{ reference }}` in it resolves from (the value the send supplied and the
//! default the document declares).

use serde_json::{json, Value};

use crate::ec2_instance_managed_nodes::{
    launched_long_enough_ago, Emulator, Grant, AL2023_NAME_PATTERN, REGION, SSM_CORE_POLICY_ARN,
};
use crate::run_command_in_the_guest::{finish_due, finished};

/// One row: the document a client creates, the parameter values the send carries, and what
/// the guest's run of the script it declares writes.
struct DocumentRow {
    case: &'static str,
    /// The document's own `Name`, which the send names it by.
    name: &'static str,
    /// The content, in the format `format` names.
    content: String,
    /// `DocumentFormat`, as the modelled enum spells it
    /// (`smithy_query(query="shape",shape="DocumentFormat")` — YAML, JSON, TEXT).
    format: &'static str,
    /// The `Parameters` the send carries, for a document that declares one.
    parameters: Value,
    /// The stdout the invocation reports once the run has finished.
    output: &'static str,
}

/// Launch an instance that becomes a managed node and answer its id.
async fn node(emulator: &Emulator, case: &str, role: &str) -> String {
    let image = emulator.image(case, AL2023_NAME_PATTERN).await;
    let profile = emulator
        .profile(case, role, &Grant::Attached(SSM_CORE_POLICY_ARN))
        .await;
    let instance = emulator.launch(case, &image, Some(&profile)).await;
    emulator.launched_ago(&instance, launched_long_enough_ago());
    let reported = emulator.nodes(case, REGION).await;
    assert!(
        reported.contains_key(&instance),
        "case {case:?}: the launched instance must become a managed node first, got {:?}",
        reported.keys().collect::<Vec<_>>()
    );
    instance
}

/// Create `row`'s document, as a client registers one before sending it.
async fn given_document(emulator: &Emulator, row: &DocumentRow) {
    let (status, created) = emulator
        .ssm(
            REGION,
            "CreateDocument",
            &json!({
                "Name": row.name,
                "DocumentType": "Command",
                "DocumentFormat": row.format,
                "Content": row.content,
            }),
        )
        .await;
    assert_eq!(
        status, 200,
        "case {:?}: the document must be created first, got {status}: {created}",
        row.case
    );
}

/// Send `row`'s document to `instance` and answer the command id.
async fn send_document(emulator: &Emulator, row: &DocumentRow, instance: &str) -> String {
    let mut body = json!({
        "DocumentName": row.name,
        "InstanceIds": [instance],
    });
    if !row.parameters.is_null() {
        body["Parameters"] = row.parameters.clone();
    }
    let (status, answered) = emulator.ssm(REGION, "SendCommand", &body).await;
    assert_eq!(
        status, 200,
        "case {:?}: the send must be served, got {status}: {answered}",
        row.case
    );
    answered["Command"]["CommandId"]
        .as_str()
        .unwrap_or_else(|| {
            panic!(
                "case {:?}: the send must mint a command id: {answered}",
                row.case
            )
        })
        .to_string()
}

/// RULE: the script a step declares under the plugin's own input is what the guest performs,
/// whichever schema, format and spelling the document declares it with.
#[tokio::test]
async fn the_declared_script_is_what_the_guest_performs() {
    let emulator = Emulator::new();
    let instance = node(&emulator, "the declared-script table", "declared-script-role").await;

    let rows = [
        // A schema 2.2 step's `inputs` carry the script under the plugin's own input name,
        // which is what the AWS-published command documents declare it under.
        DocumentRow {
            case: "schema 2.2, runCommand as a list of lines",
            name: "Declared-RunCommand-Lines",
            content: json!({
                "schemaVersion": "2.2",
                "description": "Write two lines.",
                "mainSteps": [{
                    "name": "runShell",
                    "action": "aws:runShellScript",
                    "inputs": {"runCommand": ["echo first-line", "echo second-line"]},
                }],
            })
            .to_string(),
            format: "JSON",
            parameters: Value::Null,
            output: "first-line\nsecond-line\n",
        },
        // One line is written as a scalar rather than as a list of one.
        DocumentRow {
            case: "schema 2.2, runCommand as one line",
            name: "Declared-RunCommand-Scalar",
            content: json!({
                "schemaVersion": "2.2",
                "description": "Write one line.",
                "mainSteps": [{
                    "name": "runShell",
                    "action": "aws:runShellScript",
                    "inputs": {"runCommand": "echo only-line"},
                }],
            })
            .to_string(),
            format: "JSON",
            parameters: Value::Null,
            output: "only-line\n",
        },
        // A `{{ reference }}` in the script resolves to the value the SEND carried for it.
        DocumentRow {
            case: "schema 2.2, runCommand resolving a parameter the send supplied",
            name: "Declared-RunCommand-Parameter",
            content: json!({
                "schemaVersion": "2.2",
                "description": "Write the note the send carried.",
                "parameters": {
                    "note": {"type": "String", "description": "(Required) The note to write."},
                },
                "mainSteps": [{
                    "name": "runShell",
                    "action": "aws:runShellScript",
                    "inputs": {"runCommand": ["echo note={{ note }}"]},
                }],
            })
            .to_string(),
            format: "JSON",
            parameters: json!({"note": ["supplied-7f3c91"]}),
            output: "note=supplied-7f3c91\n",
        },
        // "If you don't specify a value, the default value is used": a send that carries
        // none resolves the reference to the document's own default.
        DocumentRow {
            case: "schema 2.2, runCommand resolving the document's own default",
            name: "Declared-RunCommand-Default",
            content: json!({
                "schemaVersion": "2.2",
                "description": "Write the default note.",
                "parameters": {
                    "note": {
                        "type": "String",
                        "description": "(Optional) The note to write.",
                        "default": "from-the-default",
                    },
                },
                "mainSteps": [{
                    "name": "runShell",
                    "action": "aws:runShellScript",
                    "inputs": {"runCommand": ["echo note={{ note }}"]},
                }],
            })
            .to_string(),
            format: "JSON",
            parameters: Value::Null,
            output: "note=from-the-default\n",
        },
        // The other spelling of the same input, which a document may declare its script
        // under.
        DocumentRow {
            case: "schema 2.2, the commands spelling",
            name: "Declared-Commands-Spelling",
            content: json!({
                "schemaVersion": "2.2",
                "description": "Write one line under the other spelling.",
                "mainSteps": [{
                    "name": "runShell",
                    "action": "aws:runShellScript",
                    "inputs": {"commands": ["echo other-spelling"]},
                }],
            })
            .to_string(),
            format: "JSON",
            parameters: Value::Null,
            output: "other-spelling\n",
        },
        // The same document authored in YAML, which is the other format a document is
        // created in.
        DocumentRow {
            case: "schema 2.2 in YAML, runCommand",
            name: "Declared-RunCommand-Yaml",
            content: "schemaVersion: '2.2'\ndescription: Write one line from YAML.\n\
                      mainSteps:\n  - name: runShell\n    action: 'aws:runShellScript'\n    \
                      inputs:\n      runCommand:\n        - echo from-yaml\n"
                .to_string(),
            format: "YAML",
            parameters: Value::Null,
            output: "from-yaml\n",
        },
        // A schema 1.2 document declares its steps as `runtimeConfig` plugin entries, whose
        // `properties` carry the script under the same input.
        DocumentRow {
            case: "schema 1.2, the runtimeConfig plugin entry's runCommand",
            name: "Declared-RuntimeConfig-RunCommand",
            content: json!({
                "schemaVersion": "1.2",
                "description": "Write one line from a plugin entry.",
                "runtimeConfig": {
                    "aws:runShellScript": {
                        "properties": [{
                            "id": "0.aws:runShellScript",
                            "runCommand": ["echo from-runtime-config"],
                        }],
                    },
                },
            })
            .to_string(),
            format: "JSON",
            parameters: Value::Null,
            output: "from-runtime-config\n",
        },
    ];

    for row in &rows {
        given_document(&emulator, row).await;
    }

    // Every send is made first and every invocation is then waited for: each one's terminal
    // status is owed from its OWN send, so the waits overlap instead of adding up.
    let mut sent = Vec::new();
    for row in &rows {
        sent.push(send_document(&emulator, row, &instance).await);
    }

    for (row, command_id) in rows.iter().zip(&sent) {
        finish_due(&emulator, command_id);
        let answered = finished(&emulator, row.case, command_id, &instance).await;
        assert_eq!(
            answered["Status"].as_str(),
            Some("Success"),
            "case {:?}: expected the invocation to reach Success, got {answered}",
            row.case
        );
        assert_eq!(
            answered["ResponseCode"].as_i64(),
            Some(0),
            "case {:?}: expected the exit code of the script the guest performed, got \
             {answered}",
            row.case
        );
        assert_eq!(
            answered["StandardOutputContent"].as_str(),
            Some(row.output),
            "case {:?}: expected the declared script's own output {:?}, got {answered}",
            row.case,
            row.output
        );
        assert_eq!(
            answered["StandardErrorContent"].as_str(),
            Some(""),
            "case {:?}: expected nothing the script could not do, got {answered}",
            row.case
        );
    }
}
