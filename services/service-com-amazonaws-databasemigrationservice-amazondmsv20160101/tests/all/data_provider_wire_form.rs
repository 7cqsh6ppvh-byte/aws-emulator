// SPDX-License-Identifier: CC0-1.0

//! What a DMS data provider carries on the wire, and the two refusals its surface answers —
//! end to end over the real request path (`POST /` with `X-Amz-Target:
//! AmazonDMSv20160101.<Op>` and an awsJson1_1 body), so the protocol codec takes part
//! exactly as it does for an SDK client.
//!
//! Four rules, each asserted over a set of inputs rather than over one recorded request:
//!
//! 1. A timestamp member goes onto the wire in the form its model declares. This model
//!    declares two timestamp shapes — `Iso8601DateTime`, which carries
//!    `@timestampFormat("date-time")`, and `TStamp`, which carries no format — so a member
//!    resolving to the first is an RFC 3339 / ISO 8601 date-time STRING and one resolving to
//!    the second keeps the `awsJson1_1` epoch-seconds NUMBER. The form belongs to the
//!    MEMBER, so it holds wherever that member is reported: the create and the describe
//!    answer one data provider's creation time identically.
//! 2. A `DataProviderSettings` member the model publishes a DEFAULT for is stored with that
//!    default when the create omits it, and reported by every later reading: `SslMode`
//!    defaults to `none` on every engine's settings that declares the member.
//! 3. A `CreateDataProvider` whose `DataProviderName` another data provider of the account
//!    already holds is refused with HTTP 400 `InvalidParameterValueException` and AWS's
//!    sentence, which interpolates the identifier the request carried and nothing else.
//! 4. A `DescribeDataProviders` whose `Filters` select no data provider is refused with HTTP
//!    400 `ResourceNotFoundFault` and AWS's fixed sentence; an UNFILTERED describe still
//!    answers with what the account holds, which may be nothing.
//!
//! The lifecycle of a provider — what a create persists, what a describe reports, how the
//! scan pages — is `tests/all/data_providers.rs`.

use std::collections::BTreeSet;

use aws_smithy_types::date_time::Format;
use aws_smithy_types::DateTime;
use serde_json::{json, Value};
use service_com_amazonaws_databasemigrationservice_amazondmsv20160101::service::date_time_members::DATE_TIME_MEMBERS;

use crate::migration_task_slice::{error_code, text, Emulator};

/// The model this service is generated from, embedded at compile time so the member list the
/// service corrects is checked against the model rather than against a copy of it.
const MODEL: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/smithy-model/com-amazonaws-databasemigrationservice-amazondmsv20160101.json"
));

/// The `@timestampFormat` value that puts a timestamp member onto the JSON wire as a string.
const DATE_TIME: &str = "date-time";

/// The error code DMS answers a parameter whose value it will not accept with.
const INVALID_PARAMETER_VALUE: &str = "InvalidParameterValueException";

/// The error code and the fixed message `DescribeDataProviders` answers `Filters` that select
/// no data provider with.
const NO_PROVIDER_MATCHES: (&str, &str) = (
    "ResourceNotFoundFault",
    "DMS can't find Data Providers that match the provided filters. Change the filter values, \
     and try again.",
);

/// Every `"<namespace>#<Shape>$<member>"` of the model that resolves to a timestamp shape
/// declaring `@timestampFormat("date-time")`, read out of the model document itself.
///
/// A member can declare the format itself or inherit it from the timestamp shape it targets,
/// and this model does the latter (`Iso8601DateTime`), so both readings are resolved here.
fn model_date_time_members() -> Vec<String> {
    let parsed: Value = serde_json::from_str(MODEL).expect("the model document is JSON");
    let shapes = parsed["shapes"]
        .as_object()
        .expect("the model document carries a shapes object");
    let date_time_shapes: BTreeSet<&str> = shapes
        .iter()
        .filter(|(_, shape)| {
            shape["type"] == "timestamp" && shape["traits"]["smithy.api#timestampFormat"] == DATE_TIME
        })
        .map(|(id, _)| id.as_str())
        .collect();
    let declares_date_time = |declaration: &Value| {
        declaration["traits"]["smithy.api#timestampFormat"] == DATE_TIME
            || declaration["target"]
                .as_str()
                .is_some_and(|target| date_time_shapes.contains(target))
    };
    let mut members: Vec<String> = Vec::new();
    for (shape_id, shape) in shapes {
        // A structure's or a union's members, each named as its member schema is.
        for (member, declaration) in shape["members"].as_object().into_iter().flatten() {
            if declares_date_time(declaration) {
                members.push(format!("{shape_id}${member}"));
            }
        }
        // A list's single element declaration, whose member schema is named `member`.
        if declares_date_time(&shape["member"]) {
            members.push(format!("{shape_id}$member"));
        }
    }
    members.sort();
    members
}

/// One variant of the `DataProviderSettings` union: the union member the model declares, an
/// engine a provider carrying it names, and the SSL modes the variant's own `SslMode` member
/// doc publishes — empty for the one variant that declares no such member.
struct Variant {
    member: &'static str,
    engine: &'static str,
    ssl_modes: &'static [&'static str],
}

/// The SSL modes `DmsSslModeValue` admits: "none", "require", "verify-ca", "verify-full"
/// (`smithy_query(query="shape",shape="DmsSslModeValue",model_path="services/service-com-amazonaws-databasemigrationservice-amazondmsv20160101/smithy-model/com-amazonaws-databasemigrationservice-amazondmsv20160101.json")`).
const SSL_MODES: &[&str] = &["none", "require", "verify-ca", "verify-full"];

/// The two modes the DB2 variants' own member docs publish: "The default value is none.
/// Valid Values: none and verify-ca."
const DB2_SSL_MODES: &[&str] = &["none", "verify-ca"];

/// The mode every data provider that declares the member reports when the create omits it:
/// "The default value is none."
const DEFAULT_SSL_MODE: &str = "none";

/// Every variant of the union, in the order the model declares them
/// (`smithy_query(query="shape",shape="DataProviderSettings",…)`), each paired with an engine
/// from the catalog `CreateDataProvider$Engine` publishes.
///
/// `RedshiftDataProviderSettings` is the one variant whose shape declares no `SslMode`
/// member, so no default is resolved for a Redshift provider.
const VARIANTS: &[Variant] = &[
    Variant { member: "RedshiftSettings", engine: "redshift", ssl_modes: &[] },
    Variant { member: "PostgreSqlSettings", engine: "postgres", ssl_modes: SSL_MODES },
    Variant { member: "MySqlSettings", engine: "mysql", ssl_modes: SSL_MODES },
    Variant { member: "OracleSettings", engine: "oracle", ssl_modes: SSL_MODES },
    Variant { member: "SybaseAseSettings", engine: "sybase", ssl_modes: SSL_MODES },
    Variant {
        member: "MicrosoftSqlServerSettings",
        engine: "sqlserver",
        ssl_modes: SSL_MODES,
    },
    Variant { member: "DocDbSettings", engine: "docdb", ssl_modes: SSL_MODES },
    Variant { member: "MariaDbSettings", engine: "mariadb", ssl_modes: SSL_MODES },
    Variant { member: "IbmDb2LuwSettings", engine: "db2", ssl_modes: DB2_SSL_MODES },
    Variant { member: "IbmDb2zOsSettings", engine: "db2-zos", ssl_modes: DB2_SSL_MODES },
    Variant { member: "MongoDbSettings", engine: "mongodb", ssl_modes: SSL_MODES },
];

/// The settings document a request carries for `variant`, locating the data store and
/// carrying `ssl_mode` only where one is supplied.
fn settings(variant: &Variant, ssl_mode: Option<&str>) -> Value {
    let mut located = json!({
        "ServerName": format!("{}.data.example.com", variant.engine),
        "Port": 5432,
    });
    if let (Some(object), Some(mode)) = (located.as_object_mut(), ssl_mode) {
        object.insert("SslMode".to_string(), json!(mode));
    }
    json!({ variant.member: located })
}

/// A create request for `variant` named `name`.
fn create_body(variant: &Variant, name: &str, ssl_mode: Option<&str>) -> Value {
    json!({
        "DataProviderName": name,
        "Engine": variant.engine,
        "Settings": settings(variant, ssl_mode),
    })
}

/// The data provider a create answered.
async fn create(emulator: &Emulator, case: &str, body: &Value) -> Value {
    emulator
        .ok(case, "CreateDataProvider", body)
        .await
        .pointer("/DataProvider")
        .cloned()
        .unwrap_or(Value::Null)
}

/// The data provider a describe narrowed to `identifier` reported, asserting that exactly one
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

/// The instant `value` names, asserted to be the RFC 3339 date-time STRING the model's
/// `date-time` format is.
fn assert_date_time_string(case: &str, value: &Value) -> DateTime {
    let text = value.as_str().unwrap_or_else(|| {
        panic!("case {case:?}: expected a date-time string, got {value}")
    });
    assert!(
        text.contains('T') && text.ends_with('Z'),
        "case {case:?}: expected an RFC 3339 instant in UTC, got {text:?}"
    );
    DateTime::from_str(text, Format::DateTime)
        .unwrap_or_else(|error| panic!("case {case:?}: {text:?} is no RFC 3339 date-time: {error}"))
}

#[test]
fn the_corrected_member_list_is_the_models_own_date_time_members() {
    let modelled = model_date_time_members();
    let mut declared: Vec<String> = DATE_TIME_MEMBERS
        .iter()
        .map(|member| (*member).to_string())
        .collect();
    declared.sort();
    assert_eq!(
        declared, modelled,
        "the corrected member list must be the model's own `date-time` members; declared \
         {declared:?}, the model marks {modelled:?}"
    );
}

#[tokio::test]
async fn a_date_time_member_is_a_string_and_every_other_timestamp_keeps_the_protocol_number() {
    let emulator = Emulator::new();

    // Every variant of the settings union, so the rule is asserted about the MEMBER rather
    // than about one engine's document.
    for variant in VARIANTS {
        let case = format!("the creation time of a {} provider", variant.member);
        let name = format!("dp-wire-{}", variant.engine);
        let created = create(&emulator, &case, &create_body(variant, &name, None)).await;
        let at = assert_date_time_string(&case, &created["DataProviderCreationTime"]);
        assert!(
            at.secs() > 0,
            "case {case:?}: expected the instant the provider was created, got {created}"
        );

        // The form belongs to the member, so every reader reports the same text.
        let read = described(&emulator, &case, &name).await;
        assert_eq!(
            read["DataProviderCreationTime"], created["DataProviderCreationTime"],
            "case {case:?}: expected the describe to report the create's own creation time, got \
             {:?} then {:?}",
            created["DataProviderCreationTime"], read["DataProviderCreationTime"]
        );
    }

    // The boundary of the rule: a timestamp member that resolves to the model's FORMAT-LESS
    // timestamp shape keeps the protocol's epoch-seconds number. A replication instance's
    // `InstanceCreateTime` targets `TStamp`, which declares no format.
    let instance = emulator
        .ok(
            "a replication instance's create time",
            "CreateReplicationInstance",
            &json!({
                "ReplicationInstanceIdentifier": "wire-form-rep",
                "ReplicationInstanceClass": "dms.t3.medium",
            }),
        )
        .await;
    assert!(
        instance
            .pointer("/ReplicationInstance/InstanceCreateTime")
            .and_then(Value::as_f64)
            .is_some_and(|at| at > 0.0),
        "case \"a replication instance's create time\": expected the epoch-seconds number the \
         model declares for a format-less timestamp member, got {instance}"
    );
}

#[tokio::test]
async fn settings_report_the_documented_default_of_every_member_a_create_omits() {
    let emulator = Emulator::new();

    for variant in VARIANTS {
        // The member omitted, then each mode the variant's doc publishes supplied: a default
        // is resolved only where the request carried nothing.
        let supplied: Vec<Option<&str>> = std::iter::once(None)
            .chain(variant.ssl_modes.iter().map(|mode| Some(*mode)))
            .collect();
        for mode in supplied {
            let case = format!(
                "{} with SslMode {}",
                variant.member,
                mode.unwrap_or("omitted")
            );
            let name = format!(
                "dp-ssl-{}-{}",
                variant.engine,
                mode.unwrap_or("default").replace('-', "")
            );
            let created = create(&emulator, &case, &create_body(variant, &name, mode)).await;

            // What the provider must report: the settings the request supplied, with the
            // documented default resolved onto the member it left out — and nothing added to
            // the variant that declares no such member.
            let expected = if variant.ssl_modes.is_empty() {
                settings(variant, None)
            } else {
                settings(variant, Some(mode.unwrap_or(DEFAULT_SSL_MODE)))
            };
            assert_eq!(
                created.get("Settings"),
                Some(&expected),
                "case {case:?}: expected the settings the provider runs with, got {created}"
            );

            // Stored, not computed per answer: the reading reports the same document.
            let read = described(&emulator, &case, &name).await;
            assert_eq!(
                read.get("Settings"),
                Some(&expected),
                "case {case:?}: expected a later reading to report the stored settings, got \
                 {read}"
            );
        }
    }
}

#[tokio::test]
async fn an_identifier_another_data_provider_holds_is_refused_as_an_invalid_parameter_value() {
    let emulator = Emulator::new();

    // The rows span what the identifier generalises over inside the grammar the model
    // publishes for it: its length, its case, and whether it carries digits or hyphens.
    for (case, name) in [
        ("the narrowest name the grammar allows", "d"),
        ("a hyphenated name", "dp-sales-primary"),
        ("a name carrying digits", "dp2026"),
        ("a name in mixed case", "DpMixedCase"),
        (
            "a long name",
            "dp-a-rather-long-data-provider-name-for-one-account",
        ),
    ] {
        let variant = &VARIANTS[1];
        let body = create_body(variant, name, None);
        let created = create(&emulator, case, &body).await;
        let arn = text(&created, "/DataProviderArn");

        // The SECOND create with that identifier, carrying different settings, so the refusal
        // is the identifier's and not the document's.
        let (status, response) = emulator
            .call(
                "CreateDataProvider",
                &create_body(variant, name, Some("require")),
            )
            .await;
        assert_eq!(
            (status, error_code(&response), text(&response, "/message")),
            (
                400,
                INVALID_PARAMETER_VALUE.to_string(),
                format!(
                    "A data provider with the identifier {name} already exists. Enter a \
                     different identifier."
                )
            ),
            "case {case:?}: expected the create to be refused as an invalid parameter value, got \
             {status} {response}"
        );
        // Nothing about the provider that holds the identifier is in the refusal.
        assert!(
            !text(&response, "/message").contains(&arn),
            "case {case:?}: expected the refusal to leak no internal handle, got {response}"
        );
    }

    // An identifier is what collides, so a create that names NO provider cannot collide with
    // one: two unnamed providers are both accepted.
    for case in ["the first unnamed provider", "a second unnamed provider"] {
        let variant = &VARIANTS[2];
        emulator
            .ok(
                case,
                "CreateDataProvider",
                &json!({ "Engine": variant.engine, "Settings": settings(variant, None) }),
            )
            .await;
    }
}

#[tokio::test]
async fn filters_that_select_no_data_provider_are_refused_as_not_found() {
    let emulator = Emulator::new();

    /// Assert that a describe narrowed by `filters` is refused as a data provider DMS could
    /// not find.
    async fn assert_not_found(emulator: &Emulator, case: &str, filters: Value) {
        let (status, response) = emulator
            .call("DescribeDataProviders", &json!({ "Filters": filters }))
            .await;
        assert_eq!(
            (status, error_code(&response), text(&response, "/message")),
            (
                400,
                NO_PROVIDER_MATCHES.0.to_string(),
                NO_PROVIDER_MATCHES.1.to_string()
            ),
            "case {case:?}: expected 400 {} {:?}, got {status} {response}",
            NO_PROVIDER_MATCHES.0,
            NO_PROVIDER_MATCHES.1
        );
    }

    /// One filter on the one documented name, carrying `values`.
    fn by_identifier(values: &[&str]) -> Value {
        json!([{ "Name": "data-provider-identifier", "Values": values }])
    }

    // An EMPTY account answers an unfiltered describe with what it holds — nothing.
    let empty = emulator
        .ok("an unfiltered describe of an empty account", "DescribeDataProviders", &json!({}))
        .await;
    assert_eq!(
        empty.pointer("/DataProviders").and_then(Value::as_array),
        Some(&Vec::<Value>::new()),
        "case \"an unfiltered describe of an empty account\": expected an empty list, got {empty}"
    );

    // A filter selects nothing whether or not the account holds providers, and whichever
    // handle the value is written as.
    assert_not_found(
        &emulator,
        "a name nobody holds, on an empty account",
        by_identifier(&["dp-nobody-holds"]),
    )
    .await;

    let variant = &VARIANTS[1];
    let held = create(
        &emulator,
        "a provider to narrow away from",
        &create_body(variant, "dp-held", None),
    )
    .await;
    let held_arn = text(&held, "/DataProviderArn");

    for (case, filters) in [
        ("a name nobody holds", by_identifier(&["dp-nobody-holds"])),
        (
            "an ARN nobody holds",
            by_identifier(&["arn:aws:dms:us-east-1:000000000000:data-provider:ABSENT"]),
        ),
        (
            "several values, none of them held",
            by_identifier(&["dp-nobody-holds", "dp-nobody-else-holds"]),
        ),
        (
            "a held name under another filter that selects nothing",
            json!([
                { "Name": "data-provider-identifier", "Values": ["dp-held"] },
                { "Name": "data-provider-identifier", "Values": ["dp-nobody-holds"] },
            ]),
        ),
    ] {
        assert_not_found(&emulator, case, filters).await;
    }

    // One value that IS held selects that provider, whatever else the filter names: the
    // refusal is for a filter that selects NOTHING.
    for (case, value) in [("by name", "dp-held"), ("by ARN", held_arn.as_str())] {
        let reported = described(&emulator, case, value).await;
        assert_eq!(
            reported, held,
            "case {case:?}: expected the provider the create answered, got {reported}"
        );
    }
    let mixed = emulator
        .ok(
            "one held value beside one nobody holds",
            "DescribeDataProviders",
            &json!({ "Filters": by_identifier(&["dp-nobody-holds", "dp-held"]) }),
        )
        .await;
    assert_eq!(
        mixed.pointer("/DataProviders"),
        Some(&json!([held])),
        "case \"one held value beside one nobody holds\": expected the held provider, got {mixed}"
    );

    // And an unfiltered describe of an account that holds providers still answers with them.
    let all = emulator
        .ok("an unfiltered describe", "DescribeDataProviders", &json!({}))
        .await;
    assert_eq!(
        all.pointer("/DataProviders"),
        Some(&json!([held])),
        "case \"an unfiltered describe\": expected every provider the account holds, got {all}"
    );
}
