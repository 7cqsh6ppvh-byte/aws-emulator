// SPDX-License-Identifier: CC0-1.0

//! The identity and the platform compatibility an SSM document read carries on the wire.
//!
//! The rules under test:
//!
//! 1. **Every read that carries a document's description reports the `DocumentId` Systems
//!    Manager assigned that document when it created it**: the create's own response, a
//!    describe of it (of any version selector), and the response of an update that appends
//!    a version all report the one id, no two documents share one, and a document deleted
//!    and created again under the same name is a new document with a new id. The on-disk
//!    model declares no `DocumentId` member for any shape, so this member is RECORDED
//!    behaviour (corpus `simparity-wire-aws-v1`, fixtures `ssm-association-create-and-list`
//!    and `create-document-requires-name-grammar`): the corpus asserts the member's
//!    presence and shape, not a literal value, which is why nothing here pins the value
//!    itself — it is a service-assigned identifier, drawn per document.
//! 2. **`PlatformTypes` is always reported, as the platforms the document's own content
//!    declares its steps run on** — the union over its steps, in the modelled
//!    `PlatformType` order — which is an EMPTY list for content that declares no step at
//!    all and for content whose steps can run nowhere, rather than a missing member or the
//!    whole enum.
//!
//! Every case goes through the front door a client uses — `POST /` with
//! `X-Amz-Target: AmazonSSM.<Operation>` and an `awsJson1_1` body, dispatched by the
//! multi-service router — through the crate's one test harness (`all/parameter_store.rs`),
//! so every read follows the write it must report and nothing reaches into the state struct.
//!
//! The table's rows differ along what the rules generalise over: the document type, the
//! format the content is written in, the schema generation its steps are declared in, the
//! plugin each step runs, the precondition narrowing it, and whether the content declares a
//! step at all.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::parameter_store::{call, router};

/// One row: a document form, and the platforms every read of it must report.
struct Document<'a> {
    case: &'a str,
    name: &'a str,
    document_type: &'a str,
    format: &'a str,
    content: &'a str,
    platforms: &'a [&'a str],
}

/// A document Systems Manager publishes (`crate::state::PUBLISHED_DOCUMENTS`), which is
/// read through the same projection as one a caller created.
const PUBLISHED_DOCUMENT: &str = "AWS-RunShellScript";

/// Every read of a document reports the id its create assigned, and the platforms its own
/// content declares — the member present and empty when the content declares no step.
#[tokio::test]
async fn every_document_read_reports_its_id_and_its_declared_platforms() {
    let router = router();
    let rows: &[Document<'_>] = &[
        Document {
            case: "a command document whose shell step runs on the Unix platforms",
            name: "WireShellCommand",
            document_type: "Command",
            format: "JSON",
            content: r#"{"schemaVersion":"2.2","description":"shell",
                "mainSteps":[{"name":"run","action":"aws:runShellScript",
                "inputs":{"runCommand":["echo hi"]}}]}"#,
            platforms: &["Linux", "MacOS"],
        },
        Document {
            case: "a command document narrowed to Windows by its plugin",
            name: "WirePowerShellCommand",
            document_type: "Command",
            format: "JSON",
            content: r#"{"schemaVersion":"2.2","description":"powershell",
                "mainSteps":[{"name":"run","action":"aws:runPowerShellScript",
                "inputs":{"runCommand":["Write-Host hi"]}}]}"#,
            platforms: &["Windows"],
        },
        Document {
            case: "a command document narrowed further by a platform precondition",
            name: "WireNarrowedCommand",
            document_type: "Command",
            format: "YAML",
            content: "schemaVersion: '2.2'\ndescription: narrowed\nmainSteps:\n  \
                      - name: run\n    action: 'aws:runShellScript'\n    precondition:\n      \
                      StringEquals: [platformType, MacOS]\n    inputs:\n      \
                      runCommand: ['echo hi']\n",
            platforms: &["MacOS"],
        },
        Document {
            case: "a schema 1.2 document, whose steps are its runtimeConfig plugins",
            name: "WireLegacyCommand",
            document_type: "Command",
            format: "JSON",
            content: r#"{"schemaVersion":"1.2","description":"legacy",
                "runtimeConfig":{"aws:runShellScript":{"properties":[]}}}"#,
            platforms: &["Linux", "MacOS"],
        },
        Document {
            case: "an Automation runbook, whose actions run in the service",
            name: "WireRunbook",
            document_type: "Automation",
            format: "JSON",
            content: r#"{"schemaVersion":"0.3","description":"runbook",
                "mainSteps":[{"name":"sleep","action":"aws:sleep",
                "inputs":{"Duration":"PT0S"}}]}"#,
            platforms: &["Windows", "Linux", "MacOS"],
        },
        Document {
            case: "a session document, whose content declares no step",
            name: "WireSession",
            document_type: "Session",
            format: "JSON",
            content: r#"{"schemaVersion":"1.0","description":"session",
                "sessionType":"Standard_Stream"}"#,
            platforms: &[],
        },
        Document {
            case: "an AppConfig configuration, which declares no step and no schema version",
            name: "WireAppConfig",
            document_type: "ApplicationConfiguration",
            format: "JSON",
            content: r#"{"flags":{"newCheckout":{"enabled":true}}}"#,
            platforms: &[],
        },
        Document {
            case: "a change calendar entry, which carries no document tree at all",
            name: "WireCalendar",
            document_type: "ChangeCalendar",
            format: "TEXT",
            content: "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nSUMMARY:window\r\nEND:VCALENDAR",
            platforms: &[],
        },
    ];

    // Every id this suite has seen, so no two documents share one.
    let mut ids: Vec<String> = Vec::new();
    for row in rows {
        let case = row.case;
        let created = create_ok(
            &router,
            case,
            &json!({
                "Name": row.name,
                "Content": row.content,
                "DocumentType": row.document_type,
                "DocumentFormat": row.format,
            }),
        )
        .await;
        let id = document_id(case, "the create", &created);
        assert!(
            !ids.contains(&id),
            "case {case:?}: {id} is already another document's id, got {ids:?}"
        );
        ids.push(id.clone());

        // Every read of the document: a describe with no selector, a describe of the
        // version the create minted, and the update that appends the next one.
        let described = describe_ok(&router, case, &json!({ "Name": row.name })).await;
        let by_version =
            describe_ok(&router, case, &json!({ "Name": row.name, "DocumentVersion": "1" })).await;
        // The update supplies content that differs from the version the create minted —
        // an update repeating a version's own metadata and content is refused
        // `DuplicateDocumentContent` — while declaring the same steps, so the platforms it
        // reports are the row's.
        let (status, response) = call(
            &router,
            "UpdateDocument",
            &json!({
                "Name": row.name,
                "Content": format!("{}\n", row.content),
                "DocumentFormat": row.format,
                "VersionName": "second",
                "DisplayName": "updated",
            }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: UpdateDocument must succeed, got {status} {response}"
        );
        let updated = response["DocumentDescription"].clone();

        for (read, reported) in [
            ("the create", &created),
            ("a describe", &described),
            ("a describe of version 1", &by_version),
            ("the update", &updated),
        ] {
            assert_eq!(
                document_id(case, read, reported),
                id,
                "case {case:?}: {read} must report the id the create assigned ({id}), got \
                 {reported}"
            );
            assert_eq!(
                reported["PlatformTypes"],
                json!(row.platforms),
                "case {case:?}: {read} must report PlatformTypes {:?}, got {reported}",
                row.platforms
            );
        }
    }

    // A document Systems Manager publishes is read through the same projection: it reports
    // an id of its own, which is stable across reads and is no created document's id.
    let first = describe_ok(
        &router,
        "the published document",
        &json!({ "Name": PUBLISHED_DOCUMENT }),
    )
    .await;
    let second = describe_ok(
        &router,
        "the published document again",
        &json!({ "Name": PUBLISHED_DOCUMENT }),
    )
    .await;
    let published = document_id("the published document", "a describe", &first);
    assert_eq!(
        document_id("the published document", "a second describe", &second),
        published,
        "case the published document: two reads must report one id, got {second}"
    );
    assert!(
        !ids.contains(&published),
        "case the published document: its id must differ from every created one, got {ids:?}"
    );

    // A document deleted and created again under the same name is a NEW document, so the
    // id the second create assigns is not the one the first did.
    let name = rows[0].name;
    let (status, response) = call(&router, "DeleteDocument", &json!({ "Name": name })).await;
    assert_eq!(
        status, 200,
        "case a recreated document: DeleteDocument must succeed, got {status} {response}"
    );
    let recreated = create_ok(
        &router,
        "a recreated document",
        &json!({
            "Name": name,
            "Content": rows[0].content,
            "DocumentType": rows[0].document_type,
            "DocumentFormat": rows[0].format,
        }),
    )
    .await;
    let recreated_id = document_id("a recreated document", "the create", &recreated);
    assert!(
        !ids.contains(&recreated_id),
        "case a recreated document: a new document gets a new id, got {recreated_id} among \
         {ids:?}"
    );
}

/// The `DocumentId` of a reported description, failing the case when the read carries none.
fn document_id(case: &str, read: &str, reported: &Value) -> String {
    reported["DocumentId"]
        .as_str()
        .filter(|id| !id.is_empty())
        .unwrap_or_else(|| {
            panic!("case {case:?}: {read} must report a DocumentId, got {reported}")
        })
        .to_string()
}

/// `CreateDocument`, asserting it succeeded, and returning its `DocumentDescription`.
async fn create_ok(router: &MultiServiceRouter, case: &str, body: &Value) -> Value {
    let (status, response) = call(router, "CreateDocument", body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateDocument {body} must succeed, got {status} {response}"
    );
    response["DocumentDescription"].clone()
}

/// `DescribeDocument`'s `Document`, asserting the read succeeded.
async fn describe_ok(router: &MultiServiceRouter, case: &str, body: &Value) -> Value {
    let (status, response) = call(router, "DescribeDocument", body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribeDocument {body} must succeed, got {status} {response}"
    );
    response["Document"].clone()
}
