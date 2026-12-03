// SPDX-License-Identifier: CC0-1.0

//! The WORDS this service refuses a request with, driven end to end over the real wire
//! path (an awsJson1_0 request through the multi-service router into the mounted service),
//! so what is asserted is the error envelope a client parses.
//!
//! THE RULES UNDER TEST, one per class of refusal:
//!
//! * a value whose JSON class the modelled member it is bound to cannot be read from never
//!   becomes a value at all — HTTP 400 `SerializationException`, whose capital-`Message`
//!   names the class sent and the modelled type it could not be read as — while a value
//!   that WAS read and then broke a modelled rule is a `ValidationException` instead;
//! * a `shardIterator` this service did not issue names no position to read from, so it is
//!   an input-FORMAT failure — HTTP 400 `ValidationException` with `errorCode`
//!   `InvalidFormat` — and never the resource-missing bucket;
//! * a `streamArn` that is not an ARN naming a stream of a Keyspaces table is the same
//!   input-FORMAT failure, with Amazon Keyspaces's fixed invalid-ARN sentence;
//! * a `nextToken` this service never issued is that failure too, with the fixed
//!   invalid-token sentence, while a token it DID issue, replayed under different filtering
//!   parameters, is refused with the fixed filtering-changed sentence instead: the two have
//!   different remedies, and the sentence is all that tells them apart;
//! * a stream or shard this service holds no record of is `ResourceNotFoundException` with
//!   Amazon Keyspaces's fixed not-found sentence;
//! * a parameter value, or a combination of them, the operation does not accept is
//!   `ValidationException` with Amazon Keyspaces's fixed invalid-parameter sentence, which
//!   the `errorCode` member classifies — EXCEPT a combination Amazon Keyspaces answers with
//!   a sentence of its own, naming the member that must accompany the one sent: narrowing
//!   `ListStreams` to a table without saying which keyspace's table it is reads
//!   "KeyspaceName is required when TableName is specified.", because the remedy is to add
//!   that member rather than to correct a value;
//! * a value the framework READ and then found outside a constraint the model declares is
//!   stated the way AWS's own boundary validator states it — `N validation error(s)
//!   detected: Value '<value>' at '<member path>' failed to satisfy constraint:
//!   <requirement>` — whose `@pattern` requirement quotes the model's expression without the
//!   whole-value anchors.
//!
//! Every one of them is answered at this service's one client-fault status, HTTP 400: the
//! CLASS travels in the body (`__type`, and `ValidationException`'s `errorCode`), never in
//! the status line.
//!
//! Each sentence is FIXED text: it names no member, no value and no identifier of the
//! request, so the tables below assert that nothing of the request — a keyspace or table
//! name, a shard id, a sequence number, an iterator, a stream ARN — appears in it, over a
//! set of requests that vary every one of those values.

use std::collections::BTreeMap;
use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_keyspacesstreams_keyspacesstreams::ops::types::{
    KeyspacesCellValue, SHARD_ITERATOR_TYPE_VALUES,
};
use service_com_amazonaws_keyspacesstreams_keyspacesstreams::state::{service_state, ChangeRecord};
use service_com_amazonaws_keyspacesstreams_keyspacesstreams::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// Amazon Keyspaces's fixed sentence for a resource its stream APIs hold no record of.
const RESOURCE_NOT_FOUND: &str = "Requested resource not found";

/// Amazon Keyspaces's fixed sentence for a parameter value its stream APIs do not accept.
const INVALID_PARAMETER_VALUES: &str = "One or more parameter values were invalid";

/// Amazon Keyspaces's sentence for `ListStreams` narrowed to a table with no keyspace. Fixed
/// text: the two names are the model's member names, and nothing of the request is in it.
const KEYSPACE_NAME_REQUIRED: &str = "KeyspaceName is required when TableName is specified.";

/// Amazon Keyspaces's fixed sentence for a `shardIterator` it did not issue.
const INVALID_SHARD_ITERATOR: &str = "Invalid ShardIterator";

/// Amazon Keyspaces's fixed sentence for a `streamArn` that is not a stream's ARN.
const INVALID_STREAM_ARN: &str = "Invalid stream ARN.";

/// Amazon Keyspaces's fixed sentence for a `nextToken` it never issued.
const INVALID_NEXT_TOKEN: &str = "Invalid nextToken.";

/// Amazon Keyspaces's fixed sentence for a `nextToken` it DID issue, replayed under
/// different filtering parameters than the page that issued it. Fixed text like the
/// others: only `maxResults` may differ between two pages of one enumeration.
const FILTER_CHANGED: &str = "The same filtering request parameters used in the initial \
                              pagination request are required to all subsequent pagination \
                              requests except for maxResults.";

/// The status every client fault of this service is answered at: the class of the failure
/// travels in the body, not in the status line.
const CLIENT_FAULT_STATUS: u16 = 400;

/// The Region the seeded streams belong to; the calls below are unsigned, so they name
/// none and every stream is visible to them.
const REGION: &str = "us-east-1";

/// The emulator under test: one shared engine, one service.
fn emulator() -> (Arc<engine::InMemoryEngine>, MultiServiceRouter) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(Arc::clone(&engine)));
    (engine, router)
}

/// One awsJson1_0 call, returning the HTTP status and the parsed body.
async fn call(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("https://cassandra-streams.us-east-1.amazonaws.com/")
        .header("content-type", "application/x-amz-json-1.0")
        .header("x-amz-target", format!("KeyspacesStreams.{operation}"))
        .body(bytes::Bytes::from(body.to_string()))
        .expect("build the request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, parsed)
}

/// The row every change these fixtures capture belongs to: one partition, so every
/// change is captured by the one shard that owns its token.
const FIXTURE_ROW: &str = "fixture_row";

/// One captured change to [`FIXTURE_ROW`], at clustering key `key`, as the table's write
/// path records it.
fn change(key: &str) -> ChangeRecord {
    let mut partition_keys = BTreeMap::new();
    partition_keys.insert(
        "id".to_string(),
        KeyspacesCellValue::textT(FIXTURE_ROW.to_string()),
    );
    let mut clustering_keys = BTreeMap::new();
    clustering_keys.insert("seq".to_string(), KeyspacesCellValue::textT(key.to_string()));
    ChangeRecord {
        origin: "USER".to_string(),
        partition_keys,
        clustering_keys,
        new_image: None,
        old_image: None,
    }
}

/// The partition key of [`FIXTURE_ROW`], as a captured change carries it.
fn fixture_partition_keys() -> BTreeMap<String, KeyspacesCellValue> {
    let mut partition_keys = BTreeMap::new();
    partition_keys.insert(
        "id".to_string(),
        KeyspacesCellValue::textT(FIXTURE_ROW.to_string()),
    );
    partition_keys
}

/// One seeded stream: its ARN, its shard, a sequence number it really holds, and an
/// iterator at the start of that shard — all read back from the store, so no case depends
/// on how an identifier happens to be minted.
struct Seeded {
    stream_arn: String,
    shard_id: String,
    starting_sequence_number: String,
    iterator: String,
}

/// Enable CDC for one table, capture two changes on it and register an iterator at the
/// start of its shard, through `crate::state`'s write side — the Keyspaces control plane's
/// seam, and the registry `GetShardIterator` mints into.
fn given_stream(
    engine: &Arc<engine::InMemoryEngine>,
    keyspace_name: &str,
    table_name: &str,
) -> Seeded {
    let state = service_state(&**engine).expect("this service's store");
    let mut state = state.lock();
    let stream_arn = state
        .enable_stream(REGION, keyspace_name, table_name, "NEW_IMAGE")
        .expect("a modelled view type is accepted");
    for index in 0..2 {
        assert!(
            state
                .append_change_record(&stream_arn, change(&format!("r{index}")))
                .is_some(),
            "seeding {keyspace_name}.{table_name}: record {index} must be captured"
        );
    }
    let shard = state
        .capturing_shard(&stream_arn, &fixture_partition_keys())
        .expect("a live stream captures the fixture's partition")
        .clone();
    let iterator = state.mint_shard_iterator(&stream_arn, &shard.shard_id, 0);
    Seeded {
        stream_arn,
        shard_id: shard.shard_id.clone(),
        starting_sequence_number: shard.starting_sequence_number.clone(),
        iterator,
    }
}

/// Every value of the request that must NOT appear in a refusal's message: the names the
/// stream was created with, and the identifiers the request itself carries.
fn request_values(seeded: &Seeded, keyspace_name: &str, table_name: &str) -> Vec<String> {
    vec![
        keyspace_name.to_string(),
        table_name.to_string(),
        seeded.stream_arn.clone(),
        seeded.shard_id.clone(),
        seeded.starting_sequence_number.clone(),
        seeded.iterator.clone(),
    ]
}

/// The refusal a case expects: the HTTP status, the wire error code, the `errorCode`
/// member when the class carries one, and the exact sentence.
#[derive(Debug, Clone, Copy)]
struct Expected {
    status: u16,
    code: &'static str,
    error_code: Option<&'static str>,
    message: &'static str,
}

impl Expected {
    /// The input-format refusal of a `shardIterator` this service did not issue.
    fn invalid_shard_iterator() -> Self {
        Self {
            status: CLIENT_FAULT_STATUS,
            code: "ValidationException",
            error_code: Some("InvalidFormat"),
            message: INVALID_SHARD_ITERATOR,
        }
    }

    /// The refusal of a resource this service holds no record of.
    fn not_found() -> Self {
        Self {
            status: CLIENT_FAULT_STATUS,
            code: "ResourceNotFoundException",
            error_code: None,
            message: RESOURCE_NOT_FOUND,
        }
    }

    /// The input-format refusal of a `streamArn` that is not a stream's ARN.
    fn invalid_stream_arn() -> Self {
        Self {
            status: CLIENT_FAULT_STATUS,
            code: "ValidationException",
            error_code: Some("InvalidFormat"),
            message: INVALID_STREAM_ARN,
        }
    }

    /// The input-format refusal of a `nextToken` this service never issued.
    fn invalid_next_token() -> Self {
        Self {
            status: CLIENT_FAULT_STATUS,
            code: "ValidationException",
            error_code: Some("InvalidFormat"),
            message: INVALID_NEXT_TOKEN,
        }
    }

    /// The refusal of a `nextToken` this service issued for a different filtering of the
    /// enumeration than the request presenting it.
    fn filter_changed() -> Self {
        Self {
            status: CLIENT_FAULT_STATUS,
            code: "ValidationException",
            error_code: Some("InvalidFormat"),
            message: FILTER_CHANGED,
        }
    }

    /// The refusal of a parameter value the operation does not accept, classified by the
    /// `ValidationExceptionType` it carries.
    fn invalid_parameters(error_code: &'static str) -> Self {
        Self {
            status: CLIENT_FAULT_STATUS,
            code: "ValidationException",
            error_code: Some(error_code),
            message: INVALID_PARAMETER_VALUES,
        }
    }

    /// The refusal of an enumeration narrowed to a table without the keyspace whose table
    /// it is: the sentence names the member to supply.
    fn keyspace_name_required() -> Self {
        Self {
            status: CLIENT_FAULT_STATUS,
            code: "ValidationException",
            error_code: Some("InvalidFormat"),
            message: KEYSPACE_NAME_REQUIRED,
        }
    }
}

/// Assert one refusal: the status, the wire error code, the `errorCode` member when the
/// class carries one, the exact sentence, and that no value of the request leaked into it.
fn assert_refusal(
    case: &str,
    status: u16,
    body: &Value,
    expected: Expected,
    request_values: &[String],
) {
    let Expected {
        status: expected_status,
        code: expected_code,
        error_code: expected_error_code,
        message: expected_message,
    } = expected;
    assert_eq!(
        status, expected_status,
        "case {case}: expected HTTP {expected_status}, got {status} {body}"
    );
    assert_eq!(
        body["__type"], expected_code,
        "case {case}: expected {expected_code}, got {body}"
    );
    match expected_error_code {
        Some(expected_error_code) => assert_eq!(
            body["errorCode"], expected_error_code,
            "case {case}: expected errorCode {expected_error_code}, got {body}"
        ),
        None => assert!(
            body.get("errorCode").is_none(),
            "case {case}: this error class carries no errorCode member, got {body}"
        ),
    }
    let message = body["message"].as_str().unwrap_or_default();
    assert_eq!(
        message, expected_message,
        "case {case}: expected the fixed sentence {expected_message:?}, got {body}"
    );
    for value in request_values {
        assert!(
            !message.contains(value.as_str()),
            "case {case}: the sentence interpolates nothing of the request, but {value:?} is in \
             {message:?}"
        );
    }
}

/// RULE: a `shardIterator` this service did not issue is an input-format failure — 400
/// `ValidationException`, `errorCode` `InvalidFormat`, with Amazon Keyspaces's fixed
/// sentence — whatever shape the presented value has, while an iterator it DID issue is
/// served.
#[tokio::test]
async fn an_iterator_this_service_did_not_issue_is_an_input_format_failure() {
    let (engine, router) = emulator();
    let seeded = given_stream(&engine, "shop", "orders");
    let values = request_values(&seeded, "shop", "orders");

    // The class spans every way a value of `ShardIterator`'s length bound (1..4096) can
    // fail to be an iterator this service holds: arbitrary text, the shortest and the
    // longest value the model admits, a value shaped like this service's own tokens, one
    // that differs from a real iterator in a single character, and another service's
    // iterator spelling.
    let real = seeded.iterator.clone();
    let mut nearly = real.clone();
    nearly.pop();
    nearly.push(if real.ends_with('a') { 'b' } else { 'a' });
    let cases: Vec<(&str, String)> = vec![
        (
            "arbitrary text",
            format!("not-a-real-iterator-{}", "x".repeat(40)),
        ),
        ("the shortest value the model admits", "x".to_string()),
        (
            "the longest value the model admits",
            "x".repeat(4096),
        ),
        (
            "this service's own token shape, never minted",
            format!("ksstreams-iterator-{}", "0".repeat(80)),
        ),
        ("one character off a real iterator", nearly),
        (
            "another service's iterator spelling",
            format!("arn:aws:dynamodb:{REGION}:000000000000:table/orders/stream/1|1|AAAA"),
        ),
    ];

    for (case, shard_iterator) in cases {
        let (status, body) = call(
            &router,
            "GetRecords",
            &json!({ "shardIterator": shard_iterator }),
        )
        .await;
        assert_refusal(
            case,
            status,
            &body,
            Expected::invalid_shard_iterator(),
            &values,
        );
    }

    // The iterator this service DID issue still reads the shard, so the rule above refuses
    // the request rather than the operation.
    let (status, body) = call(&router, "GetRecords", &json!({ "shardIterator": real })).await;
    assert_eq!(
        status, 200,
        "case \"a real iterator\": an iterator this service issued is served, got {status} {body}"
    );
    assert_eq!(
        body["changeRecords"].as_array().map(Vec::len),
        Some(2),
        "case \"a real iterator\": the read serves what the stream captured, got {body}"
    );
}

/// RULE: a stream or shard this service holds no record of is `ResourceNotFoundException`
/// with Amazon Keyspaces's fixed not-found sentence, interpolating nothing of the request —
/// so the sentence is the same whichever resource, and whichever operation, named it.
#[tokio::test]
async fn a_resource_this_service_does_not_hold_is_the_fixed_not_found() {
    let (engine, router) = emulator();
    let seeded = given_stream(&engine, "shop", "orders");
    let values = request_values(&seeded, "shop", "orders");

    // A well-formed stream ARN of a table nothing ever created, and one of a keyspace
    // nothing ever created: the class is "this service holds no such resource", not one
    // spelling of an absent one.
    let absent_table_arn = ::engine::emulator_arn(
        "cassandra",
        REGION,
        "/keyspace/shop/table/absent/stream/2026-10-30T07:59:02.000",
    );
    let absent_keyspace_arn = ::engine::emulator_arn(
        "cassandra",
        REGION,
        "/keyspace/absent/table/orders/stream/2026-10-30T07:59:02.000",
    );
    let absent_shard = format!("shardId-{:020}-deadbeef", 1_u64);

    let cases: Vec<(&str, &str, Value)> = vec![
        (
            "GetStream on a stream of a table that was never created",
            "GetStream",
            json!({ "streamArn": absent_table_arn }),
        ),
        (
            "GetStream on a stream of a keyspace that was never created",
            "GetStream",
            json!({ "streamArn": absent_keyspace_arn }),
        ),
        (
            "GetShardIterator on a stream that was never created",
            "GetShardIterator",
            json!({
                "streamArn": absent_table_arn,
                "shardId": seeded.shard_id,
                "shardIteratorType": "TRIM_HORIZON",
            }),
        ),
        (
            "GetShardIterator on a shard the stream does not hold",
            "GetShardIterator",
            json!({
                "streamArn": seeded.stream_arn,
                "shardId": absent_shard,
                "shardIteratorType": "LATEST",
            }),
        ),
        (
            "GetStream filtering on a parent shard the stream does not hold",
            "GetStream",
            json!({
                "streamArn": seeded.stream_arn,
                "shardFilter": { "type": "CHILD_SHARDS", "shardId": absent_shard },
            }),
        ),
    ];

    for (case, operation, request) in cases {
        let (status, body) = call(&router, operation, &request).await;
        assert_refusal(case, status, &body, Expected::not_found(), &values);
    }

    // The stream this service DOES hold is still described, so the rule refuses the
    // request rather than the operation.
    let (status, body) = call(
        &router,
        "GetStream",
        &json!({ "streamArn": seeded.stream_arn }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"the stream this service holds\": it must still be described, got {status} {body}"
    );
}

/// RULE: a parameter value, or a combination of them, the operation does not accept is
/// `ValidationException` with Amazon Keyspaces's fixed invalid-parameter sentence — the
/// same sentence whichever parameter is at fault, with the `errorCode` member carrying the
/// class — while the same request with an acceptable value is served.
#[tokio::test]
async fn a_parameter_value_the_operation_does_not_accept_is_the_fixed_invalid_parameters() {
    let (engine, router) = emulator();
    let seeded = given_stream(&engine, "shop", "orders");
    let values = request_values(&seeded, "shop", "orders");

    // One below the shard's own starting sequence number, read back from the shard rather
    // than assumed, so the case stays "older than the shard retains" whatever order ids
    // are minted in.
    let starting: u64 = seeded
        .starting_sequence_number
        .parse()
        .expect("a sequence number is decimal");
    assert!(
        starting > 0,
        "the shard's starting sequence number must leave room below it, got {starting}"
    );
    let trimmed = format!("{:021}", starting - 1);
    // Inside `SequenceNumber`'s 21..48 length bound, and above every sequence number this
    // store has minted, so the shard never held it.
    let never_held = "9".repeat(21);

    // (case, operation, request, the ValidationExceptionType the refusal carries)
    let mut cases: Vec<(String, &str, Value, &str)> = vec![
        (
            "GetStream with a shard filter carrying no type".to_string(),
            "GetStream",
            json!({ "streamArn": seeded.stream_arn, "shardFilter": { "shardId": seeded.shard_id } }),
            "InvalidFormat",
        ),
        (
            "GetStream with a child-shard filter naming no parent".to_string(),
            "GetStream",
            json!({ "streamArn": seeded.stream_arn, "shardFilter": { "type": "CHILD_SHARDS" } }),
            "InvalidFormat",
        ),
        (
            "GetShardIterator at a sequence number the shard never held".to_string(),
            "GetShardIterator",
            json!({
                "streamArn": seeded.stream_arn,
                "shardId": seeded.shard_id,
                "shardIteratorType": "AT_SEQUENCE_NUMBER",
                "sequenceNumber": never_held,
            }),
            "InvalidFormat",
        ),
        (
            "GetShardIterator at a sequence number the shard has trimmed".to_string(),
            "GetShardIterator",
            json!({
                "streamArn": seeded.stream_arn,
                "shardId": seeded.shard_id,
                "shardIteratorType": "AT_SEQUENCE_NUMBER",
                "sequenceNumber": trimmed,
            }),
            "TrimmedDataAccess",
        ),
    ];
    // Both `ShardIteratorType` values the model documents a `sequenceNumber` as required
    // for — the crate's generated catalog of the model's enum, so the table cannot drift
    // from it — with that member omitted.
    for iterator_type in SHARD_ITERATOR_TYPE_VALUES
        .iter()
        .filter(|value| value.ends_with("SEQUENCE_NUMBER"))
    {
        cases.push((
            format!("GetShardIterator {iterator_type} with no sequenceNumber"),
            "GetShardIterator",
            json!({
                "streamArn": seeded.stream_arn,
                "shardId": seeded.shard_id,
                "shardIteratorType": iterator_type,
            }),
            "InvalidFormat",
        ));
    }

    for (case, operation, request, error_code) in cases {
        let (status, body) = call(&router, operation, &request).await;
        assert_refusal(
            &case,
            status,
            &body,
            Expected::invalid_parameters(error_code),
            &values,
        );
    }

    // The same operations with acceptable values are served, so the rule refuses the
    // parameter and not the operation.
    for (case, operation, request) in [
        (
            "ListStreams filtered by keyspace and table",
            "ListStreams",
            json!({ "keyspaceName": "shop", "tableName": "orders" }),
        ),
        (
            "GetStream filtering on a parent shard the stream holds",
            "GetStream",
            json!({
                "streamArn": seeded.stream_arn,
                "shardFilter": { "type": "CHILD_SHARDS", "shardId": seeded.shard_id },
            }),
        ),
        (
            "GetShardIterator at a sequence number the shard holds",
            "GetShardIterator",
            json!({
                "streamArn": seeded.stream_arn,
                "shardId": seeded.shard_id,
                "shardIteratorType": "AT_SEQUENCE_NUMBER",
                "sequenceNumber": seeded.starting_sequence_number,
            }),
        ),
    ] {
        let (status, body) = call(&router, operation, &request).await;
        assert_eq!(
            status, 200,
            "case {case:?}: an acceptable value must be served, got {status} {body}"
        );
    }
}

/// RULE: `ListStreams`'s `tableName` only narrows what `keyspaceName` selects — its own
/// documentation says it "Must be used together with keyspaceName" — so a request that sends
/// it with no `keyspaceName` is refused 400 `ValidationException`, `errorCode`
/// `InvalidFormat`, with Amazon Keyspaces's sentence for that combination, which NAMES the
/// member to supply instead of saying a value is invalid: the remedy is to add a member, not
/// to correct one. The sentence is fixed text spelling the model's member names, so it is the
/// same whichever table name was sent and whatever else the request carried; a request that
/// sends both members, the keyspace alone, or neither is served.
#[tokio::test]
async fn a_table_filter_with_no_keyspace_names_the_member_to_supply() {
    let (engine, router) = emulator();
    let seeded = given_stream(&engine, "shop", "orders");
    given_stream(&engine, "warehouse", "orders");

    // The rows span `TableName` (@length 1..48, pattern ^[a-zA-Z0-9][a-zA-Z0-9_]{0,47}$ —
    // smithy_query(query="operation", operation="ListStreams")): the shortest and the
    // longest name the bound admits, a mixed-case name with digits and underscores, and a
    // name a seeded stream really follows, each sent alone and then with `maxResults` at
    // each end of its own published range (1..100).
    let longest = format!("t{}", "9".repeat(47));
    let mut cases: Vec<(String, Value)> = Vec::new();
    for table_name in ["7", "orders", "Daily_Rollup_2024", longest.as_str()] {
        assert!(
            (1..=48).contains(&table_name.chars().count()),
            "the row's table name must be inside the modelled length bound, got {table_name:?}"
        );
        cases.push((
            format!("tableName {table_name:?} alone"),
            json!({ "tableName": table_name }),
        ));
        cases.push((
            format!("tableName {table_name:?} with maxResults at the bottom of its range"),
            json!({ "tableName": table_name, "maxResults": 1 }),
        ));
        cases.push((
            format!("tableName {table_name:?} with maxResults at the top of its range"),
            json!({ "tableName": table_name, "maxResults": 100 }),
        ));
    }

    for (case, request) in cases {
        let (status, body) = call(&router, "ListStreams", &request).await;
        // Nothing of the request may reach the sentence, the table name it carries least of
        // all: that name is the one value a caller might expect to be quoted back.
        let mut values = request_values(&seeded, "shop", "orders");
        values.push(
            request["tableName"]
                .as_str()
                .expect("every row filters on a table name")
                .to_string(),
        );
        assert_refusal(
            &case,
            status,
            &body,
            Expected::keyspace_name_required(),
            &values,
        );
    }

    // The combination is what is refused, not the filtering: the pair, the keyspace on its
    // own and no filter at all each enumerate, and each sees only the streams it selects.
    for (case, request, streams) in [
        (
            "both members",
            json!({ "keyspaceName": "shop", "tableName": "orders" }),
            1,
        ),
        ("the keyspace alone", json!({ "keyspaceName": "shop" }), 1),
        ("no filter at all", json!({}), 2),
    ] {
        let (status, body) = call(&router, "ListStreams", &request).await;
        assert_eq!(
            status, 200,
            "case {case:?}: this filtering must be served, got {status} {body}"
        );
        assert_eq!(
            body["streams"].as_array().map(Vec::len),
            Some(streams),
            "case {case:?}: expected {streams} stream(s), got {body}"
        );
    }
}

/// AWS's boundary validator opens its message with the number of clauses it found; one
/// value broke one constraint in every row below.
const ONE_VALIDATION_ERROR: &str = "1 validation error detected: ";

/// The expression `KeyspaceName` and `TableName` are stated as having to match: the model's
/// `@pattern` (^[a-zA-Z0-9][a-zA-Z0-9_]{0,47}$ — smithy_query(query="operation",
/// operation="ListStreams")) with the anchors that say "the whole value" dropped, which is
/// what the sentence around it already says.
const NAME_PATTERN_AS_STATED: &str = "[a-zA-Z0-9][a-zA-Z0-9_]{0,47}";

/// RULE: a value the framework READ and then found outside a constraint the model declares
/// is refused 400 `ValidationException` with AWS's boundary-validator envelope — `N
/// validation error(s) detected: Value '<value>' at '<member path>' failed to satisfy
/// constraint: <requirement>` — and a `@pattern` requirement in it quotes the model's
/// expression WITHOUT the whole-value anchors, whichever member of whichever operation
/// carried the value.
#[tokio::test]
async fn a_value_outside_a_modelled_constraint_is_stated_as_awss_validator_states_it() {
    let (engine, router) = emulator();
    let seeded = given_stream(&engine, "shop", "orders");

    // The rows span the constraint classes this service's models declare and the members
    // they sit on, read from smithy_query(query="operation", operation=…): the
    // KeyspaceName/TableName `@pattern`, `@length` on a token and on a sequence number, and
    // `@range` on each operation's own `maxResults` — on both of its ends.
    // (case, operation, request, the clause the refusal states)
    let rows: Vec<(&str, &str, Value, String)> = vec![
        (
            "a keyspace name the pattern does not admit",
            "ListStreams",
            json!({ "keyspaceName": "_probe_absent" }),
            format!(
                "Value '_probe_absent' at 'keyspaceName' failed to satisfy constraint: \
                 Member must satisfy regular expression pattern: {NAME_PATTERN_AS_STATED}"
            ),
        ),
        (
            "a table name the pattern does not admit",
            "ListStreams",
            json!({ "keyspaceName": "shop", "tableName": "orders-archive" }),
            format!(
                "Value 'orders-archive' at 'tableName' failed to satisfy constraint: \
                 Member must satisfy regular expression pattern: {NAME_PATTERN_AS_STATED}"
            ),
        ),
        (
            "maxResults below ListStreams's range",
            "ListStreams",
            json!({ "maxResults": 0 }),
            "Value '0' at 'maxResults' failed to satisfy constraint: Member must have value \
             greater than or equal to 1"
                .to_string(),
        ),
        (
            "maxResults above ListStreams's range",
            "ListStreams",
            json!({ "maxResults": 101 }),
            "Value '101' at 'maxResults' failed to satisfy constraint: Member must have value \
             less than or equal to 100"
                .to_string(),
        ),
        (
            "a nextToken shorter than its length bound",
            "ListStreams",
            json!({ "nextToken": "t".repeat(79) }),
            format!(
                "Value '{}' at 'nextToken' failed to satisfy constraint: Member must have \
                 length greater than or equal to 80",
                "t".repeat(79)
            ),
        ),
        (
            "maxResults above GetRecords's own range",
            "GetRecords",
            json!({ "shardIterator": seeded.iterator, "maxResults": 1001 }),
            "Value '1001' at 'maxResults' failed to satisfy constraint: Member must have value \
             less than or equal to 1000"
                .to_string(),
        ),
        (
            "a sequence number shorter than its length bound",
            "GetShardIterator",
            json!({
                "streamArn": seeded.stream_arn,
                "shardId": seeded.shard_id,
                "shardIteratorType": "AT_SEQUENCE_NUMBER",
                "sequenceNumber": "1",
            }),
            "Value '1' at 'sequenceNumber' failed to satisfy constraint: Member must have \
             length greater than or equal to 21"
                .to_string(),
        ),
    ];

    for (case, operation, request, clause) in rows {
        let (status, body) = call(&router, operation, &request).await;
        assert_eq!(
            status, CLIENT_FAULT_STATUS,
            "case {case:?}: expected HTTP {CLIENT_FAULT_STATUS}, got {status} {body}"
        );
        assert_eq!(
            body["__type"], "ValidationException",
            "case {case:?}: expected ValidationException, got {body}"
        );
        let message = body["message"].as_str().unwrap_or_default();
        assert_eq!(
            message,
            format!("{ONE_VALIDATION_ERROR}{clause}"),
            "case {case:?}: expected AWS's validator envelope, got {body}"
        );
        // The anchors a whole-value pattern is written with are not part of the expression
        // a caller is told to match, so no requirement states one.
        assert!(
            !message.contains('^') && !message.contains('$'),
            "case {case:?}: a stated requirement carries no whole-value anchor, got {message:?}"
        );
    }

    // A value every constraint admits is served, so the rule above refuses the value and
    // not the member.
    for (case, operation, request) in [
        (
            "a keyspace name the pattern admits",
            "ListStreams",
            json!({ "keyspaceName": "shop", "maxResults": 100 }),
        ),
        (
            "a sequence number of the modelled length",
            "GetShardIterator",
            json!({
                "streamArn": seeded.stream_arn,
                "shardId": seeded.shard_id,
                "shardIteratorType": "AT_SEQUENCE_NUMBER",
                "sequenceNumber": seeded.starting_sequence_number,
            }),
        ),
    ] {
        let (status, body) = call(&router, operation, &request).await;
        assert_eq!(
            status, 200,
            "case {case:?}: a value inside every bound must be served, got {status} {body}"
        );
    }
}

/// RULE: a value whose JSON class the modelled member it is bound to cannot be read from
/// never becomes a value, so it is refused at the deserialization layer with
/// `SerializationException` — whose capital-`Message` names the class sent and the modelled
/// type it could not be read as — while a value that WAS read and then broke a modelled
/// rule is a `ValidationException` instead.
#[tokio::test]
async fn a_value_no_modelled_member_can_be_read_from_is_a_serialization_failure() {
    let (engine, router) = emulator();
    let seeded = given_stream(&engine, "shop", "orders");

    // The rows span the JSON classes a caller can put in a member's place against the
    // modelled types this service's four inputs declare — an integer member, a string
    // member and a structure member — with at least one row on every operation.
    // (case, operation, request, the sentence the refusal states)
    let cases: Vec<(&str, &str, Value, &str)> = vec![
        (
            "GetRecords maxResults as text",
            "GetRecords",
            json!({ "shardIterator": seeded.iterator, "maxResults": "100" }),
            "STRING_VALUE cannot be converted to Integer",
        ),
        (
            "GetRecords maxResults as a flag",
            "GetRecords",
            json!({ "shardIterator": seeded.iterator, "maxResults": true }),
            "BOOLEAN_VALUE cannot be converted to Integer",
        ),
        (
            "GetRecords maxResults as a list",
            "GetRecords",
            json!({ "shardIterator": seeded.iterator, "maxResults": [100] }),
            "ARRAY_VALUE cannot be converted to Integer",
        ),
        (
            "GetRecords maxResults as a fraction",
            "GetRecords",
            json!({ "shardIterator": seeded.iterator, "maxResults": 1.5 }),
            "NUMBER_VALUE cannot be converted to Integer",
        ),
        (
            "GetRecords shardIterator as a number",
            "GetRecords",
            json!({ "shardIterator": 7 }),
            "NUMBER_VALUE cannot be converted to String",
        ),
        (
            "GetStream shardFilter as text",
            "GetStream",
            json!({ "streamArn": seeded.stream_arn, "shardFilter": "CHILD_SHARDS" }),
            "STRING_VALUE cannot be converted to Structure",
        ),
        (
            "GetShardIterator shardId as a list",
            "GetShardIterator",
            json!({
                "streamArn": seeded.stream_arn,
                "shardId": [seeded.shard_id],
                "shardIteratorType": "LATEST",
            }),
            "ARRAY_VALUE cannot be converted to String",
        ),
        (
            "ListStreams keyspaceName as an object",
            "ListStreams",
            json!({ "keyspaceName": { "name": "shop" } }),
            "OBJECT_VALUE cannot be converted to String",
        ),
    ];

    for (case, operation, request, sentence) in cases {
        let (status, body) = call(&router, operation, &request).await;
        assert_eq!(
            status, CLIENT_FAULT_STATUS,
            "case {case}: expected HTTP {CLIENT_FAULT_STATUS}, got {status} {body}"
        );
        assert_eq!(
            body["__type"], "SerializationException",
            "case {case}: a value that never became a value is the protocol's failure, got \
             {body}"
        );
        assert_eq!(
            body["Message"].as_str(),
            Some(sentence),
            "case {case}: expected the sentence {sentence:?} under the capital-Message member, \
             got {body}"
        );
    }

    // A value of the class the member IS read from is served — so the rule refuses the
    // value, not the member.
    for (case, request) in [
        (
            "maxResults as a number",
            json!({ "shardIterator": seeded.iterator, "maxResults": 100 }),
        ),
        (
            "maxResults absent",
            json!({ "shardIterator": seeded.iterator }),
        ),
    ] {
        let (status, body) = call(&router, "GetRecords", &request).await;
        assert_eq!(
            status, 200,
            "case {case:?}: a readable value must be served, got {status} {body}"
        );
    }

    // A value that WAS read and then broke the modelled `@range` is the other class: it
    // carries no capital-`Message`, because the request never failed to deserialize.
    let (status, body) = call(
        &router,
        "GetRecords",
        &json!({ "shardIterator": seeded.iterator, "maxResults": 0 }),
    )
    .await;
    assert_eq!(
        status, CLIENT_FAULT_STATUS,
        "case \"maxResults below the modelled range\": expected HTTP {CLIENT_FAULT_STATUS}, got \
         {status} {body}"
    );
    assert_ne!(
        body["__type"], "SerializationException",
        "case \"maxResults below the modelled range\": a value that was read is a constraint \
         refusal, got {body}"
    );
    assert!(
        body.get("Message").is_none(),
        "case \"maxResults below the modelled range\": only a serialization refusal carries the \
         capital-Message member, got {body}"
    );
}

/// RULE: a `streamArn` that is not an ARN naming a stream of an Amazon Keyspaces table is
/// an input-FORMAT failure — 400 `ValidationException`, `errorCode` `InvalidFormat`, with
/// Amazon Keyspaces's fixed invalid-ARN sentence — whichever operation carries it, while a
/// well-formed ARN nothing is stored under is the not-found class instead.
#[tokio::test]
async fn a_stream_arn_that_names_no_stream_is_an_input_format_failure() {
    let (engine, router) = emulator();
    let seeded = given_stream(&engine, "shop", "orders");
    let values = request_values(&seeded, "shop", "orders");

    // The class spans every way a value inside `StreamArn`'s length bound (37..1024) can
    // fail to name a stream: text that is no ARN at all, an ARN of another vendor, a
    // Keyspaces ARN that stops short of a stream, one whose path segments are misspelled,
    // one missing ARN fields, one with an empty stream label, and this stream's own ARN
    // with the vendor swapped.
    let malformed: Vec<(&str, String)> = vec![
        (
            "arbitrary text the length bound admits",
            format!("not-an-arn-{}", "x".repeat(40)),
        ),
        (
            "another vendor's stream ARN",
            format!(
                "arn:aws:dynamodb:{REGION}:000000000000:table/orders/stream/2026-10-30T07:59:02.000"
            ),
        ),
        (
            "a Keyspaces table ARN, naming no stream",
            ::engine::emulator_arn("cassandra", REGION, "/keyspace/shop/table/orders"),
        ),
        (
            "a Keyspaces ARN whose path segments are misspelled",
            ::engine::emulator_arn(
                "cassandra",
                REGION,
                "/keyspaces/shop/tables/orders/streams/2026-10-30T07:59:02.000",
            ),
        ),
        (
            "an ARN with fields missing",
            format!("arn:aws:cassandra:{REGION}:000000000000"),
        ),
        (
            "a stream ARN with an empty label",
            ::engine::emulator_arn("cassandra", REGION, "/keyspace/shop/table/orders/stream/"),
        ),
        (
            "this stream's ARN with the vendor swapped",
            seeded.stream_arn.replace(":cassandra:", ":cassandra-streams:"),
        ),
    ];

    for (case, stream_arn) in malformed {
        assert!(
            stream_arn.len() >= 37,
            "case {case}: the value must clear StreamArn's 37-character minimum so the \
             operation answers it, got {} characters",
            stream_arn.len()
        );
        for (operation, request) in [
            ("GetStream", json!({ "streamArn": stream_arn })),
            (
                "GetShardIterator",
                json!({
                    "streamArn": stream_arn,
                    "shardId": seeded.shard_id,
                    "shardIteratorType": "TRIM_HORIZON",
                }),
            ),
        ] {
            let (status, body) = call(&router, operation, &request).await;
            assert_refusal(
                &format!("{operation} with {case}"),
                status,
                &body,
                Expected::invalid_stream_arn(),
                &values,
            );
        }
    }

    // A well-formed stream ARN nothing is stored under is the OTHER class: the value is
    // one this service could have issued, so the caller is told the resource is missing
    // rather than that the ARN is wrong.
    let absent = ::engine::emulator_arn(
        "cassandra",
        REGION,
        "/keyspace/shop/table/absent/stream/2026-10-30T07:59:02.000",
    );
    let (status, body) = call(&router, "GetStream", &json!({ "streamArn": absent })).await;
    assert_refusal(
        "GetStream with a well-formed ARN of a stream nothing created",
        status,
        &body,
        Expected::not_found(),
        &values,
    );

    // The stream's real ARN is still served by both operations, so the rule refuses the
    // value and not the operation.
    for (case, operation, request) in [
        (
            "GetStream with this stream's ARN",
            "GetStream",
            json!({ "streamArn": seeded.stream_arn }),
        ),
        (
            "GetShardIterator with this stream's ARN",
            "GetShardIterator",
            json!({
                "streamArn": seeded.stream_arn,
                "shardId": seeded.shard_id,
                "shardIteratorType": "TRIM_HORIZON",
            }),
        ),
    ] {
        let (status, body) = call(&router, operation, &request).await;
        assert_eq!(
            status, 200,
            "case {case:?}: this stream's ARN must be served, got {status} {body}"
        );
    }
}

/// RULE: a `nextToken` this service never issued is an input-FORMAT failure with Amazon
/// Keyspaces's fixed invalid-token sentence, on every paginated operation, while a token it
/// DID issue for another filtering of the enumeration is refused with the filtering-changed
/// sentence instead — and the token issued for THIS query still resumes it. Both sentences
/// are fixed text that names nothing of the request.
#[tokio::test]
async fn a_next_token_no_query_can_resume_is_an_input_format_failure() {
    let (engine, router) = emulator();
    let seeded = given_stream(&engine, "shop", "orders");
    given_stream(&engine, "shop", "invoices");
    let values = request_values(&seeded, "shop", "orders");

    // A token this service really issued, for the unfiltered enumeration: two streams are
    // seeded, so a page of one leaves a continuation.
    let (status, page) = call(&router, "ListStreams", &json!({ "maxResults": 1 })).await;
    assert_eq!(
        status, 200,
        "the first page must be served, got {status} {page}"
    );
    let issued = page["nextToken"]
        .as_str()
        .unwrap_or_else(|| panic!("a partial enumeration carries a nextToken, got {page}"))
        .to_string();

    // The class spans the ways a token cannot resume a query, with the refusal each one
    // earns: the shortest and the longest value `StreamArnToken`'s 80..3000 bound admits
    // and a value shaped like this service's own tokens, none of them ever minted, against
    // a token this service DID issue presented under another filtering.
    let unresumable: Vec<(&str, String, Expected)> = vec![
        (
            "the shortest value the model admits",
            "z".repeat(80),
            Expected::invalid_next_token(),
        ),
        (
            "the longest value the model admits",
            "z".repeat(3000),
            Expected::invalid_next_token(),
        ),
        (
            "this service's own token shape, never minted",
            format!("ksstreams-page-{}", "0".repeat(80)),
            Expected::invalid_next_token(),
        ),
        (
            "a token issued under another filtering",
            issued.clone(),
            Expected::filter_changed(),
        ),
    ];

    for (case, next_token, expected) in unresumable {
        for (operation, request) in [
            (
                "ListStreams",
                json!({ "keyspaceName": "shop", "maxResults": 1, "nextToken": next_token }),
            ),
            (
                "GetStream",
                json!({ "streamArn": seeded.stream_arn, "nextToken": next_token }),
            ),
        ] {
            let (status, body) = call(&router, operation, &request).await;
            assert_refusal(
                &format!("{operation} with {case}"),
                status,
                &body,
                expected,
                &values,
            );
        }
    }

    // The token this service issued for THIS query still resumes it, so the rule refuses
    // the token and not pagination.
    let (status, resumed) = call(
        &router,
        "ListStreams",
        &json!({ "maxResults": 1, "nextToken": issued }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"the token this query issued\": it must resume the enumeration, got {status} \
         {resumed}"
    );
    assert_eq!(
        resumed["streams"].as_array().map(Vec::len),
        Some(1),
        "case \"the token this query issued\": the next page carries the next stream, got \
         {resumed}"
    );
}
