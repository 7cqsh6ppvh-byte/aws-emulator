// SPDX-License-Identifier: CC0-1.0

//! What a user pool with an accepted `userAuthEvents` log delivery WRITES into a destination
//! that is NOT a log group: the OBJECT an Amazon S3 bucket receives, and the PUT RECORD an
//! Amazon Data Firehose delivery stream is handed.
//!
//! The rule under test: a pool whose feature plan includes the source and whose threat
//! protection is active exports every event it logs to EVERY destination its `userAuthEvents`
//! configuration names — "choose `INFO` with one of `CloudWatchLogsConfiguration`,
//! `FirehoseConfiguration`, or `S3Configuration`" (`LogConfigurationType.LogLevel`) — and each
//! kind of destination has to receive the record as ITS OWN consumer reads one. A bucket is
//! read by listing it and fetching its objects, so a record delivered there is the gzipped
//! newline-delimited log file a reader of a bucket of vended logs fetches, under the published
//! object layout (`AWSLogs/<account-id>/<service>/<region>/<yyyy>/<MM>/<dd>/<HH>/`, the area
//! the delivery's own grant on that bucket covers); a delivery stream is read through whatever
//! destination the stream itself delivers to, so a record delivered there is one put record
//! that stream then delivers on. The record is the same document the log-group destination
//! receives ([`super::user_auth_events_log_export`] pins that shape): `eventSource`
//! `USER_AUTH_EVENTS`, `logSourceId.userPoolId`, and a `message` naming the logged event.
//!
//! The rows span what the rule generalises over rather than one recorded sign-in: WHICH
//! surface terminated the attempt (the self-service and the administrative sign-in, a
//! self-service registration), WHAT outcome it reached (completed, refused), WHICH bucket the
//! pool points at (one, another, none), and WHICH kind of destination receives the record.
//!
//! Every service is mounted on ONE engine exactly as the assembled emulator mounts them, so
//! the bucket the pool writes into is the bucket Amazon S3 serves its own `ListObjectsV2` and
//! `GetObject` from, and the records are read back only through those operations.

use std::collections::BTreeSet;
use std::io::Read;
use std::time::Duration;

use bytes::Bytes;
use serde_json::{json, Map, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::log_delivery_configuration::{call, ok};
use crate::log_delivery_destinations::{
    account, bucket_arn, given_bucket, json_rpc, router, set, user_auth_events, REGION,
};

/// A password satisfying a default pool's password policy, and one no user holds.
const GOOD_PASSWORD: &str = "Passw0rd!2024";
const WRONG_PASSWORD: &str = "N0tTheP4ssword!";

/// The `AdvancedSecurityModeType` value threat protection logs activity under
/// (`smithy_query(query="shape",shape="AdvancedSecurityModeType")`).
const AUDIT: &str = "AUDIT";

/// The `eventSource` of every exported user-activity record.
const USER_AUTH_EVENTS: &str = "USER_AUTH_EVENTS";

/// The `EventType` values the rows below export, and the outcomes an attempt reaches
/// (`EventResponseType`).
const SIGN_IN: &str = "SignIn";
const SIGN_UP: &str = "SignUp";
const PASS: &str = "Pass";
const FAIL: &str = "Fail";

/// The challenge results a password sign-in records.
const PASSWORD_SUCCESS: &str = "Password:Success";
const PASSWORD_FAILURE: &str = "Password:Failure";

/// How long a condition the clock owes is looked at before the test gives up, and how often
/// it is looked at. Generous: what is under test is THAT the delivery is made, never how fast
/// this host makes it.
const CONDITION_DEADLINE: Duration = Duration::from_secs(60);
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// What a delivered log file's name ends with: the exported records, gzipped.
const LOG_FILE_SUFFIX: &str = ".log.gz";

/// The prefix every exported log file of this account's pools lands under in a destination
/// bucket.
///
/// Written out here rather than read off the service, so what the suite requires of a
/// delivered object is stated independently of how the key is built: the `AWSLogs` root an
/// audit pipeline reads a bucket of vended logs under, the account the records are of, the
/// service that sent them, and the Region.
fn delivered_prefix() -> String {
    format!("AWSLogs/{}/cognito-idp/{REGION}/", account())
}

/// Dispatch one Amazon S3 REST request through the router, path style, and answer its status
/// and body.
///
/// A request's SigV4 credential scope is what routes it to the object store; the signature is
/// never checked here, because the suite's router turns request authentication off.
async fn s3(router: &MultiServiceRouter, method: &str, path: &str) -> (u16, Vec<u8>) {
    let request = http::Request::builder()
        .method(method)
        .uri(path)
        .header("host", format!("s3.{REGION}.amazonaws.com"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/s3/aws4_request, \
                 SignedHeaders=host;x-amz-date, Signature=0000"
            ),
        )
        .body(Bytes::new())
        .expect("the request is well formed");
    let response = router.dispatch(request).await;
    (response.status().as_u16(), response.body().to_vec())
}

/// Every object key `bucket` holds, read through Amazon S3's own `ListObjectsV2`.
async fn keys_in_bucket(router: &MultiServiceRouter, bucket: &str) -> BTreeSet<String> {
    let (status, body) = s3(router, "GET", &format!("/{bucket}?list-type=2")).await;
    let listing = String::from_utf8_lossy(&body).to_string();
    assert_eq!(
        status, 200,
        "ListObjectsV2({bucket}) must be served, got {status} with {listing:?}"
    );
    listing
        .split("<Key>")
        .skip(1)
        .filter_map(|tail| tail.split("</Key>").next())
        .map(str::to_string)
        .collect()
}

/// The records the object `key` of `bucket` carries: the object's bytes, decompressed, read as
/// the newline-delimited JSON a delivered log file is.
async fn records_in_object(
    router: &MultiServiceRouter,
    case: &str,
    bucket: &str,
    key: &str,
) -> Vec<Value> {
    let (status, body) = s3(router, "GET", &format!("/{bucket}/{key}")).await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetObject({bucket}/{key}) must serve the object, got {status}"
    );
    let mut decoded = String::new();
    flate2::read::GzDecoder::new(body.as_slice())
        .read_to_string(&mut decoded)
        .unwrap_or_else(|error| {
            panic!("case {case:?}: the object {key:?} must be a gzip stream: {error}")
        });
    decoded
        .lines()
        .map(|line| {
            serde_json::from_str(line).unwrap_or_else(|error| {
                panic!("case {case:?}: every line of {key:?} must be JSON ({error}): {line:?}")
            })
        })
        .collect()
}

/// Every record `bucket` holds, over every object in it, with the key each arrived under.
async fn delivered(router: &MultiServiceRouter, case: &str, bucket: &str) -> Vec<(String, Value)> {
    let mut found = Vec::new();
    for key in keys_in_bucket(router, bucket).await {
        for record in records_in_object(router, case, bucket, &key).await {
            found.push((key.clone(), record));
        }
    }
    found
}

/// A pool and its app client, and the user every attempt below is made for.
struct Fixture {
    user_pool_id: String,
    client_id: String,
}

/// Create a pool on the Plus feature plan running threat protection in `mode`, one app client
/// admitting the password flows, and one `CONFIRMED` user holding [`GOOD_PASSWORD`].
async fn given_pool(router: &MultiServiceRouter, mode: &str, username: &str) -> Fixture {
    let mut pool = Map::new();
    pool.insert("PoolName".to_string(), json!("exported-activity-pool"));
    pool.insert("UserPoolTier".to_string(), json!("PLUS"));
    pool.insert(
        "UserPoolAddOns".to_string(),
        json!({ "AdvancedSecurityMode": mode }),
    );
    let created = ok(router, "CreateUserPool", &Value::Object(pool)).await;
    let user_pool_id = created["UserPool"]["Id"]
        .as_str()
        .unwrap_or_else(|| panic!("a minted pool id: {created}"))
        .to_string();
    let created = ok(
        router,
        "CreateUserPoolClient",
        &json!({
            "UserPoolId": user_pool_id,
            "ClientName": "exported-activity-client",
            "GenerateSecret": false,
            "ExplicitAuthFlows": [
                "ALLOW_USER_PASSWORD_AUTH",
                "ALLOW_ADMIN_USER_PASSWORD_AUTH",
                "ALLOW_REFRESH_TOKEN_AUTH",
            ],
        }),
    )
    .await;
    let client_id = created["UserPoolClient"]["ClientId"]
        .as_str()
        .unwrap_or_else(|| panic!("a minted client id: {created}"))
        .to_string();
    ok(
        router,
        "AdminCreateUser",
        &json!({
            "UserPoolId": user_pool_id,
            "Username": username,
            "MessageAction": "SUPPRESS",
        }),
    )
    .await;
    ok(
        router,
        "AdminSetUserPassword",
        &json!({
            "UserPoolId": user_pool_id,
            "Username": username,
            "Password": GOOD_PASSWORD,
            "Permanent": true,
        }),
    )
    .await;
    Fixture {
        user_pool_id,
        client_id,
    }
}

/// Point `user_pool_id`'s `userAuthEvents` delivery at `destination`, and require the set to
/// be accepted.
async fn given_delivery_to(router: &MultiServiceRouter, user_pool_id: &str, destination: Value) {
    let (status, payload) = set(
        router,
        user_pool_id,
        &json!([user_auth_events(destination)]),
    )
    .await;
    assert_eq!(
        status, 200,
        "the delivery must be accepted, got {status} with {payload}"
    );
}

/// Clear `user_pool_id`'s log delivery, so it exports nothing.
async fn given_delivery_cleared(router: &MultiServiceRouter, user_pool_id: &str) {
    let (status, payload) = set(router, user_pool_id, &json!([])).await;
    assert_eq!(
        status, 200,
        "clearing the delivery must be accepted, got {status} with {payload}"
    );
}

/// Which surface a row terminates its attempt through.
#[derive(Clone, Copy, Debug)]
enum Attempt {
    /// `InitiateAuth` `USER_PASSWORD_AUTH`, with the stored password or with a wrong one.
    SignIn(bool),
    /// `AdminInitiateAuth` `ADMIN_USER_PASSWORD_AUTH`: the administrative surface of the same
    /// attempt.
    AdminSignIn(bool),
    /// `SignUp`: a self-service registration of another user through the same app client.
    Registration,
}

impl Attempt {
    /// Make this attempt against `fixture` for `username` and report the status it was
    /// answered with.
    async fn make(self, router: &MultiServiceRouter, fixture: &Fixture, username: &str) -> u16 {
        let (operation, body) = match self {
            Self::SignIn(correct) => (
                "InitiateAuth",
                json!({
                    "ClientId": fixture.client_id,
                    "AuthFlow": "USER_PASSWORD_AUTH",
                    "AuthParameters": {
                        "USERNAME": username,
                        "PASSWORD": if correct { GOOD_PASSWORD } else { WRONG_PASSWORD },
                    },
                }),
            ),
            Self::AdminSignIn(correct) => (
                "AdminInitiateAuth",
                json!({
                    "UserPoolId": fixture.user_pool_id,
                    "ClientId": fixture.client_id,
                    "AuthFlow": "ADMIN_USER_PASSWORD_AUTH",
                    "AuthParameters": {
                        "USERNAME": username,
                        "PASSWORD": if correct { GOOD_PASSWORD } else { WRONG_PASSWORD },
                    },
                }),
            ),
            Self::Registration => (
                "SignUp",
                json!({
                    "ClientId": fixture.client_id,
                    "Username": username,
                    "Password": GOOD_PASSWORD,
                }),
            ),
        };
        call(router, operation, &body).await.0
    }
}

/// What one row expects the delivered record to say about the attempt it made.
#[derive(Debug)]
struct Expected {
    event_type: &'static str,
    event_response: &'static str,
    challenges: Vec<&'static str>,
}

/// The immutable id of the user `username` of `user_pool_id`, read through the operation that
/// reports a user's attributes: a delivered record names the user by that id as well as by
/// name, and this is what the pool itself says it is.
async fn user_sub(router: &MultiServiceRouter, user_pool_id: &str, username: &str) -> String {
    let user = ok(
        router,
        "AdminGetUser",
        &json!({ "UserPoolId": user_pool_id, "Username": username }),
    )
    .await;
    user["UserAttributes"]
        .as_array()
        .and_then(|attributes| {
            attributes
                .iter()
                .find(|attribute| attribute["Name"] == json!("sub"))?
                .get("Value")?
                .as_str()
                .map(str::to_string)
        })
        .unwrap_or_else(|| panic!("the pool must report the sub of {username:?}: {user}"))
}

/// Assert that `record` is the record `expected` describes, for the attempt `username`
/// (holding `sub`) made against `fixture`.
fn assert_record(
    case: &str,
    record: &Value,
    fixture: &Fixture,
    (username, sub): (&str, &str),
    expected: &Expected,
) {
    let string_at = |pointer: &str| -> Option<String> {
        record
            .pointer(pointer)
            .and_then(Value::as_str)
            .map(str::to_string)
    };
    assert_eq!(
        string_at("/eventSource").as_deref(),
        Some(USER_AUTH_EVENTS),
        "case {case:?}: expected eventSource {USER_AUTH_EVENTS}, got {record}"
    );
    assert_eq!(
        string_at("/logSourceId/userPoolId").as_deref(),
        Some(fixture.user_pool_id.as_str()),
        "case {case:?}: expected the record to name the pool it is about, got {record}"
    );
    for (member, expected_value) in [
        ("eventType", expected.event_type),
        ("eventResponse", expected.event_response),
        ("userName", username),
        ("userSub", sub),
        ("userPoolId", fixture.user_pool_id.as_str()),
        ("clientId", fixture.client_id.as_str()),
    ] {
        let found = string_at(&format!("/message/{member}"));
        assert_eq!(
            found.as_deref(),
            Some(expected_value),
            "case {case:?}: expected message.{member} to be {expected_value:?}, got {found:?} \
             in {record}"
        );
    }
    let event_id = string_at("/message/eventId").unwrap_or_default();
    assert!(
        !event_id.is_empty(),
        "case {case:?}: the record must carry the id of the event it exports, got {record}"
    );
    let challenges: Vec<&str> = record
        .pointer("/message/challenges")
        .and_then(Value::as_array)
        .map(|entries| entries.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    assert_eq!(
        challenges, expected.challenges,
        "case {case:?}: expected the challenges {:?}, got {challenges:?} in {record}",
        expected.challenges
    );
}

/// RULE: every terminated attempt a pool with threat protection active logs is delivered into
/// the Amazon S3 destination its `userAuthEvents` configuration names, as ONE object carrying
/// ONE record, under the published object layout — whichever surface terminated it and
/// whatever outcome it reached.
#[tokio::test]
async fn each_terminated_attempt_is_delivered_into_the_destination_bucket() {
    let router = router();
    let bucket = "cognito-exported-activity";
    given_bucket(&router, bucket).await;
    let username = "marker-user";
    let fixture = given_pool(&router, AUDIT, username).await;
    given_delivery_to(
        &router,
        &fixture.user_pool_id,
        json!({ "S3Configuration": { "BucketArn": bucket_arn(bucket) } }),
    )
    .await;

    // (case, the attempt, the user it is made for, what the delivered record says)
    let rows: Vec<(&str, Attempt, &str, Expected)> = vec![
        (
            "a self-service sign-in with the stored password",
            Attempt::SignIn(true),
            username,
            Expected {
                event_type: SIGN_IN,
                event_response: PASS,
                challenges: vec![PASSWORD_SUCCESS],
            },
        ),
        (
            "a self-service sign-in with a password the user does not hold",
            Attempt::SignIn(false),
            username,
            Expected {
                event_type: SIGN_IN,
                event_response: FAIL,
                challenges: vec![PASSWORD_FAILURE],
            },
        ),
        (
            "an administrative sign-in with the stored password",
            Attempt::AdminSignIn(true),
            username,
            Expected {
                event_type: SIGN_IN,
                event_response: PASS,
                challenges: vec![PASSWORD_SUCCESS],
            },
        ),
        (
            "an administrative sign-in with a password the user does not hold",
            Attempt::AdminSignIn(false),
            username,
            Expected {
                event_type: SIGN_IN,
                event_response: FAIL,
                challenges: vec![PASSWORD_FAILURE],
            },
        ),
        (
            "a self-service registration",
            Attempt::Registration,
            "registered-user",
            Expected {
                event_type: SIGN_UP,
                event_response: PASS,
                challenges: Vec::new(),
            },
        ),
    ];

    let prefix = delivered_prefix();
    let mut already: BTreeSet<String> = BTreeSet::new();
    for (case, attempt, attempted_for, expected) in rows {
        let status = attempt.make(&router, &fixture, attempted_for).await;
        // The outcome the record reports is the one the call reached: a completed attempt is
        // answered, a refused one is an HTTP 400 of this API.
        let expected_status = if expected.event_response == PASS { 200 } else { 400 };
        assert_eq!(
            status, expected_status,
            "case {case:?}: expected the attempt itself to be answered {expected_status}, got \
             {status}"
        );

        let keys = keys_in_bucket(&router, bucket).await;
        let written: Vec<String> = keys.difference(&already).cloned().collect();
        assert_eq!(
            written.len(),
            1,
            "case {case:?}: the attempt must leave exactly one new object, got {written:?} \
             beside {already:?}"
        );
        let key = &written[0];
        assert!(
            key.starts_with(&prefix) && key.ends_with(LOG_FILE_SUFFIX),
            "case {case:?}: expected the object under {prefix:?} and ending {LOG_FILE_SUFFIX:?}, \
             got {key:?}"
        );
        assert!(
            key.contains(&fixture.user_pool_id),
            "case {case:?}: expected the file name to identify the pool {:?}, got {key:?}",
            fixture.user_pool_id
        );
        let records = records_in_object(&router, case, bucket, key).await;
        assert_eq!(
            records.len(),
            1,
            "case {case:?}: one terminated attempt is one record, got {records:?}"
        );
        let sub = user_sub(&router, &fixture.user_pool_id, attempted_for).await;
        assert_record(
            case,
            &records[0],
            &fixture,
            (attempted_for, &sub),
            &expected,
        );
        already = keys;
    }

    // Reading the destination changes nothing a later caller sees: every object delivered so
    // far is still there, and no record was consumed by having been read.
    let records = delivered(&router, "after every row", bucket).await;
    assert_eq!(
        records.len(),
        already.len(),
        "the bucket must still hold one record per delivered object, got {records:?}"
    );
    let outcomes: Vec<&str> = records
        .iter()
        .filter_map(|(_, record)| record.pointer("/message/eventResponse"))
        .filter_map(Value::as_str)
        .collect();
    assert_eq!(
        (
            outcomes.iter().filter(|outcome| **outcome == PASS).count(),
            outcomes.iter().filter(|outcome| **outcome == FAIL).count(),
        ),
        (3, 2),
        "the bucket must hold the attempts by the outcome each reached, got {outcomes:?}"
    );
}

/// RULE: the stored configuration decides WHICH bucket each record goes into and whether it
/// goes at all, read when the record is written — so clearing the delivery stops it for the
/// attempts made while it is cleared, re-pointing it moves the records to the other bucket,
/// and a bucket the pool does not name receives none.
#[tokio::test]
async fn the_stored_destination_decides_which_bucket_receives_each_record() {
    let router = router();
    let first = "cognito-exported-first";
    let second = "cognito-exported-second";
    given_bucket(&router, first).await;
    given_bucket(&router, second).await;
    let username = "marker-user";
    let fixture = given_pool(&router, AUDIT, username).await;

    // (case, the bucket the delivery is set to before the attempt, the records each bucket
    // holds after it)
    let rows: [(&str, Option<&str>, usize, usize); 5] = [
        ("delivery pointed at the first bucket", Some(first), 1, 0),
        ("a second attempt under the same delivery", Some(first), 2, 0),
        ("delivery cleared", None, 2, 0),
        ("delivery re-pointed at the second bucket", Some(second), 2, 1),
        ("delivery pointed back at the first", Some(first), 3, 1),
    ];

    for (case, destination, expected_first, expected_second) in rows {
        match destination {
            Some(bucket) => {
                given_delivery_to(
                    &router,
                    &fixture.user_pool_id,
                    json!({ "S3Configuration": { "BucketArn": bucket_arn(bucket) } }),
                )
                .await;
            }
            None => given_delivery_cleared(&router, &fixture.user_pool_id).await,
        }
        let status = Attempt::SignIn(true)
            .make(&router, &fixture, username)
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the sign-in itself must succeed whatever the delivery is"
        );
        for (bucket, expected) in [(first, expected_first), (second, expected_second)] {
            let records = delivered(&router, case, bucket).await;
            assert_eq!(
                records.len(),
                expected,
                "case {case:?}: expected {bucket} to hold {expected} records, got {records:?}"
            );
        }
    }
}

/// RULE: a destination of the third kind receives the record the same way — an Amazon Data
/// Firehose delivery stream is handed it as one put record, which that stream then delivers
/// into the destination it was created against.
#[tokio::test]
async fn a_delivery_stream_destination_is_handed_the_record() {
    let case = "an Amazon Data Firehose delivery stream";
    let router = router();
    let stream = "cognito-exported-activity-stream";
    let sink = "cognito-exported-stream-sink";
    given_bucket(&router, sink).await;
    given_delivery_stream(&router, stream, sink).await;
    let username = "marker-user";
    let fixture = given_pool(&router, AUDIT, username).await;
    given_delivery_to(
        &router,
        &fixture.user_pool_id,
        json!({
            "FirehoseConfiguration": {
                "StreamArn": format!(
                    "arn:aws:firehose:{REGION}:{}:deliverystream/{stream}",
                    account()
                ),
            }
        }),
    )
    .await;

    let status = Attempt::SignIn(true)
        .make(&router, &fixture, username)
        .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the sign-in itself must succeed"
    );

    // The stream delivers what it is given into its own destination, so the record is read
    // back out of the bucket that stream was created against — looked at until the delivery
    // the clock owes has been made, never after a wait of a fixed length.
    let deadline = ::tokio::time::Instant::now() + CONDITION_DEADLINE;
    let keys = loop {
        let keys = keys_in_bucket(&router, sink).await;
        if !keys.is_empty() {
            break keys;
        }
        assert!(
            ::tokio::time::Instant::now() < deadline,
            "case {case:?}: the stream must deliver the record into {sink:?}, which holds no \
             object"
        );
        ::tokio::time::sleep(POLL_INTERVAL).await;
    };
    let mut records: Vec<Value> = Vec::new();
    for key in &keys {
        let (status, body) = s3(&router, "GET", &format!("/{sink}/{key}")).await;
        assert_eq!(
            status, 200,
            "case {case:?}: GetObject({sink}/{key}) must serve the object, got {status}"
        );
        let text = String::from_utf8_lossy(&body).to_string();
        records.extend(
            text.lines()
                .filter_map(|line| serde_json::from_str::<Value>(line).ok()),
        );
    }
    assert_eq!(
        records.len(),
        1,
        "case {case:?}: one terminated attempt is one record, got {records:?}"
    );
    let sub = user_sub(&router, &fixture.user_pool_id, username).await;
    assert_record(
        case,
        &records[0],
        &fixture,
        (username, &sub),
        &Expected {
            event_type: SIGN_IN,
            event_response: PASS,
            challenges: vec![PASSWORD_SUCCESS],
        },
    );
}

/// Create the Amazon Data Firehose stream `name`, delivering uncompressed into `sink` under
/// the shortest buffering `BufferingHints` admits, so what the case above waits for is the
/// stream's own delivery span and nothing longer; then wait until Firehose reports it
/// `ACTIVE`.
async fn given_delivery_stream(router: &MultiServiceRouter, name: &str, sink: &str) {
    let (status, payload) = json_rpc(
        router,
        "firehose",
        "Firehose_20150804",
        "CreateDeliveryStream",
        &json!({
            "DeliveryStreamName": name,
            "DeliveryStreamType": "DirectPut",
            "ExtendedS3DestinationConfiguration": {
                "RoleARN": format!("arn:aws:iam::{}:role/firehose-delivery", account()),
                "BucketARN": format!("arn:aws:s3:::{sink}"),
                "CompressionFormat": "UNCOMPRESSED",
                "BufferingHints": { "SizeInMBs": 1, "IntervalInSeconds": 0 },
            },
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "CreateDeliveryStream({name}) must succeed, got {status} with {payload}"
    );
    let deadline = ::tokio::time::Instant::now() + CONDITION_DEADLINE;
    loop {
        let (_, described) = json_rpc(
            router,
            "firehose",
            "Firehose_20150804",
            "DescribeDeliveryStream",
            &json!({ "DeliveryStreamName": name }),
        )
        .await;
        let reported = described["DeliveryStreamDescription"]["DeliveryStreamStatus"].clone();
        if reported == json!("ACTIVE") {
            return;
        }
        assert!(
            ::tokio::time::Instant::now() < deadline,
            "CreateDeliveryStream({name}): the stream must become ACTIVE, got {reported}"
        );
        ::tokio::time::sleep(POLL_INTERVAL).await;
    }
}
