// SPDX-License-Identifier: CC0-1.0

//! A document's `CreatedDate` is the instant the DOCUMENT was created.
//!
//! RULE: every read that reports a document's `CreatedDate` reports "the date when the
//! document was created" (`smithy_query(query="doc", shape="DocumentDescription",
//! member="CreatedDate")`, and the same member of `DocumentIdentifier`,
//! `DocumentVersionInfo` and `GetDocumentResult`, each documented as the date the document
//! was created) — one instant, the create's own. Adding versions to a document, and moving
//! which version is the default, leave it where the create put it, so a client that keys or
//! sorts documents by `CreatedDate` never sees the value move.
//!
//! The rows span what the rule generalises over: how many versions the document holds, which
//! version is the DEFAULT, the format the document is authored in, and which read reports the
//! date (`ListDocuments`, `DescribeDocument` with no selector and with each version number,
//! `ListDocumentVersions`, `GetDocument`).
//!
//! Every case goes through the front door a client uses — the shared harness in
//! `all/parameter_store.rs` dispatches `POST /` with `X-Amz-Target: AmazonSSM.<Operation>`
//! through the multi-service router — so nothing reaches into the state struct and every read
//! follows a write.

use std::collections::BTreeMap;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::parameter_store::{call, router};

/// A JSON `Command` document whose content carries the description a row names, so two
/// versions differ in content without differing in anything else.
fn command_json(description: &str) -> String {
    format!(
        r#"{{
  "schemaVersion": "2.2",
  "description": "{description}",
  "mainSteps": [
    {{
      "action": "aws:runShellScript",
      "name": "runShell",
      "inputs": {{ "runCommand": ["echo hi"] }}
    }}
  ]
}}"#
    )
}

/// A YAML `Automation` document, parameterised the same way, so a row can span the format a
/// document is authored in.
fn automation_yaml(description: &str) -> String {
    format!(
        r#"schemaVersion: '0.3'
description: {description}
assumeRole: '{{{{ AutomationAssumeRole }}}}'
parameters:
  AutomationAssumeRole:
    type: String
mainSteps:
  - name: putBucketLogging
    action: 'aws:executeAwsApi'
    inputs:
      Service: s3
      Api: PutBucketLogging
"#
    )
}

/// The `CreatedDate` a read reports, as the wire carries it (epoch seconds).
fn created_date(case: &str, reported: &Value) -> f64 {
    reported["CreatedDate"].as_f64().unwrap_or_else(|| {
        panic!("case {case}: expected a CreatedDate, got {reported}")
    })
}

/// Call `operation`, asserting it succeeded, and answer its response.
async fn ok(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    let (status, response) = call(router, operation, body).await;
    assert_eq!(
        status, 200,
        "case {case}: {operation} must succeed, got {status} {response}"
    );
    response
}

/// One row of the table: a document, how it is authored, and how many versions it gains.
struct Row<'a> {
    case: &'a str,
    name: &'a str,
    /// The document type the create states.
    document_type: &'a str,
    /// The format the content is authored in.
    document_format: &'a str,
    /// The content of each version, the first being the create's.
    contents: Vec<String>,
    /// The version the document's DEFAULT is moved to after the updates, or `None` to leave
    /// the default where the create put it.
    default_version: Option<&'a str>,
}

/// Every read of a document reports the one instant the document was created at, however
/// many versions it holds and whichever of them a read selects.
#[tokio::test]
async fn every_read_reports_the_instant_the_document_was_created() {
    let router = router();
    let rows = vec![
        Row {
            case: "a one-version command document",
            name: "sim2real-created-one-version",
            document_type: "Command",
            document_format: "JSON",
            contents: vec![command_json("the only version")],
            default_version: None,
        },
        Row {
            case: "a command document whose default moves to its second version",
            name: "sim2real-created-default-moved",
            document_type: "Command",
            document_format: "JSON",
            contents: vec![command_json("the first"), command_json("the second")],
            default_version: Some("2"),
        },
        Row {
            case: "a command document with three versions, the default left at the first",
            name: "sim2real-created-three-versions",
            document_type: "Command",
            document_format: "JSON",
            contents: vec![
                command_json("the first"),
                command_json("the second"),
                command_json("the third"),
            ],
            default_version: None,
        },
        Row {
            case: "a YAML automation document whose default moves to its third version",
            name: "sim2real-created-yaml",
            document_type: "Automation",
            document_format: "YAML",
            contents: vec![
                automation_yaml("the first"),
                automation_yaml("the second"),
                automation_yaml("the third"),
            ],
            default_version: Some("3"),
        },
    ];

    for row in &rows {
        let (first, updates) = row
            .contents
            .split_first()
            .unwrap_or_else(|| panic!("case {}: a row carries a first version", row.case));
        let created = ok(
            &router,
            row.case,
            "CreateDocument",
            &json!({
                "Name": row.name,
                "Content": first,
                "DocumentType": row.document_type,
                "DocumentFormat": row.document_format,
            }),
        )
        .await;
        // The instant the create reported, which every later read must still report.
        let at_create = created_date(row.case, &created["DocumentDescription"]);

        for (number, content) in updates.iter().enumerate() {
            let case = format!("{}: update {}", row.case, number + 2);
            ok(
                &router,
                &case,
                "UpdateDocument",
                &json!({
                    "Name": row.name,
                    "Content": content,
                    "DocumentFormat": row.document_format,
                    "DocumentVersion": "$LATEST",
                }),
            )
            .await;
        }
        if let Some(default_version) = row.default_version {
            ok(
                &router,
                row.case,
                "UpdateDocumentDefaultVersion",
                &json!({ "Name": row.name, "DocumentVersion": default_version }),
            )
            .await;
        }

        // Every read of the document, each keyed by how it was asked for.
        let mut reported: BTreeMap<String, f64> = BTreeMap::new();

        let listed = ok(
            &router,
            row.case,
            "ListDocuments",
            &json!({
                "Filters": [{ "Key": "Name", "Values": [row.name] }]
            }),
        )
        .await;
        let identifiers = listed["DocumentIdentifiers"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        assert_eq!(
            identifiers.len(),
            1,
            "case {}: the listing reports the one document of that name, got {listed}",
            row.case
        );
        reported.insert("listed".to_string(), created_date(row.case, &identifiers[0]));

        let described = ok(
            &router,
            row.case,
            "DescribeDocument",
            &json!({ "Name": row.name }),
        )
        .await;
        reported.insert(
            "described".to_string(),
            created_date(row.case, &described["Document"]),
        );

        for number in 1..=row.contents.len() {
            let selector = number.to_string();
            let described = ok(
                &router,
                row.case,
                "DescribeDocument",
                &json!({ "Name": row.name, "DocumentVersion": selector }),
            )
            .await;
            reported.insert(
                format!("version {selector}"),
                created_date(row.case, &described["Document"]),
            );

            let got = ok(
                &router,
                row.case,
                "GetDocument",
                &json!({ "Name": row.name, "DocumentVersion": selector }),
            )
            .await;
            reported.insert(
                format!("read version {selector}"),
                created_date(row.case, &got),
            );
        }

        let versions = ok(
            &router,
            row.case,
            "ListDocumentVersions",
            &json!({ "Name": row.name }),
        )
        .await;
        for version in versions["DocumentVersions"]
            .as_array()
            .cloned()
            .unwrap_or_default()
        {
            let number = version["DocumentVersion"].as_str().unwrap_or("?").to_string();
            reported.insert(
                format!("listed version {number}"),
                created_date(row.case, &version),
            );
        }

        for (read, date) in &reported {
            assert_eq!(
                *date, at_create,
                "case {}: {read} reports the instant the document was created ({at_create}), \
                 got {date} — every read of the document reports one date: {reported:?}",
                row.case
            );
        }
    }
}
