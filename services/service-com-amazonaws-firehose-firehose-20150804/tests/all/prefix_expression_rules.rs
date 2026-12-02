// SPDX-License-Identifier: CC0-1.0

//! The rules a destination's custom Amazon S3 object-key prefixes are compiled against, and
//! what a create they refuse leaves behind.
//!
//! The rule under test: a destination that writes objects to Amazon S3 names where they go
//! with a `Prefix` and an `ErrorOutputPrefix` written in the `!{namespace:value}` expression
//! language ("You can also specify a custom prefix, as described in Custom Prefixes for
//! Amazon S3 Objects" — `ExtendedS3DestinationConfiguration$Prefix`), Firehose compiles both
//! of them while the request is being served, and a pair it could never evaluate is refused
//! with `InvalidArgumentException` (HTTP 400) — so the name the refused create asked for is
//! registered NOWHERE, and every later lookup of it resolves no stream.
//!
//! Each table row below is one input the rule generalises over; the recorded cases are rows
//! of them. Every request goes through the real router, so what is asserted is the body a
//! client reads. The harness is the lifecycle suite's.

use serde_json::{json, Value};

use super::delivery_stream_lifecycle::{
    error_code, error_message, s3_configuration, Emulator, BUCKET_ARN, ROLE_ARN,
};

/// The envelope Firehose states a broken prefix rule in.
fn constraint(clause: &str) -> String {
    format!("The supplied prefix(es) do not satisfy the following constraint: {clause}")
}

/// One refused pair: the prefixes as configured and the sentence the refusal carries.
struct RefusedPair {
    case: &'static str,
    prefix: &'static str,
    /// `None` leaves the member out of the configuration altogether.
    error_output_prefix: Option<&'static str>,
    message: fn(&RefusedPair) -> String,
}

/// The refused pairs, one per rule of the expression language and several per rule along what
/// that rule generalises over.
///
/// The namespaces and the `firehose` namespace's values are the ones the language declares —
/// `firehose:error-output-type`, `firehose:random-string`, `timestamp:<pattern>`,
/// `partitionKeyFromQuery:<name>` and `partitionKeyFromLambda:<name>` (Custom Prefixes for
/// Amazon S3 Objects, the page `ExtendedS3DestinationConfiguration$Prefix` names) — so the
/// rows below name one that is not declared, one declared in another case (another keyword
/// altogether), a declared namespace with no value, and a declared namespace with a value it
/// does not declare.
fn refused_pairs() -> Vec<RefusedPair> {
    vec![
        RefusedPair {
            case: "a prefix with expressions and no error output prefix at all",
            prefix: "data/!{timestamp:yyyy}/",
            error_output_prefix: None,
            message: |_| constraint(ERROR_OUTPUT_PREFIX_REQUIRED),
        },
        RefusedPair {
            case: "a prefix with expressions and an empty error output prefix",
            prefix: "d=!{timestamp:yyyy-MM-dd}/!{firehose:random-string}/",
            error_output_prefix: Some(""),
            message: |_| constraint(ERROR_OUTPUT_PREFIX_REQUIRED),
        },
        RefusedPair {
            case: "a partition key in the prefix and no error output prefix",
            prefix: "p/!{partitionKeyFromQuery:dept}/",
            error_output_prefix: None,
            message: |_| constraint(ERROR_OUTPUT_PREFIX_REQUIRED),
        },
        RefusedPair {
            case: "the error output type in the data prefix",
            prefix: "data/!{firehose:error-output-type}/",
            error_output_prefix: Some("err/!{firehose:error-output-type}/"),
            message: |_| constraint(ERROR_OUTPUT_TYPE_PLACEMENT),
        },
        RefusedPair {
            case: "the error output type in the data prefix of a pair with no error output",
            prefix: "!{firehose:error-output-type}/",
            error_output_prefix: None,
            message: |_| constraint(ERROR_OUTPUT_TYPE_PLACEMENT),
        },
        RefusedPair {
            case: "an error output prefix reporting nothing about why a record failed",
            prefix: "data/!{timestamp:yyyy}/",
            error_output_prefix: Some("err/"),
            message: |_| constraint(ERROR_OUTPUT_TYPE_REQUIRED),
        },
        RefusedPair {
            case: "an error output prefix of expressions, none of them the error output type",
            prefix: "data/!{timestamp:yyyy}/",
            error_output_prefix: Some("err/y=!{timestamp:yyyy}/!{firehose:random-string}/"),
            message: |_| constraint(ERROR_OUTPUT_TYPE_REQUIRED),
        },
        RefusedPair {
            case: "a namespace the language does not declare",
            prefix: "data/!{foo:bar}/",
            error_output_prefix: Some("err/!{firehose:error-output-type}/"),
            message: |_| constraint(&invalid_namespace("foo")),
        },
        RefusedPair {
            case: "a declared namespace in another case, which is another keyword",
            prefix: "data/!{Timestamp:yyyy}/",
            error_output_prefix: Some("err/!{firehose:error-output-type}/"),
            message: |_| constraint(&invalid_namespace("Timestamp")),
        },
        RefusedPair {
            case: "an expression body carrying no namespace separator",
            prefix: "data/!{timestamp}/",
            error_output_prefix: Some("err/!{firehose:error-output-type}/"),
            message: |_| constraint(&invalid_namespace("timestamp")),
        },
        RefusedPair {
            case: "an undeclared namespace in the ERROR OUTPUT prefix",
            prefix: "data/",
            error_output_prefix: Some("err/!{firehose:error-output-type}/!{nope:1}/"),
            message: |_| constraint(&invalid_namespace("nope")),
        },
        RefusedPair {
            case: "a declared namespace with no value",
            prefix: "data/!{timestamp:}/",
            error_output_prefix: Some("err/!{firehose:error-output-type}/"),
            message: |_| constraint(&invalid_value("")),
        },
        RefusedPair {
            case: "a value the firehose namespace does not declare",
            prefix: "data/!{firehose:random-text}/",
            error_output_prefix: Some("err/!{firehose:error-output-type}/"),
            message: |_| constraint(&invalid_value("random-text")),
        },
        RefusedPair {
            case: "an expression the prefix never closes",
            prefix: "data/!{timestamp:yyyy/",
            error_output_prefix: Some("err/!{firehose:error-output-type}/"),
            message: |row| constraint(&malformed(row.prefix)),
        },
        RefusedPair {
            case: "an expression opened again inside an unclosed one",
            prefix: "data/!{timestamp:!{timestamp:yyyy}/",
            error_output_prefix: Some("err/!{firehose:error-output-type}/"),
            message: |row| constraint(&malformed(row.prefix)),
        },
        RefusedPair {
            case: "an unclosed expression in the ERROR OUTPUT prefix",
            prefix: "data/",
            error_output_prefix: Some("err/!{firehose:error-output-type/"),
            message: |row| {
                constraint(&malformed(
                    row.error_output_prefix.unwrap_or_default(),
                ))
            },
        },
        RefusedPair {
            case: "a partition key from the query in the error output prefix",
            prefix: "data/!{timestamp:yyyy}/",
            error_output_prefix: Some(
                "err/!{firehose:error-output-type}/!{partitionKeyFromQuery:dept}/",
            ),
            message: |_| PARTITION_KEY_IN_ERROR_OUTPUT.to_string(),
        },
        RefusedPair {
            case: "a partition key from a transformation in the error output prefix",
            prefix: "data/",
            error_output_prefix: Some("err/!{partitionKeyFromLambda:dept}/"),
            message: |_| PARTITION_KEY_IN_ERROR_OUTPUT.to_string(),
        },
    ]
}

/// The clause stated over a `Prefix` with expressions and no error output.
const ERROR_OUTPUT_PREFIX_REQUIRED: &str =
    "ErrorOutputPrefix cannot be null or empty when Prefix contains expressions";

/// The clause stated over a `Prefix` naming the error output type.
const ERROR_OUTPUT_TYPE_PLACEMENT: &str =
    "Prefix must not contain any occurrence of !{firehose:error-output-type}";

/// The clause stated over an `ErrorOutputPrefix` that reports no error output type.
const ERROR_OUTPUT_TYPE_REQUIRED: &str =
    "ErrorOutputPrefix must contain at least one occurrence of !{firehose:error-output-type}";

/// The sentence a dynamic-partitioning namespace in an error output prefix earns, which
/// Firehose states outside the constraint envelope.
const PARTITION_KEY_IN_ERROR_OUTPUT: &str =
    "Dynamic Partitioning Namespaces can't be part of an error prefix expression";

/// The clause stated over a namespace keyword the language does not declare.
fn invalid_namespace(namespace: &str) -> String {
    format!("Namespace to the left of colon ({namespace}) is an invalid keyword!")
}

/// The clause stated over a value its namespace does not declare.
fn invalid_value(value: &str) -> String {
    format!("Value to the right of colon ({value}) is an invalid keyword!")
}

/// The clause stated over a prefix whose expression is never closed, which names the prefix as
/// written.
fn malformed(prefix: &str) -> String {
    format!("Invalid expression usage: {prefix}.Must be of the form !{{<namespace>:<value>}}")
}

/// An `ExtendedS3DestinationConfiguration` carrying `prefix` and `error_output_prefix`.
fn extended_s3(prefix: &str, error_output_prefix: Option<&str>) -> Value {
    let mut config = json!({
        "RoleARN": ROLE_ARN,
        "BucketARN": BUCKET_ARN,
        "Prefix": prefix,
    });
    if let Some(error_output_prefix) = error_output_prefix {
        config["ErrorOutputPrefix"] = json!(error_output_prefix);
    }
    config
}

#[tokio::test]
async fn a_create_whose_prefixes_break_a_rule_is_refused_and_registers_nothing() {
    let emulator = Emulator::new();
    let account = engine::emulator_account_id();

    for (ordinal, row) in refused_pairs().into_iter().enumerate() {
        let stream = format!("prefix-rule-{ordinal}");
        let (status, refused) = emulator
            .call(
                "CreateDeliveryStream",
                json!({
                    "DeliveryStreamName": &stream,
                    "DeliveryStreamType": "DirectPut",
                    "ExtendedS3DestinationConfiguration":
                        extended_s3(row.prefix, row.error_output_prefix),
                }),
            )
            .await;
        assert_eq!(
            status, 400,
            "case {:?}: the create must be refused, got {refused:?}",
            row.case
        );
        assert_eq!(
            error_code(&refused),
            "InvalidArgumentException",
            "case {:?}: expected InvalidArgumentException, got {refused:?}",
            row.case
        );
        let expected = (row.message)(&row);
        assert_eq!(
            error_message(&refused),
            expected,
            "case {:?}: expected {expected:?}, got {refused:?}",
            row.case
        );

        // The refused create registered no stream, so the lookups of that name resolve
        // nothing: a describe and a delete are both the modelled not-found refusal.
        let (status, described) = emulator
            .call(
                "DescribeDeliveryStream",
                json!({ "DeliveryStreamName": &stream }),
            )
            .await;
        assert_eq!(
            status, 400,
            "case {:?}: the describe of the refused name must be refused, got {described:?}",
            row.case
        );
        assert_eq!(
            error_code(&described),
            "ResourceNotFoundException",
            "case {:?}: expected ResourceNotFoundException, got {described:?}",
            row.case
        );
        assert_eq!(
            error_message(&described),
            format!("Firehose under account {account} not found."),
            "case {:?}: the describe states the account the lookup was scoped to, got \
             {described:?}",
            row.case
        );

        let (status, deleted) = emulator
            .call(
                "DeleteDeliveryStream",
                json!({ "DeliveryStreamName": &stream }),
            )
            .await;
        assert_eq!(
            status, 400,
            "case {:?}: the delete of the refused name must be refused, got {deleted:?}",
            row.case
        );
        assert_eq!(
            error_code(&deleted),
            "ResourceNotFoundException",
            "case {:?}: expected ResourceNotFoundException, got {deleted:?}",
            row.case
        );

        // And the name is in no listing either.
        let (status, listed) = emulator.call("ListDeliveryStreams", json!({})).await;
        assert_eq!(status, 200, "case {:?}: the listing got {listed:?}", row.case);
        let names = listed["DeliveryStreamNames"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        assert!(
            !names.contains(&json!(stream)),
            "case {:?}: {stream:?} must be in no listing, got {names:?}",
            row.case
        );
    }
}

/// One accepted pair: the prefixes a create is served with.
struct AcceptedPair {
    case: &'static str,
    prefix: Option<&'static str>,
    error_output_prefix: Option<&'static str>,
}

/// The pairs Firehose serves.
///
/// The rows differ along what the rules generalise over: a configuration naming no prefix at
/// all, a literal prefix with and without an error output of its own, a prefix of expressions
/// beside an error output carrying the error output type, each declared namespace in the data
/// prefix, and an error output prefix carrying several expressions.
fn accepted_pairs() -> Vec<AcceptedPair> {
    vec![
        AcceptedPair {
            case: "no prefix members at all",
            prefix: None,
            error_output_prefix: None,
        },
        AcceptedPair {
            case: "a literal prefix and no error output prefix",
            prefix: Some("data/"),
            error_output_prefix: None,
        },
        AcceptedPair {
            case: "a literal prefix and a literal error output prefix",
            prefix: Some("data/"),
            error_output_prefix: Some("err/"),
        },
        AcceptedPair {
            case: "a timestamp expression beside an error output prefix that reports why",
            prefix: Some("d=!{timestamp:yyyy-MM-dd}/"),
            error_output_prefix: Some("err/!{firehose:error-output-type}/"),
        },
        AcceptedPair {
            case: "the unique-value expression the firehose namespace declares",
            prefix: Some("r/!{firehose:random-string}/"),
            error_output_prefix: Some("err/!{firehose:error-output-type}/"),
        },
        AcceptedPair {
            case: "both partition-key namespaces in the data prefix",
            prefix: Some("q/!{partitionKeyFromQuery:dept}/l/!{partitionKeyFromLambda:team}/"),
            error_output_prefix: Some("err/!{firehose:error-output-type}/"),
        },
        AcceptedPair {
            case: "an error output prefix carrying the error output type among timestamps",
            prefix: Some("p/!{partitionKeyFromQuery:dept}/"),
            error_output_prefix: Some(
                "err/!{firehose:error-output-type}/d=!{timestamp:yyyy/MM/dd}/",
            ),
        },
    ]
}

#[tokio::test]
async fn a_create_whose_prefixes_compile_is_served_and_echoes_them_back() {
    let emulator = Emulator::new();

    for (ordinal, row) in accepted_pairs().into_iter().enumerate() {
        let stream = format!("prefix-served-{ordinal}");
        let mut config = json!({ "RoleARN": ROLE_ARN, "BucketARN": BUCKET_ARN });
        if let Some(prefix) = row.prefix {
            config["Prefix"] = json!(prefix);
        }
        if let Some(error_output_prefix) = row.error_output_prefix {
            config["ErrorOutputPrefix"] = json!(error_output_prefix);
        }
        let (status, created) = emulator
            .call(
                "CreateDeliveryStream",
                json!({
                    "DeliveryStreamName": &stream,
                    "DeliveryStreamType": "DirectPut",
                    "ExtendedS3DestinationConfiguration": config,
                }),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {:?}: the create must be served, got {created:?}",
            row.case
        );

        // Read back through the implemented describe: the stream exists and holds the
        // prefixes it was created with.
        let (status, described) = emulator
            .call(
                "DescribeDeliveryStream",
                json!({ "DeliveryStreamName": &stream }),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {:?}: the describe got {described:?}",
            row.case
        );
        let destination = &described["DeliveryStreamDescription"]["Destinations"][0]
            ["ExtendedS3DestinationDescription"];
        assert_eq!(
            destination["Prefix"].as_str(),
            row.prefix,
            "case {:?}: the description echoes the prefix, got {destination:?}",
            row.case
        );
        assert_eq!(
            destination["ErrorOutputPrefix"].as_str(),
            row.error_output_prefix,
            "case {:?}: the description echoes the error output prefix, got {destination:?}",
            row.case
        );
    }
}

/// Which member of which destination a pair of prefixes was submitted at, so the rules are
/// asserted where a destination OTHER than the Amazon S3 ones carries them: every destination
/// stages its records through an `S3Configuration` of the same shape, and a record backup is
/// one more location of it (`smithy_query(query="operation",
/// operation="CreateDeliveryStream")`).
struct LocationRow {
    case: &'static str,
    /// The destination member of `CreateDeliveryStreamInput`.
    member: &'static str,
    /// The destination configuration, with `{prefix}` as the location under test.
    config: fn(Value) -> Value,
}

/// The locations a pair of prefixes reaches the service at.
fn location_rows() -> Vec<LocationRow> {
    vec![
        LocationRow {
            case: "the deprecated Amazon S3 destination's own location",
            member: "S3DestinationConfiguration",
            config: |location| location,
        },
        LocationRow {
            case: "the record backup of an Amazon S3 destination",
            member: "ExtendedS3DestinationConfiguration",
            config: |location| {
                let mut config = extended_s3("backed-up/", None);
                config["S3BackupMode"] = json!("Enabled");
                config["S3BackupConfiguration"] = location;
                config
            },
        },
        LocationRow {
            case: "the intermediate location of an Amazon Redshift destination",
            member: "RedshiftDestinationConfiguration",
            config: |location| {
                json!({
                    "RoleARN": ROLE_ARN,
                    "ClusterJDBCURL":
                        "jdbc:redshift://warehouse.000000000000.us-west-2.redshift.amazonaws.com:5439/dev",
                    "CopyCommand": { "DataTableName": "events" },
                    "Username": "loader",
                    "Password": "loader-secret",
                    "S3Configuration": location,
                })
            },
        },
        LocationRow {
            case: "the intermediate location of a Splunk destination",
            member: "SplunkDestinationConfiguration",
            config: |location| {
                json!({
                    "HECEndpoint": "https://splunk.internal:8088",
                    "HECEndpointType": "Raw",
                    "HECToken": "hec-token",
                    "S3Configuration": location,
                })
            },
        },
    ]
}

#[tokio::test]
async fn the_prefix_rules_hold_at_every_amazon_s3_location_a_destination_configures() {
    let emulator = Emulator::new();
    // One broken pair, stated once: the rule is about the LOCATION the prefixes sit at here,
    // not about which rule they break.
    let broken = json!({
        "RoleARN": ROLE_ARN,
        "BucketARN": BUCKET_ARN,
        "Prefix": "staged/!{timestamp:yyyy}/",
    });

    for (ordinal, row) in location_rows().into_iter().enumerate() {
        let stream = format!("prefix-location-{ordinal}");
        let mut request = json!({
            "DeliveryStreamName": &stream,
            "DeliveryStreamType": "DirectPut",
        });
        request[row.member] = (row.config)(broken.clone());
        let (status, refused) = emulator.call("CreateDeliveryStream", request).await;
        assert_eq!(
            status, 400,
            "case {:?}: the create must be refused, got {refused:?}",
            row.case
        );
        assert_eq!(
            error_message(&refused),
            constraint(ERROR_OUTPUT_PREFIX_REQUIRED),
            "case {:?}: expected the error-output-prefix constraint, got {refused:?}",
            row.case
        );
        let (status, described) = emulator
            .call(
                "DescribeDeliveryStream",
                json!({ "DeliveryStreamName": &stream }),
            )
            .await;
        assert_eq!(
            status, 400,
            "case {:?}: the refused name must resolve no stream, got {described:?}",
            row.case
        );
        assert_eq!(
            error_code(&described),
            "ResourceNotFoundException",
            "case {:?}: expected ResourceNotFoundException, got {described:?}",
            row.case
        );
    }
}

#[tokio::test]
async fn an_update_whose_prefixes_break_a_rule_leaves_the_destination_as_it_was() {
    let emulator = Emulator::new();
    let stream = "prefix-updated";
    let (status, created) = emulator
        .call(
            "CreateDeliveryStream",
            json!({
                "DeliveryStreamName": stream,
                "DeliveryStreamType": "DirectPut",
                "S3DestinationConfiguration": s3_configuration(),
            }),
        )
        .await;
    assert_eq!(status, 200, "the create got {created:?}");
    emulator.await_active(stream).await;

    let described = emulator
        .call(
            "DescribeDeliveryStream",
            json!({ "DeliveryStreamName": stream }),
        )
        .await
        .1;
    let description = &described["DeliveryStreamDescription"];
    let version = description["VersionId"]
        .as_str()
        .expect("the description carries a version id")
        .to_string();
    let destination_id = description["Destinations"][0]["DestinationId"]
        .as_str()
        .expect("the description carries a destination id")
        .to_string();

    // The update leaves a `Prefix` of expressions IN FORCE beside the stored error output
    // prefix, which the create named none of: the same rule the create answers.
    let (status, refused) = emulator
        .call(
            "UpdateDestination",
            json!({
                "DeliveryStreamName": stream,
                "CurrentDeliveryStreamVersionId": version,
                "DestinationId": destination_id,
                "S3DestinationUpdate": { "Prefix": "updated/!{timestamp:yyyy}/" },
            }),
        )
        .await;
    assert_eq!(status, 400, "the update must be refused, got {refused:?}");
    assert_eq!(
        error_code(&refused),
        "InvalidArgumentException",
        "expected InvalidArgumentException, got {refused:?}"
    );
    assert_eq!(
        error_message(&refused),
        constraint(ERROR_OUTPUT_PREFIX_REQUIRED),
        "expected the error-output-prefix constraint, got {refused:?}"
    );

    // Nothing of the destination moved: the stored prefix and the stream's version stand.
    let (status, after) = emulator
        .call(
            "DescribeDeliveryStream",
            json!({ "DeliveryStreamName": stream }),
        )
        .await;
    assert_eq!(status, 200, "the describe after the refusal got {after:?}");
    let description = &after["DeliveryStreamDescription"];
    assert_eq!(
        description["VersionId"].as_str(),
        Some(version.as_str()),
        "the refused update must not move the version, got {description:?}"
    );
    assert_eq!(
        description["Destinations"][0]["S3DestinationDescription"]["Prefix"].as_str(),
        Some("raw/"),
        "the refused update must leave the stored prefix, got {description:?}"
    );

    // And the SAME update carrying an error output prefix that reports why a record failed
    // is served, which is what makes the refusal above about the rule and not the member.
    let (status, served) = emulator
        .call(
            "UpdateDestination",
            json!({
                "DeliveryStreamName": stream,
                "CurrentDeliveryStreamVersionId": version,
                "DestinationId": destination_id,
                "S3DestinationUpdate": {
                    "Prefix": "updated/!{timestamp:yyyy}/",
                    "ErrorOutputPrefix": "updated-err/!{firehose:error-output-type}/",
                },
            }),
        )
        .await;
    assert_eq!(status, 200, "the corrected update got {served:?}");
    let (status, after) = emulator
        .call(
            "DescribeDeliveryStream",
            json!({ "DeliveryStreamName": stream }),
        )
        .await;
    assert_eq!(status, 200, "the describe after the update got {after:?}");
    let destination =
        &after["DeliveryStreamDescription"]["Destinations"][0]["S3DestinationDescription"];
    assert_eq!(
        destination["Prefix"].as_str(),
        Some("updated/!{timestamp:yyyy}/"),
        "the served update writes the prefix, got {destination:?}"
    );
    assert_eq!(
        destination["ErrorOutputPrefix"].as_str(),
        Some("updated-err/!{firehose:error-output-type}/"),
        "the served update writes the error output prefix, got {destination:?}"
    );
}
