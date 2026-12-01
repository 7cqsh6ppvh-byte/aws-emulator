// SPDX-License-Identifier: CC0-1.0

//! What a document READ projects beyond the members a create echoed back: the schema
//! version, the platform compatibility, the required documents, the classification and
//! whether the content was validated.
//!
//! The rules under test:
//!
//! 1. `SchemaVersion` is always reported — the schema version the content DECLARES, or the
//!    EMPTY one for content that declares none (a document type that carries no Systems
//!    Manager schema, or `TEXT` content with no document tree at all).
//! 2. `PlatformTypes` is the platforms the document is compatible with: the union over the
//!    platforms its steps run on, or — for content that declares no step — the ones its TYPE
//!    leaves it compatible with, which is NO platform for a type that runs nothing (a
//!    configuration, its schema, a calendar, a template, an approval policy) and so no
//!    member at all rather than the whole enum.
//! 3. `Requires` names each required document by its NAME — whichever of the two spellings
//!    the member admits the request used — and by the version the requirement is against,
//!    which is the version in force for the required document when the request named none.
//! 4. `Category` and `CategoryEnum` are one classification spelled twice — the words Systems
//!    Manager words it with and the enum value — read from the catalogue's own categories
//!    for a document Systems Manager publishes, and empty for one a caller created.
//! 5. `GetDocument` reports `AllowInvalidContent`: every version this service registers had
//!    its content validated before the document was minted, so the flag is `false`.
//!
//! Every rule is asserted of every read that reports the member, so two reads of one
//! document cannot disagree: the create's own response, `DescribeDocument`, `GetDocument`
//! and `ListDocuments`.
//!
//! Every case goes through the front door a client uses — the shared harness in
//! `all/parameter_store.rs` dispatches `POST /` with `X-Amz-Target: AmazonSSM.<Operation>`
//! through the multi-service router — so a response that is not computed from persisted
//! state cannot pass.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::parameter_store::{call, router, ACCOUNT, REGION};

/// The `PlatformType` values the model's enum declares, in the order it declares them
/// (`smithy_query(query="shape", shape="PlatformType")`).
const PLATFORM_TYPES: &[&str] = &["Windows", "Linux", "MacOS"];

/// `CreateDocument` with `body`, asserting it succeeded, and returning the
/// `DocumentDescription` it reported.
async fn create_ok(router: &MultiServiceRouter, case: &str, body: &Value) -> Value {
    let (status, response) = call(router, "CreateDocument", body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateDocument must succeed, got {status} {response}"
    );
    response["DocumentDescription"].clone()
}

/// `DescribeDocument`'s `Document` for `name`, asserting the read succeeded.
async fn describe_ok(router: &MultiServiceRouter, case: &str, name: &str) -> Value {
    let (status, response) = call(router, "DescribeDocument", &json!({ "Name": name })).await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribeDocument {name} must succeed, got {status} {response}"
    );
    response["Document"].clone()
}

/// `GetDocument` for `name`, asserting the read succeeded.
async fn get_ok(router: &MultiServiceRouter, case: &str, name: &str) -> Value {
    let (status, response) = call(router, "GetDocument", &json!({ "Name": name })).await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetDocument {name} must succeed, got {status} {response}"
    );
    response
}

/// The one `DocumentIdentifiers` entry a listing filtered to the exact name `name` reports.
///
/// The filter's values are name PREFIXES, so the entry is picked out of the page by name
/// rather than trusted to be the only one.
async fn listed_ok(router: &MultiServiceRouter, case: &str, name: &str) -> Value {
    let (status, response) = call(
        router,
        "ListDocuments",
        &json!({ "Filters": [{ "Key": "Name", "Values": [name] }] }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: ListDocuments must succeed, got {status} {response}"
    );
    response["DocumentIdentifiers"]
        .as_array()
        .and_then(|entries| {
            entries
                .iter()
                .find(|entry| entry["Name"] == json!(name))
                .cloned()
        })
        .unwrap_or_else(|| panic!("case {case:?}: the listing must report {name}, got {response}"))
}

/// The string list `member` of `reported`, or an empty list when the member is absent.
fn string_list(reported: &Value, member: &str) -> Vec<String> {
    reported[member]
        .as_array()
        .map(|values| {
            values
                .iter()
                .map(|value| value.as_str().unwrap_or_default().to_string())
                .collect()
        })
        .unwrap_or_default()
}

/// One projection row: a document form, and the schema version and platforms every read of
/// it must report.
struct Projected<'a> {
    case: &'a str,
    name: &'a str,
    document_type: &'a str,
    format: &'a str,
    content: &'a str,
    schema_version: &'a str,
    platforms: &'a [&'a str],
}

/// RULE: `SchemaVersion` is the schema version the content declares and the empty one for
/// content that declares none, and `PlatformTypes` is what the content's steps declare — or,
/// for content with no step, what the document's TYPE leaves it compatible with: every
/// modelled platform for a type Systems Manager runs, and none for a type that runs nothing.
///
/// The rows differ along what the rule generalises over: the document type (one of each kind
/// — a command document, a runbook, a session document, an AppConfig configuration and its
/// schema, a conformance-pack template, a change calendar), the plugin its steps run, the
/// precondition narrowing them, the schema version the content declares and the format it is
/// written in. Each row is asserted of the create's own response, of a describe and of a
/// listing.
#[tokio::test]
async fn the_schema_version_and_platforms_are_read_off_the_content_and_the_type() {
    let router = router();
    let rows: &[Projected<'_>] = &[
        Projected {
            case: "a command document whose shell step runs on the Unix platforms",
            name: "ProjectionShellCommand",
            document_type: "Command",
            format: "JSON",
            content: r#"{"schemaVersion":"2.2","description":"shell",
                "mainSteps":[{"name":"run","action":"aws:runShellScript",
                "inputs":{"runCommand":["echo hi"]}}]}"#,
            schema_version: "2.2",
            platforms: &["Linux", "MacOS"],
        },
        Projected {
            case: "a command document whose PowerShell step runs on Windows",
            name: "ProjectionPowerShellCommand",
            document_type: "Command",
            format: "JSON",
            content: r#"{"schemaVersion":"2.2","description":"powershell",
                "mainSteps":[{"name":"run","action":"aws:runPowerShellScript",
                "inputs":{"runCommand":["Write-Host hi"]}}]}"#,
            schema_version: "2.2",
            platforms: &["Windows"],
        },
        Projected {
            case: "a command document narrowed by a platform precondition",
            name: "ProjectionNarrowedCommand",
            document_type: "Command",
            format: "YAML",
            content: "schemaVersion: '2.2'\ndescription: narrowed\nmainSteps:\n  \
                      - name: run\n    action: 'aws:runShellScript'\n    precondition:\n      \
                      StringEquals: [platformType, MacOS]\n    inputs:\n      \
                      runCommand: ['echo hi']\n",
            schema_version: "2.2",
            platforms: &["MacOS"],
        },
        Projected {
            case: "an Automation runbook, whose actions run in the service",
            name: "ProjectionRunbook",
            document_type: "Automation",
            format: "JSON",
            content: r#"{"schemaVersion":"0.3","description":"runbook",
                "mainSteps":[{"name":"sleep","action":"aws:sleep",
                "inputs":{"Duration":"PT0S"}}]}"#,
            schema_version: "0.3",
            platforms: PLATFORM_TYPES,
        },
        Projected {
            case: "a session document, which declares no step",
            name: "ProjectionSession",
            document_type: "Session",
            format: "JSON",
            content: r#"{"schemaVersion":"1.0","description":"session",
                "sessionType":"Standard_Stream"}"#,
            schema_version: "1.0",
            platforms: PLATFORM_TYPES,
        },
        Projected {
            case: "an AppConfig configuration, whose content declares no schema version",
            name: "ProjectionAppConfig",
            document_type: "ApplicationConfiguration",
            format: "JSON",
            content: r#"{"flags":{"newCheckout":{"enabled":true}}}"#,
            schema_version: "",
            platforms: &[],
        },
        Projected {
            case: "an AppConfig configuration schema",
            name: "ProjectionAppConfigSchema",
            document_type: "ApplicationConfigurationSchema",
            format: "JSON",
            content: r#"{"$schema":"http://json-schema.org/draft-07/schema#",
                "description":"a configuration schema","type":"object"}"#,
            schema_version: "",
            platforms: &[],
        },
        Projected {
            case: "a conformance-pack template, which runs nothing",
            name: "ProjectionConformancePack",
            document_type: "ConformancePackTemplate",
            format: "YAML",
            content: "Resources:\n  Rule:\n    Type: 'AWS::Config::ConfigRule'\n",
            schema_version: "",
            platforms: &[],
        },
        Projected {
            case: "a change calendar entry, which carries no document tree",
            name: "ProjectionCalendar",
            document_type: "ChangeCalendar",
            format: "TEXT",
            content: "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nSUMMARY:window\r\nEND:VCALENDAR",
            schema_version: "",
            platforms: &[],
        },
    ];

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
        let described = describe_ok(&router, case, row.name).await;
        let listed = listed_ok(&router, case, row.name).await;
        for (read, reported) in [
            ("the create", &created),
            ("a describe", &described),
            ("a listing", &listed),
        ] {
            assert_eq!(
                reported["SchemaVersion"],
                json!(row.schema_version),
                "case {case:?}: {read} must report SchemaVersion {:?}, got {reported}",
                row.schema_version
            );
            assert_eq!(
                string_list(reported, "PlatformTypes"),
                row.platforms,
                "case {case:?}: {read} must report PlatformTypes {:?}, got {reported}",
                row.platforms
            );
            if row.platforms.is_empty() {
                assert!(
                    reported["PlatformTypes"].is_null(),
                    "case {case:?}: {read} must carry no PlatformTypes member at all, got \
                     {reported}"
                );
            }
        }
    }
}

/// RULE: the documents a document requires are recorded by the NAME of each required
/// document — the ARN spelling the member admits resolves to the same document and is
/// reported by its name — and by the version the requirement is against, which is the
/// version in force for the required document when the request named none; the whole list
/// is reported alike by the create's own response, by a describe, by a get and by a listing.
///
/// The rows differ along the shape of the submitted list: one entry named by its plain
/// document name, one named by the ARN spelling the member's `DocumentARN` target admits,
/// one carrying a require type beside the version, one naming NO version (so the version in
/// force is filled in), one naming a required document that does not exist (so there is no
/// version to fill in), one naming an ARN of another Region (which names no document of this
/// endpoint) and two entries, so an entry's position in the list is not what is being
/// reported.
#[tokio::test]
async fn a_required_document_is_recorded_by_its_name_and_version() {
    let router = router();
    let schema = r#"{"$schema":"http://json-schema.org/draft-07/schema#","type":"object"}"#;
    let configuration = r#"{"flags":{"checkout":{"enabled":false}}}"#;
    // The required documents the rows name, created first so each row's create names
    // documents this account holds.
    for name in ["RequiredSchemaOne", "RequiredSchemaTwo"] {
        create_ok(
            &router,
            "the required schema",
            &json!({
                "Name": name,
                "Content": schema,
                "DocumentType": "ApplicationConfigurationSchema",
            }),
        )
        .await;
    }
    // (case, the document created, the `Requires` list submitted, the list every read
    // reports)
    let rows: &[(&str, &str, Value, Value)] = &[
        (
            "one entry named by its document name",
            "RequiresPlainName",
            json!([{ "Name": "RequiredSchemaOne", "Version": "1" }]),
            json!([{ "Name": "RequiredSchemaOne", "Version": "1" }]),
        ),
        (
            "one entry named by the ARN spelling the member admits",
            "RequiresArnName",
            json!([{
                "Name": format!("arn:aws:ssm:{REGION}:{ACCOUNT}:document/RequiredSchemaOne"),
                "Version": "1",
            }]),
            json!([{ "Name": "RequiredSchemaOne", "Version": "1" }]),
        ),
        (
            "one entry named by an ARN of another Region, which names no document here",
            "RequiresForeignArn",
            json!([{
                "Name": format!("arn:aws:ssm:eu-west-3:{ACCOUNT}:document/RequiredSchemaOne"),
                "Version": "1",
            }]),
            json!([{
                "Name": format!("arn:aws:ssm:eu-west-3:{ACCOUNT}:document/RequiredSchemaOne"),
                "Version": "1",
            }]),
        ),
        (
            "one entry carrying a require type beside the version",
            "RequiresWithType",
            json!([{
                "Name": "RequiredSchemaOne",
                "Version": "1",
                "RequireType": "ApplicationConfigurationSchema",
            }]),
            json!([{
                "Name": "RequiredSchemaOne",
                "Version": "1",
                "RequireType": "ApplicationConfigurationSchema",
            }]),
        ),
        (
            "an entry naming no version, whose required document is at version 1",
            "RequiresNoVersion",
            json!([{ "Name": "RequiredSchemaOne" }]),
            json!([{ "Name": "RequiredSchemaOne", "Version": "1" }]),
        ),
        (
            "an entry naming no version, whose required document does not exist",
            "RequiresUnknownDocument",
            json!([{ "Name": "RequiredSchemaMissing" }]),
            json!([{ "Name": "RequiredSchemaMissing" }]),
        ),
        (
            "two entries",
            "RequiresTwoEntries",
            json!([
                { "Name": "RequiredSchemaOne", "Version": "1" },
                { "Name": "RequiredSchemaTwo" },
            ]),
            json!([
                { "Name": "RequiredSchemaOne", "Version": "1" },
                { "Name": "RequiredSchemaTwo", "Version": "1" },
            ]),
        ),
    ];

    for (case, name, requires, expected) in rows {
        let created = create_ok(
            &router,
            case,
            &json!({
                "Name": name,
                "Content": configuration,
                "DocumentType": "ApplicationConfiguration",
                "Requires": requires,
            }),
        )
        .await;
        let described = describe_ok(&router, case, name).await;
        let fetched = get_ok(&router, case, name).await;
        let listed = listed_ok(&router, case, name).await;
        for (read, reported) in [
            ("the create", &created),
            ("a describe", &described),
            ("a get", &fetched),
            ("a listing", &listed),
        ] {
            assert_eq!(
                reported["Requires"], *expected,
                "case {case:?}: {read} must report the Requires list {expected}, got {reported}"
            );
        }
    }

    // The version filled in is the one in force for the required document, not the number
    // 1: an update moves the required document's default version, and a requirement
    // recorded after it names THAT version.
    let (status, response) = call(
        &router,
        "UpdateDocument",
        &json!({
            "Name": "RequiredSchemaOne",
            "Content": r#"{"$schema":"http://json-schema.org/draft-07/schema#",
                "type":"object","title":"the second revision"}"#,
            "DocumentVersion": "$LATEST",
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case the required document's second version: UpdateDocument must succeed, got \
         {status} {response}"
    );
    let (status, response) = call(
        &router,
        "UpdateDocumentDefaultVersion",
        &json!({ "Name": "RequiredSchemaOne", "DocumentVersion": "2" }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case the required document's second version: UpdateDocumentDefaultVersion must \
         succeed, got {status} {response}"
    );
    let case = "a requirement recorded after the required document moved its default version";
    let created = create_ok(
        &router,
        case,
        &json!({
            "Name": "RequiresMovedDefault",
            "Content": configuration,
            "DocumentType": "ApplicationConfiguration",
            "Requires": [{ "Name": "RequiredSchemaOne" }],
        }),
    )
    .await;
    assert_eq!(
        created["Requires"],
        json!([{ "Name": "RequiredSchemaOne", "Version": "2" }]),
        "case {case:?}: the version in force for the required document is the one recorded, \
         got {created}"
    );
}

/// RULE: `GetDocument` reports whether the version's content was registered without being
/// validated. Every version this service registers has had its content read and held to the
/// schema it declares before the document was minted, so the flag is `false` for every
/// document and every version of it.
///
/// The rows differ along the document type and the format the content is written in, and
/// each is read at the version the create minted AND at the version an update appended, so
/// the flag is not reported for the first version alone.
#[tokio::test]
async fn a_read_reports_that_the_content_was_validated() {
    let router = router();
    // (case, name, document type, format, content, the updated content)
    let rows: &[(&str, &str, &str, &str, &str, &str)] = &[
        (
            "a JSON command document",
            "ValidatedCommand",
            "Command",
            "JSON",
            r#"{"schemaVersion":"2.2","description":"one","mainSteps":[{"name":"run",
                "action":"aws:runShellScript","inputs":{"runCommand":["echo one"]}}]}"#,
            r#"{"schemaVersion":"2.2","description":"two","mainSteps":[{"name":"run",
                "action":"aws:runShellScript","inputs":{"runCommand":["echo two"]}}]}"#,
        ),
        (
            "a YAML Automation runbook",
            "ValidatedRunbook",
            "Automation",
            "YAML",
            "schemaVersion: '0.3'\ndescription: one\nmainSteps:\n  - name: sleep\n    \
             action: 'aws:sleep'\n    inputs:\n      Duration: PT0S\n",
            "schemaVersion: '0.3'\ndescription: two\nmainSteps:\n  - name: sleep\n    \
             action: 'aws:sleep'\n    inputs:\n      Duration: PT0S\n",
        ),
        (
            "an AppConfig configuration, whose content declares no schema",
            "ValidatedAppConfig",
            "ApplicationConfiguration",
            "JSON",
            r#"{"flags":{"one":{"enabled":true}}}"#,
            r#"{"flags":{"two":{"enabled":true}}}"#,
        ),
    ];

    for (case, name, document_type, format, content, updated) in rows {
        create_ok(
            &router,
            case,
            &json!({
                "Name": name,
                "Content": content,
                "DocumentType": document_type,
                "DocumentFormat": format,
            }),
        )
        .await;
        let (status, response) = call(
            &router,
            "UpdateDocument",
            &json!({
                "Name": name,
                "Content": updated,
                "DocumentFormat": format,
                "DocumentVersion": "$LATEST",
            }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: UpdateDocument must succeed, got {status} {response}"
        );
        for version in ["1", "2"] {
            let (status, read) = call(
                &router,
                "GetDocument",
                &json!({ "Name": name, "DocumentVersion": version }),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: GetDocument version {version} must succeed, got {status} {read}"
            );
            assert_eq!(
                read["AllowInvalidContent"],
                json!(false),
                "case {case:?}: version {version} was registered with its content validated, \
                 got {read}"
            );
        }
    }
}

/// RULE: a document's classification is reported as both of its spellings — `CategoryEnum`,
/// the value that identifies the category, and `Category`, the words Systems Manager words
/// it with — from the categories the catalogue publishes the document under; a listing
/// reports the same enum values as the document's categories. A document nothing classified
/// carries none, which a describe reports as two empty lists and a listing as no member.
///
/// The rows differ along the number of categories the document carries (two, one and none)
/// and along who owns it (a published runbook, a published command document and a document
/// this account created), so the rule is asserted of the catalogue rather than of the one
/// document a recorded unit read.
#[tokio::test]
async fn a_documents_categories_are_reported_in_both_spellings() {
    let router = router();
    // A document of this account, so the uncategorised case is a document a create minted.
    let created_name = "CategoryFreeCommand";
    create_ok(
        &router,
        "a document this account created",
        &json!({
            "Name": created_name,
            "Content": r#"{"schemaVersion":"2.2","description":"uncategorised",
                "mainSteps":[{"name":"run","action":"aws:runShellScript",
                "inputs":{"runCommand":["echo hi"]}}]}"#,
            "DocumentType": "Command",
        }),
    )
    .await;

    // (case, document name, the CategoryEnum values, the Category words)
    let rows: &[(&str, &str, &[&str], &[&str])] = &[
        (
            "a published runbook classified under two categories",
            "AWS-StopEC2Instance",
            &["InstanceManagement", "CostManagement"],
            &["Instance management", "Cost management"],
        ),
        (
            "a published runbook classified under one category",
            "AWS-ASGEnterStandby",
            &["InstanceManagement"],
            &["Instance management"],
        ),
        (
            "a published command document classified under one category",
            "AWS-ApplyAnsiblePlaybooks",
            &["ConfigurationManagement"],
            &["Configuration management"],
        ),
        (
            "a published document the catalogue classifies under none",
            "AWS-RunShellScript",
            &[],
            &[],
        ),
        (
            "a document this account created, which nothing classifies",
            created_name,
            &[],
            &[],
        ),
    ];

    for (case, name, category_enum, category) in rows {
        let described = describe_ok(&router, case, name).await;
        assert_eq!(
            string_list(&described, "CategoryEnum"),
            *category_enum,
            "case {case:?}: a describe must report CategoryEnum {category_enum:?}, got {described}"
        );
        assert_eq!(
            string_list(&described, "Category"),
            *category,
            "case {case:?}: a describe must report Category {category:?}, got {described}"
        );
        // A describe reports both members for every document, as the empty lists of a
        // document nothing classified where there is nothing to report.
        for member in ["Category", "CategoryEnum"] {
            assert!(
                described[member].is_array(),
                "case {case:?}: a describe reports {member} as a list, got {described}"
            );
        }

        let listed = listed_ok(&router, case, name).await;
        assert_eq!(
            string_list(&listed, "Categories"),
            *category_enum,
            "case {case:?}: a listing must report the same categories as the read \
             ({category_enum:?}), got {listed}"
        );
        if category_enum.is_empty() {
            assert!(
                listed["Categories"].is_null(),
                "case {case:?}: a listing carries no Categories member for an unclassified \
                 document, got {listed}"
            );
        }
    }
}
