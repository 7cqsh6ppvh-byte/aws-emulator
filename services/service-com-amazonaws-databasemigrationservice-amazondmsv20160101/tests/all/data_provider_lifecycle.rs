// SPDX-License-Identifier: CC0-1.0

//! `ModifyDataProvider` and `DeleteDataProvider` — the two operations addressed BY a
//! `DataProviderIdentifier`, over the real request path (`POST /` with `X-Amz-Target:
//! AmazonDMSv20160101.<Op>`).
//!
//! The rules under test:
//!
//! 1. A modify applies every member the request NAMES and leaves every member it does not
//!    name as the provider holds it; `Settings` is folded onto the stored document setting by
//!    setting, or replaces it when `ExactSettings` asks for the exact settings the call
//!    specifies, and the documented defaults are resolved onto the result either way. The
//!    answer is the provider as it stands after the call, which is what every later reading
//!    reports.
//! 2. A delete takes the provider off the account: the answer is the record it removed, a
//!    later describe no longer finds it, and the name it held can be taken again.
//! 3. An identifier that names no data provider of the account is refused with HTTP 400
//!    `ResourceNotFoundFault`, worded as the operation that answers it words that verdict.
//! 4. A provider a migration project of the account still names is neither modified nor
//!    deleted: both operations publish the requirement and answer the state fault they model.
//!
//! The rows span what the rules generalise over: which member a modify names (each alone,
//! several at once, none at all), which handle addresses the provider (its name or its ARN),
//! which engine's settings document the provider carries, and why the identifier resolves to
//! nothing (never created, or just deleted).

use serde_json::{json, Value};

use crate::migration_task_slice::{error_code, text, Emulator};

/// The error code every refusal in this suite that is not a modelled fault carries.
const INVALID_PARAMETER_VALUE: &str = "InvalidParameterValueException";

/// The modelled fault both operations answer an identifier that names nothing with.
const RESOURCE_NOT_FOUND: &str = "ResourceNotFoundFault";

/// The modelled fault both operations answer a provider a migration project holds with.
const INVALID_RESOURCE_STATE: &str = "InvalidResourceStateFault";

/// What `ModifyDataProvider` answers an identifier that names no data provider with: all
/// fixed text, naming the resource kind rather than the identifier the request carried.
const MODIFY_NOT_FOUND: &str =
    "DMS can't find the data provider. Check that it exists in your AWS Region or choose \
     another data provider.";

/// What `DeleteDataProvider` answers an identifier that names no data provider with: the
/// identifier the request carried inside AWS's fixed text.
fn delete_not_found(identifier: &str) -> String {
    format!(
        "DMS can't find the {identifier} data provider. Check that it exists in your AWS \
         Region or choose another data provider."
    )
}

/// A PostgreSQL data-provider settings document locating `host`.
fn postgres_settings(host: &str) -> Value {
    json!({
        "PostgreSqlSettings": {
            "ServerName": host,
            "Port": 5432,
            "DatabaseName": "sales",
            "SslMode": "verify-full",
        },
    })
}

/// Create a data provider named `name` carrying `settings` for `engine`, and answer the
/// provider the create reported.
async fn create(emulator: &Emulator, name: &str, engine: &str, settings: &Value) -> Value {
    emulator
        .ok(
            name,
            "CreateDataProvider",
            &json!({
                "DataProviderName": name,
                "Engine": engine,
                "Settings": settings,
                "Description": format!("the {name} data store"),
            }),
        )
        .await
        .pointer("/DataProvider")
        .cloned()
        .unwrap_or(Value::Null)
}

/// A PostgreSQL provider named `name`, as every row that does not vary the engine uses.
async fn postgres_provider(emulator: &Emulator, name: &str) -> Value {
    let settings = postgres_settings(&format!("{name}.data.example.com"));
    create(emulator, name, "postgres", &settings).await
}

/// The provider a describe narrowed to `identifier` reports, asserting that exactly one
/// matched.
async fn described(emulator: &Emulator, case: &str, identifier: &str) -> Value {
    let response = emulator
        .ok(
            case,
            "DescribeDataProviders",
            &json!({
                "Filters": [{ "Name": "data-provider-identifier", "Values": [identifier] }],
            }),
        )
        .await;
    let reported = response
        .pointer("/DataProviders")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    assert_eq!(
        reported.len(),
        1,
        "case {case:?}: expected the filter {identifier:?} to select exactly one provider, got \
         {response}"
    );
    reported[0].clone()
}

/// Assert that no data provider of the account answers to `identifier`, which the describe
/// reports as the resource it cannot find.
async fn assert_absent(emulator: &Emulator, case: &str, identifier: &str) {
    let (status, response) = emulator
        .call(
            "DescribeDataProviders",
            &json!({
                "Filters": [{ "Name": "data-provider-identifier", "Values": [identifier] }],
            }),
        )
        .await;
    assert_eq!(
        (status, error_code(&response).as_str()),
        (400, RESOURCE_NOT_FOUND),
        "case {case:?}: expected the describe to find no provider for {identifier:?}, got \
         {status} {response}"
    );
}

/// One modify the rule is asserted over: what the request names beside the identifier, and
/// the members the provider must report afterwards.
struct Row {
    /// What this row varies.
    case: &'static str,
    /// The members the request carries beside `DataProviderIdentifier`.
    asks: Value,
    /// The members the provider must report afterwards, folded onto what it reported before.
    expected: Value,
}

/// Every row: each member a modify can name on its own, several at once, and none at all.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a new description",
            asks: json!({ "Description": "the renamed data store" }),
            expected: json!({ "Description": "the renamed data store" }),
        },
        Row {
            case: "a new engine",
            asks: json!({ "Engine": "aurora-postgresql" }),
            expected: json!({ "Engine": "aurora-postgresql" }),
        },
        Row {
            case: "the provider made virtual",
            asks: json!({ "Virtual": true }),
            expected: json!({ "Virtual": true }),
        },
        Row {
            case: "the provider made not virtual",
            asks: json!({ "Virtual": false }),
            expected: json!({ "Virtual": false }),
        },
        Row {
            // A setting the call names takes the call's value; one it does not name keeps the
            // provider's.
            case: "one setting of the stored document, folded onto the rest",
            asks: json!({ "Settings": { "PostgreSqlSettings": { "Port": 6432 } } }),
            expected: json!({
                "Settings": {
                    "PostgreSqlSettings": {
                        "ServerName": "dp-modified.data.example.com",
                        "Port": 6432,
                        "DatabaseName": "sales",
                        "SslMode": "verify-full",
                    },
                },
            }),
        },
        Row {
            case: "the same fold, asked for explicitly",
            asks: json!({
                "ExactSettings": false,
                "Settings": { "PostgreSqlSettings": { "SslMode": "require" } },
            }),
            expected: json!({
                "Settings": {
                    "PostgreSqlSettings": {
                        "ServerName": "dp-modified.data.example.com",
                        "Port": 5432,
                        "DatabaseName": "sales",
                        "SslMode": "require",
                    },
                },
            }),
        },
        Row {
            // "replaces all existing data provider settings with the exact settings that you
            // specify in this call" — with the documented default of the member the call left
            // out resolved onto the result, as the create resolves it.
            case: "the exact settings the call specifies",
            asks: json!({
                "ExactSettings": true,
                "Settings": {
                    "PostgreSqlSettings": { "ServerName": "exact.data.example.com" },
                },
            }),
            expected: json!({
                "Settings": {
                    "PostgreSqlSettings": {
                        "ServerName": "exact.data.example.com",
                        "SslMode": "none",
                    },
                },
            }),
        },
        Row {
            // Another engine's document shares no setting name with the stored one, so it
            // replaces it whole.
            case: "another engine's settings document",
            asks: json!({
                "Engine": "mysql",
                "Settings": { "MySqlSettings": { "ServerName": "my.data.example.com" } },
            }),
            expected: json!({
                "Engine": "mysql",
                "Settings": {
                    "MySqlSettings": {
                        "ServerName": "my.data.example.com",
                        "SslMode": "none",
                    },
                },
            }),
        },
        Row {
            case: "several members at once",
            asks: json!({
                "Description": "everything at once",
                "Engine": "oracle",
                "Virtual": true,
                "ExactSettings": true,
                "Settings": {
                    "OracleSettings": {
                        "ServerName": "orcl.data.example.com",
                        "Port": 1521,
                        "SslMode": "verify-ca",
                    },
                },
            }),
            expected: json!({
                "Description": "everything at once",
                "Engine": "oracle",
                "Virtual": true,
                "Settings": {
                    "OracleSettings": {
                        "ServerName": "orcl.data.example.com",
                        "Port": 1521,
                        "SslMode": "verify-ca",
                    },
                },
            }),
        },
        Row {
            case: "nothing beside the identifier",
            asks: json!({}),
            expected: json!({}),
        },
    ]
}

#[tokio::test]
async fn a_modify_applies_every_member_it_names_and_leaves_what_it_does_not() {
    for row in rows() {
        // One account per row, so a row reads the provider the row created and nothing a
        // previous row left behind.
        let emulator = Emulator::new();
        let case = row.case;
        let before = postgres_provider(&emulator, "dp-modified").await;

        // The provider the modify must answer with: what it reported before, with every
        // member this row asks for replaced.
        let mut expected = before.clone();
        for (member, value) in row.expected.as_object().into_iter().flatten() {
            expected[member.clone()] = value.clone();
        }

        let mut body = json!({ "DataProviderIdentifier": "dp-modified" });
        for (member, value) in row.asks.as_object().into_iter().flatten() {
            body[member.clone()] = value.clone();
        }
        let modified = emulator
            .ok(case, "ModifyDataProvider", &body)
            .await
            .pointer("/DataProvider")
            .cloned()
            .unwrap_or(Value::Null);
        assert_eq!(
            modified, expected,
            "case {case:?}: expected the provider the modify left, got {modified}"
        );

        // Stored, not computed per answer: the reading reports the same record.
        let read = described(&emulator, case, "dp-modified").await;
        assert_eq!(
            read, expected,
            "case {case:?}: expected a later reading to report the modified provider, got {read}"
        );
    }
}

#[tokio::test]
async fn a_modify_can_rename_a_provider_and_cannot_take_a_name_another_holds() {
    let emulator = Emulator::new();
    let first = postgres_provider(&emulator, "dp-first").await;
    postgres_provider(&emulator, "dp-second").await;

    // Renamed, addressed by its ARN: the new name is what a later reading reports and what a
    // filter selects it by, and the old name names nothing.
    let arn = text(&first, "/DataProviderArn");
    let renamed = emulator
        .ok(
            "renamed by ARN",
            "ModifyDataProvider",
            &json!({ "DataProviderIdentifier": arn, "DataProviderName": "dp-renamed" }),
        )
        .await;
    assert_eq!(
        text(&renamed, "/DataProvider/DataProviderName"),
        "dp-renamed",
        "case \"renamed by ARN\": expected the new name, got {renamed}"
    );
    let read = described(&emulator, "renamed by ARN", "dp-renamed").await;
    assert_eq!(
        read,
        renamed
            .pointer("/DataProvider")
            .cloned()
            .unwrap_or(Value::Null),
        "case \"renamed by ARN\": expected the reading to report the renamed provider, got {read}"
    );
    assert_absent(&emulator, "the name the provider left", "dp-first").await;

    // A name another provider of the account holds is refused, with the sentence the create
    // answers for the same verdict; renaming a provider to the name it already carries is no
    // collision with itself.
    for (case, identifier, name, expected) in [
        (
            "a name another provider holds",
            "dp-renamed",
            "dp-second",
            Some("dp-second"),
        ),
        ("the name it already carries", "dp-renamed", "dp-renamed", None),
    ] {
        let body = json!({ "DataProviderIdentifier": identifier, "DataProviderName": name });
        let (status, response) = emulator.call("ModifyDataProvider", &body).await;
        match expected {
            Some(taken) => assert_eq!(
                (status, error_code(&response), text(&response, "/message")),
                (
                    400,
                    INVALID_PARAMETER_VALUE.to_string(),
                    format!(
                        "A data provider with the identifier {taken} already exists. Enter a \
                         different identifier."
                    )
                ),
                "case {case:?}: expected the rename to be refused, got {status} {response}"
            ),
            None => assert_eq!(
                status, 200,
                "case {case:?}: expected the rename to be accepted, got {status} {response}"
            ),
        }
    }
}

#[tokio::test]
async fn a_delete_takes_the_provider_off_the_account_and_releases_its_name() {
    let emulator = Emulator::new();

    // Three providers, so the delete is seen to take exactly one; one addressed by name and
    // one by ARN, the two handles an identifier resolves.
    let first = postgres_provider(&emulator, "dp-one").await;
    let second = postgres_provider(&emulator, "dp-two").await;
    let third = postgres_provider(&emulator, "dp-three").await;

    for (case, identifier, provider) in [
        ("deleted by name", "dp-two".to_string(), second.clone()),
        (
            "deleted by ARN",
            text(&third, "/DataProviderArn"),
            third.clone(),
        ),
    ] {
        let deleted = emulator
            .ok(
                case,
                "DeleteDataProvider",
                &json!({ "DataProviderIdentifier": identifier }),
            )
            .await;
        assert_eq!(
            deleted.pointer("/DataProvider"),
            Some(&provider),
            "case {case:?}: expected the delete to answer the provider it removed, got {deleted}"
        );
        assert_absent(&emulator, case, &identifier).await;

        // A second delete of the same provider is refused: it left the account.
        let (status, response) = emulator
            .call(
                "DeleteDataProvider",
                &json!({ "DataProviderIdentifier": identifier }),
            )
            .await;
        assert_eq!(
            (status, error_code(&response), text(&response, "/message")),
            (
                400,
                RESOURCE_NOT_FOUND.to_string(),
                delete_not_found(&identifier)
            ),
            "case {case:?}: expected the second delete to be refused, got {status} {response}"
        );
    }

    // The providers the account still holds are the ones nothing deleted.
    let remaining = emulator
        .ok("what the account holds", "DescribeDataProviders", &json!({}))
        .await;
    assert_eq!(
        remaining.pointer("/DataProviders"),
        Some(&json!([first])),
        "case \"what the account holds\": expected only the provider nothing deleted, got \
         {remaining}"
    );

    // The name a deleted provider held is free: a new provider can take it, and it is a
    // different resource.
    let again = postgres_provider(&emulator, "dp-two").await;
    assert_ne!(
        text(&again, "/DataProviderArn"),
        text(&second, "/DataProviderArn"),
        "case \"the released name\": expected a new provider rather than the deleted one"
    );
}

#[tokio::test]
async fn an_identifier_that_names_no_data_provider_is_refused_by_both_operations() {
    let emulator = Emulator::new();
    let held = postgres_provider(&emulator, "dp-held").await;
    let held_arn = text(&held, "/DataProviderArn");

    // The rows span why the identifier resolves to nothing: never created, written as an ARN
    // nothing was minted for, or the handle of a provider that has just left the account.
    let deleted = postgres_provider(&emulator, "dp-gone").await;
    let deleted_arn = text(&deleted, "/DataProviderArn");
    emulator
        .ok(
            "a provider to delete",
            "DeleteDataProvider",
            &json!({ "DataProviderIdentifier": "dp-gone" }),
        )
        .await;

    for (case, identifier) in [
        ("a name nobody holds", "dp-nobody-holds".to_string()),
        (
            "an ARN nothing was minted for",
            "arn:aws:dms:us-east-1:000000000000:data-provider:ABSENT".to_string(),
        ),
        ("the name of a deleted provider", "dp-gone".to_string()),
        ("the ARN of a deleted provider", deleted_arn.clone()),
    ] {
        let (status, response) = emulator
            .call(
                "ModifyDataProvider",
                &json!({
                    "DataProviderIdentifier": identifier,
                    "Description": "a provider that is not there",
                }),
            )
            .await;
        assert_eq!(
            (status, error_code(&response), text(&response, "/message")),
            (
                400,
                RESOURCE_NOT_FOUND.to_string(),
                MODIFY_NOT_FOUND.to_string()
            ),
            "case {case:?}: expected the modify to be refused, got {status} {response}"
        );

        let (status, response) = emulator
            .call(
                "DeleteDataProvider",
                &json!({ "DataProviderIdentifier": identifier }),
            )
            .await;
        assert_eq!(
            (status, error_code(&response), text(&response, "/message")),
            (
                400,
                RESOURCE_NOT_FOUND.to_string(),
                delete_not_found(&identifier)
            ),
            "case {case:?}: expected the delete to be refused, got {status} {response}"
        );
    }

    // A refused call changes nothing: the provider the account does hold is untouched.
    let read = described(&emulator, "the provider the account holds", &held_arn).await;
    assert_eq!(
        read, held,
        "expected the held provider to be unchanged by the refusals, got {read}"
    );
}

#[tokio::test]
async fn a_provider_a_migration_project_holds_is_neither_modified_nor_deleted() {
    let emulator = Emulator::new();

    let profile = emulator
        .ok(
            "the project's instance profile",
            "CreateInstanceProfile",
            &json!({ "InstanceProfileName": "dp-hold-profile" }),
        )
        .await;
    let profile_arn = text(&profile, "/InstanceProfile/InstanceProfileArn");
    postgres_provider(&emulator, "dp-source").await;
    postgres_provider(&emulator, "dp-target").await;
    let free = postgres_provider(&emulator, "dp-free").await;
    emulator
        .ok(
            "the project holding the providers",
            "CreateMigrationProject",
            &json!({
                "MigrationProjectName": "dp-hold-project",
                "InstanceProfileIdentifier": profile_arn,
                "SourceDataProviderDescriptors": [{ "DataProviderIdentifier": "dp-source" }],
                "TargetDataProviderDescriptors": [{ "DataProviderIdentifier": "dp-target" }],
            }),
        )
        .await;

    // Both ends of the project are held, and both operations refuse: "You must remove the
    // data provider from all migration projects before you can modify it" / "All migration
    // projects associated with the data provider must be deleted or modified before you can
    // delete the data provider".
    let expected = |identifier: &str| {
        format!(
            "Data Provider '{identifier}' is used by the migration project \
             'dp-hold-project'. Remove the data provider from every migration project before \
             you modify or delete it."
        )
    };
    for identifier in ["dp-source", "dp-target"] {
        for (operation, body) in [
            (
                "ModifyDataProvider",
                json!({
                    "DataProviderIdentifier": identifier,
                    "Description": "held by a project",
                }),
            ),
            (
                "DeleteDataProvider",
                json!({ "DataProviderIdentifier": identifier }),
            ),
        ] {
            let (status, response) = emulator.call(operation, &body).await;
            assert_eq!(
                (status, error_code(&response), text(&response, "/message")),
                (
                    400,
                    INVALID_RESOURCE_STATE.to_string(),
                    expected(identifier)
                ),
                "case {operation} {identifier:?}: expected the call to be refused, got {status} \
                 {response}"
            );
        }
    }

    // The refusals changed nothing, and a provider no project names is modified and deleted
    // as usual.
    let read = described(&emulator, "a held provider", "dp-source").await;
    assert_eq!(
        text(&read, "/Description"),
        "the dp-source data store",
        "expected the held provider to be unchanged by the refusals, got {read}"
    );
    emulator
        .ok(
            "a provider no project holds",
            "ModifyDataProvider",
            &json!({ "DataProviderIdentifier": "dp-free", "Description": "free to change" }),
        )
        .await;
    let deleted = emulator
        .ok(
            "a provider no project holds",
            "DeleteDataProvider",
            &json!({ "DataProviderIdentifier": "dp-free" }),
        )
        .await;
    assert_eq!(
        text(&deleted, "/DataProvider/DataProviderArn"),
        text(&free, "/DataProviderArn"),
        "expected the free provider to be deleted, got {deleted}"
    );
}
