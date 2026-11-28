// SPDX-License-Identifier: CC0-1.0

//! The BODY a refusal of a modelled constraint is carried in, end to end over the
//! wire.
//!
//! RULE: `ValidationException` requires three members, so every refusal this
//! service states carries all three —
//! `smithy_query(query="shape",shape="ValidationException",
//! model_path="services/service-com-amazonaws-location-locationservice/smithy-model/com-amazonaws-location-locationservice.json")`
//! reports `Message` (`jsonName` "message"), `Reason` (`jsonName` "reason",
//! `ValidationExceptionReason`) and `FieldList` (`jsonName` "fieldList", a list of
//! `ValidationExceptionField{Name, Message}`) all `required`. `reason` names the
//! class of failure from that enum — `FieldValidationFailed` ("The input is present
//! and parsable, but it is otherwise invalid") for a value that broke a rule,
//! `Missing` ("The required input is missing") for a member the request never
//! carried — and `fieldList` carries one entry per offending member, whose `name`
//! is where in the request that member sits and whose `message` is the clause the
//! body states about it.
//!
//! WHERE a member sits is spelled the way this API spells a member path: each
//! member as the model spells it, and an element of a list member by that member
//! followed by the element's ZERO-BASED index in square brackets
//! (`DeviceIds[1]`). The SENTENCE quotes the offending member's own name, which for
//! a member of a nested structure is the leaf (`Location`) while the entry names
//! the whole path (`OutputOptions.Location`).
//!
//! Every call goes through the shared harness (`crate::harness`) as a separate HTTP
//! request, so what is asserted is the wire body a client reads.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{call, emulator, Answer};

/// The `ValidationExceptionReason` a value that was present and broke a rule is
/// reported under.
const FIELD_VALIDATION_FAILED: &str = "FieldValidationFailed";

/// The `ValidationExceptionReason` a member the request never carried is reported
/// under.
const MISSING: &str = "Missing";

/// `Id`, the shape every device and geofence identifier of this API targets:
/// `smithy_query(query="shape",shape="Id")` reports `@length` 1..100 and this
/// `@pattern`.
const ID_PATTERN: &str = r"^[-._\p{L}\p{N}]+$";

/// `ResourceName`, the shape every named resource of this API targets:
/// `smithy_query(query="shape",shape="ResourceName")` reports `@length` 1..100 and
/// this `@pattern`.
const RESOURCE_NAME_PATTERN: &str = r"^[-._\w]+$";

/// `JobOutputOptions$Location`'s `@pattern`, from
/// `smithy_query(query="shape",shape="JobOutputOptions")`: an S3 ARN, or an `s3://`
/// URI ending in `/`.
const JOB_OUTPUT_LOCATION_PATTERN: &str = r"^(arn:aws(-[a-z]+)*:[a-z0-9-]+:[a-z0-9-]*:(\d{12})?:[\w/+=,.-]+|s3://[a-z0-9][a-z0-9._-]{2,254}(/[^/]+)*/)$";

/// `JobInputOptions$Location`'s `@pattern`, from
/// `smithy_query(query="shape",shape="JobInputOptions")`: the same two forms, with
/// the trailing `/` optional.
const JOB_INPUT_LOCATION_PATTERN: &str = r"^(arn:aws(-[a-z]+)*:[a-z0-9-]+:[a-z0-9-]*:(\d{12})?:[\w/+=,.-]+|s3://[a-z0-9][a-z0-9._-]{2,254}(/[^/]+)*/?)$";

/// A value no `Id` and no `ResourceName` admits: `!` is neither a letter, a number,
/// nor one of the three punctuation characters either pattern allows.
const OUTSIDE_EVERY_NAME_PATTERN: &str = "not!a!name";

/// The tracker the list-element rows address. Its own name satisfies
/// `ResourceName`, so the only member a row refuses is the one it means to.
const TRACKER: &str = "RefusalTracker";

/// The geofence collection the geofence row addresses, for the same reason.
const COLLECTION: &str = "RefusalCollection";

/// The map the style-descriptor row addresses, for the same reason.
const MAP: &str = "RefusalMap";

/// The sentence a value outside its member's declared pattern is refused with.
fn pattern_sentence(subject: &str, pattern: &str) -> String {
    format!("'{subject}' must match regex {pattern}")
}

/// A `StartJob` request every member of which satisfies the model, so a row can
/// break exactly one of them.
///
/// Members from `smithy_query(query="operation",operation="StartJob")`: `Action`,
/// `ExecutionRoleArn`, `InputOptions` and `OutputOptions` are `required`, `Name` is
/// not.
fn start_job_request() -> Value {
    json!({
        "Action": "ValidateAddress",
        "ExecutionRoleArn": "arn:aws:iam::123456789012:role/location-batch-job",
        "InputOptions": { "Location": "s3://job-input-bucket/batch/", "Format": "Parquet" },
        "OutputOptions": { "Location": "s3://job-output-bucket/batch/", "Format": "Parquet" },
        "Name": "well-formed-name"
    })
}

/// `start_job_request` with the member at `pointer` replaced by `value` — the one
/// member a row breaks.
fn start_job_with(path: &[&str], value: Value) -> Value {
    let mut request = start_job_request();
    let mut at = &mut request;
    for segment in path {
        at = at
            .get_mut(*segment)
            .unwrap_or_else(|| panic!("the valid StartJob request carries {segment}"));
    }
    *at = value;
    request
}

/// One refused request: what it sends, the subject its sentence quotes, and the
/// `fieldList` entry's name — where in the request that member sits.
struct RefusalCase {
    case: &'static str,
    method: &'static str,
    path: String,
    body: Option<Value>,
    /// The subject the sentence quotes, in single quotes on the wire.
    subject: &'static str,
    /// The `fieldList` entry's `name`.
    named: &'static str,
    pattern: &'static str,
}

/// One request refused for a BOUND its value fell outside: what it sends, the
/// sentence the refusal states, and the member it is attributed to.
struct BoundCase {
    case: &'static str,
    method: &'static str,
    path: String,
    body: Option<Value>,
    sentence: String,
    named: &'static str,
}

/// Create the resources the rows address, each under a well-formed name.
async fn seed(router: &MultiServiceRouter) {
    for (case, path, body) in [
        (
            "tracker",
            "/tracking/v0/trackers",
            json!({ "TrackerName": TRACKER }),
        ),
        (
            "geofence collection",
            "/geofencing/v0/collections",
            json!({ "CollectionName": COLLECTION }),
        ),
        (
            "map",
            "/maps/v0/maps",
            json!({ "MapName": MAP, "Configuration": { "Style": "VectorEsriStreets" } }),
        ),
    ] {
        let created = call(router, "POST", path, Some(body)).await;
        assert_eq!(
            created.status, 200,
            "case {case:?}: the {case} must be created, got {} {:?}",
            created.status, created.body
        );
    }
}

/// The `fieldList` of a refusal body, as the pairs a client reads it as.
fn field_list(case: &str, body: &Value) -> Vec<(String, String)> {
    body.get("fieldList")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("case {case:?}: expected a fieldList, got {body}"))
        .iter()
        .map(|entry| {
            let text = |member: &str| {
                entry
                    .get(member)
                    .and_then(Value::as_str)
                    .unwrap_or_else(|| {
                        panic!("case {case:?}: a fieldList entry must carry {member}, got {entry}")
                    })
                    .to_string()
            };
            (text("name"), text("message"))
        })
        .collect()
}

/// Assert the three members every refusal body of this service carries: the
/// sentence, the reason, and one `fieldList` entry naming `named` and stating the
/// same sentence.
fn assert_refusal_body(case: &str, refused: &Answer, sentence: &str, named: &str, reason: &str) {
    assert_eq!(
        refused.status, 400,
        "case {case:?}: expected a 400 refusal, got {} {:?}",
        refused.status, refused.body
    );
    assert_eq!(
        refused.error_code(),
        "ValidationException",
        "case {case:?}: expected error code ValidationException, got {:?} ({:?})",
        refused.error_code(),
        refused.body
    );
    assert_eq!(
        refused.message(),
        sentence,
        "case {case:?}: expected message {sentence:?}, got {:?}",
        refused.message()
    );
    let body = refused.json();
    assert_eq!(
        body.get("reason").and_then(Value::as_str),
        Some(reason),
        "case {case:?}: expected reason {reason:?}, got {body}"
    );
    assert_eq!(
        field_list(case, &body),
        vec![(named.to_string(), sentence.to_string())],
        "case {case:?}: expected fieldList [({named:?}, {sentence:?})], got {body}"
    );
}

/// The rows spanning what the rule generalises over: which part of the request the
/// value arrived in (a URI label, a body member, an element of a body list, a
/// member of a nested structure), which pattern it broke, which operation and
/// resource plane refused it, and where the index of a refused list element sits.
fn refusal_cases() -> Vec<RefusalCase> {
    vec![
        RefusalCase {
            case: "a device id in a URI label",
            method: "GET",
            path: format!(
                "/tracking/v0/trackers/{TRACKER}/devices/{OUTSIDE_EVERY_NAME_PATTERN}/positions/latest"
            ),
            body: None,
            subject: "DeviceId",
            named: "DeviceId",
            pattern: ID_PATTERN,
        },
        RefusalCase {
            case: "a geofence id in a URI label",
            method: "GET",
            path: format!(
                "/geofencing/v0/collections/{COLLECTION}/geofences/{OUTSIDE_EVERY_NAME_PATTERN}"
            ),
            body: None,
            subject: "GeofenceId",
            named: "GeofenceId",
            pattern: ID_PATTERN,
        },
        RefusalCase {
            case: "a map name in a URI label",
            method: "GET",
            path: format!("/maps/v0/maps/{OUTSIDE_EVERY_NAME_PATTERN}/style-descriptor"),
            body: None,
            subject: "MapName",
            named: "MapName",
            pattern: RESOURCE_NAME_PATTERN,
        },
        RefusalCase {
            case: "a resource name in a body member",
            method: "POST",
            path: "/metadata/v0/jobs".to_string(),
            body: Some(start_job_with(
                &["Name"],
                json!(OUTSIDE_EVERY_NAME_PATTERN),
            )),
            subject: "Name",
            named: "Name",
            pattern: RESOURCE_NAME_PATTERN,
        },
        RefusalCase {
            case: "a resource name in another plane's create",
            method: "POST",
            path: "/tracking/v0/trackers".to_string(),
            body: Some(json!({ "TrackerName": OUTSIDE_EVERY_NAME_PATTERN })),
            subject: "TrackerName",
            named: "TrackerName",
            pattern: RESOURCE_NAME_PATTERN,
        },
        RefusalCase {
            case: "the first element of a body list",
            method: "POST",
            path: format!("/tracking/v0/trackers/{TRACKER}/get-positions"),
            body: Some(json!({ "DeviceIds": [OUTSIDE_EVERY_NAME_PATTERN, "good-device"] })),
            subject: "DeviceIds[0]",
            named: "DeviceIds[0]",
            pattern: ID_PATTERN,
        },
        RefusalCase {
            case: "the second element of a body list",
            method: "POST",
            path: format!("/tracking/v0/trackers/{TRACKER}/get-positions"),
            body: Some(json!({ "DeviceIds": ["good-device", OUTSIDE_EVERY_NAME_PATTERN] })),
            subject: "DeviceIds[1]",
            named: "DeviceIds[1]",
            pattern: ID_PATTERN,
        },
        RefusalCase {
            case: "the third element of a body list",
            method: "POST",
            path: format!("/tracking/v0/trackers/{TRACKER}/get-positions"),
            body: Some(json!({
                "DeviceIds": ["good-device", "another-device", OUTSIDE_EVERY_NAME_PATTERN]
            })),
            subject: "DeviceIds[2]",
            named: "DeviceIds[2]",
            pattern: ID_PATTERN,
        },
        RefusalCase {
            case: "a member of a nested structure",
            method: "POST",
            path: "/metadata/v0/jobs".to_string(),
            body: Some(start_job_with(
                &["OutputOptions", "Location"],
                json!("not-a-location"),
            )),
            subject: "Location",
            named: "OutputOptions.Location",
            pattern: JOB_OUTPUT_LOCATION_PATTERN,
        },
        RefusalCase {
            case: "a member of the sibling nested structure",
            method: "POST",
            path: "/metadata/v0/jobs".to_string(),
            body: Some(start_job_with(
                &["InputOptions", "Location"],
                json!("not-a-location"),
            )),
            subject: "Location",
            named: "InputOptions.Location",
            pattern: JOB_INPUT_LOCATION_PATTERN,
        },
    ]
}

#[tokio::test]
async fn a_refused_constraint_carries_the_reason_and_the_field_list_that_names_the_member() {
    let router = emulator();
    seed(&router).await;

    for row in refusal_cases() {
        let refused = call(&router, row.method, &row.path, row.body).await;
        assert_refusal_body(
            row.case,
            &refused,
            &pattern_sentence(row.subject, row.pattern),
            row.named,
            FIELD_VALIDATION_FAILED,
        );
    }
}

#[tokio::test]
async fn a_refused_list_element_is_named_by_its_zero_based_index_at_every_position() {
    let router = emulator();
    seed(&router).await;

    // `BatchGetDevicePosition$DeviceIds` targets `IdList`, whose `@length` is 1..10
    // (`smithy_query(query="operation",operation="BatchGetDevicePosition")`), so a
    // request may carry an element at each of the ten positions and the index is
    // asserted at both published bounds of the list and everywhere between.
    const LONGEST_ACCEPTED_LIST: usize = 10;
    for position in 0..LONGEST_ACCEPTED_LIST {
        let case = format!("the element at position {position}");
        let ids: Vec<String> = (0..LONGEST_ACCEPTED_LIST)
            .map(|index| {
                if index == position {
                    OUTSIDE_EVERY_NAME_PATTERN.to_string()
                } else {
                    format!("device-{index}")
                }
            })
            .collect();
        let refused = call(
            &router,
            "POST",
            &format!("/tracking/v0/trackers/{TRACKER}/get-positions"),
            Some(json!({ "DeviceIds": ids })),
        )
        .await;
        let subject = format!("DeviceIds[{position}]");
        assert_refusal_body(
            &case,
            &refused,
            &pattern_sentence(&subject, ID_PATTERN),
            &subject,
            FIELD_VALIDATION_FAILED,
        );
    }
}

#[tokio::test]
async fn a_value_outside_a_declared_length_or_range_bound_is_refused_in_this_services_wording() {
    let router = emulator();
    seed(&router).await;

    // The bounds are the model's own: `Id` and `ResourceName` are `@length` 1..100,
    // `IdList` is `@length` 1..10 and `ListGeofences$MaxResults` is `@range` 1..100
    // (`smithy_query(query="shape",shape="Id,ResourceName,IdList")`,
    // `smithy_query(query="operation",operation="ListGeofences")`). Each row is one
    // step past a published bound, and the sentence states that bound's own limit
    // rather than the value the request sent.
    let over_long_name = "d".repeat(101);
    let rows: Vec<BoundCase> = vec![
        BoundCase {
            case: "a string one character past its length maximum, in a URI label",
            method: "GET",
            path: format!(
                "/tracking/v0/trackers/{TRACKER}/devices/{over_long_name}/positions/latest"
            ),
            body: None,
            sentence: "'DeviceId' must have length at most 100".to_string(),
            named: "DeviceId",
        },
        BoundCase {
            case: "another plane's label past the same maximum",
            method: "GET",
            path: format!("/geofencing/v0/collections/{COLLECTION}/geofences/{over_long_name}"),
            body: None,
            sentence: "'GeofenceId' must have length at most 100".to_string(),
            named: "GeofenceId",
        },
        BoundCase {
            case: "a map name past the resource-name maximum",
            method: "GET",
            path: format!("/maps/v0/maps/{over_long_name}/style-descriptor"),
            body: None,
            sentence: "'MapName' must have length at most 100".to_string(),
            named: "MapName",
        },
        BoundCase {
            case: "a list one element short of its length minimum",
            method: "POST",
            path: format!("/tracking/v0/trackers/{TRACKER}/get-positions"),
            body: Some(json!({ "DeviceIds": Vec::<String>::new() })),
            sentence: "'DeviceIds' must have length at least 1".to_string(),
            named: "DeviceIds",
        },
        BoundCase {
            case: "a list one element past its length maximum",
            method: "POST",
            path: format!("/tracking/v0/trackers/{TRACKER}/get-positions"),
            body: Some(json!({
                "DeviceIds": (0..11).map(|index| format!("device-{index}")).collect::<Vec<_>>()
            })),
            sentence: "'DeviceIds' must have length at most 10".to_string(),
            named: "DeviceIds",
        },
        BoundCase {
            case: "a page size one below its range minimum",
            method: "POST",
            path: format!("/geofencing/v0/collections/{COLLECTION}/list-geofences"),
            body: Some(json!({ "MaxResults": 0 })),
            sentence: "'MaxResults' must not be less than 1".to_string(),
            named: "MaxResults",
        },
        BoundCase {
            case: "a page size one above its range maximum",
            method: "POST",
            path: format!("/geofencing/v0/collections/{COLLECTION}/list-geofences"),
            body: Some(json!({ "MaxResults": 101 })),
            sentence: "'MaxResults' must not be greater than 100".to_string(),
            named: "MaxResults",
        },
    ];

    for row in rows {
        let case = row.case;
        let refused = call(&router, row.method, &row.path, row.body).await;
        assert_refusal_body(
            case,
            &refused,
            &row.sentence,
            row.named,
            FIELD_VALIDATION_FAILED,
        );
        // The sentence states the model's limit and nothing the request sent.
        assert!(
            !refused.message().contains(&over_long_name)
                && !refused.message().contains("device-0"),
            "case {case:?}: the sentence must echo no value the request sent, got {:?}",
            refused.message()
        );
    }
}

#[tokio::test]
async fn a_value_inside_a_declared_bound_is_served() {
    let router = emulator();
    seed(&router).await;

    // The other side of each bound asserted above: the published limit itself is
    // inside it, so a request at that limit is not refused for it.
    let longest_name = "d".repeat(100);
    for (case, method, path, body) in [
        (
            "a string at its length maximum",
            "GET",
            format!("/tracking/v0/trackers/{TRACKER}/devices/{longest_name}/positions/latest"),
            None,
        ),
        (
            "a list at its length maximum",
            "POST",
            format!("/tracking/v0/trackers/{TRACKER}/get-positions"),
            Some(json!({
                "DeviceIds": (0..10).map(|index| format!("device-{index}")).collect::<Vec<_>>()
            })),
        ),
        (
            "a page size at its range minimum",
            "POST",
            format!("/geofencing/v0/collections/{COLLECTION}/list-geofences"),
            Some(json!({ "MaxResults": 1 })),
        ),
        (
            "a page size at its range maximum",
            "POST",
            format!("/geofencing/v0/collections/{COLLECTION}/list-geofences"),
            Some(json!({ "MaxResults": 100 })),
        ),
    ] {
        let answered = call(&router, method, &path, body).await;
        assert_ne!(
            answered.status, 400,
            "case {case:?}: a value at its published bound is inside it, got {} {:?}",
            answered.status, answered.body
        );
    }
}

#[tokio::test]
async fn an_absent_required_member_is_refused_as_missing_input() {
    let router = emulator();
    seed(&router).await;

    // One row per place a `@required` member is read from: the body of a create, the
    // body of another plane's create, and the body of a read whose required member
    // is a list. The clause is the framework's — this service words a sentence of
    // its own only for a pattern — so the assertions are the body's structure and
    // that the member is named as the MODEL spells it.
    for (case, method, path, member) in [
        (
            "a create whose only required member is absent",
            "POST",
            "/tracking/v0/trackers",
            "TrackerName",
        ),
        (
            "another plane's create",
            "POST",
            "/geofencing/v0/collections",
            "CollectionName",
        ),
        (
            "a read whose required member is a list",
            "POST",
            &format!("/tracking/v0/trackers/{TRACKER}/get-positions"),
            "DeviceIds",
        ),
    ] {
        let refused = call(&router, method, path, Some(json!({}))).await;
        assert_eq!(
            refused.status, 400,
            "case {case:?}: expected a 400 refusal, got {} {:?}",
            refused.status, refused.body
        );
        assert_eq!(
            refused.error_code(),
            "ValidationException",
            "case {case:?}: expected error code ValidationException, got {:?} ({:?})",
            refused.error_code(),
            refused.body
        );
        let body = refused.json();
        assert_eq!(
            body.get("reason").and_then(Value::as_str),
            Some(MISSING),
            "case {case:?}: expected reason {MISSING:?}, got {body}"
        );
        let entries = field_list(case, &body);
        assert_eq!(
            entries
                .iter()
                .map(|(name, _)| name.as_str())
                .collect::<Vec<_>>(),
            vec![member],
            "case {case:?}: expected fieldList to name {member:?}, got {entries:?}"
        );
        assert!(
            refused.message().contains(&format!("'{member}'")),
            "case {case:?}: the message must name {member:?} as the model spells it, got {:?}",
            refused.message()
        );
        assert!(
            refused.message().contains(&entries[0].1),
            "case {case:?}: the body's message must carry the entry's clause {:?}, got {:?}",
            entries[0].1,
            refused.message()
        );
    }
}

#[tokio::test]
async fn a_request_inside_every_constraint_is_not_refused_for_one() {
    let router = emulator();
    seed(&router).await;

    // The other half of the rule: nothing a modelled constraint admits is answered
    // as a refusal of one. Each row is served by its own operation — the read
    // answers 404 for a device with no stored position, the create a 409 for a name
    // already held, the job a 501 while that operation is a stub — and none of them
    // is a 400.
    for (case, method, path, body) in [
        (
            "a well-formed device read",
            "GET",
            format!("/tracking/v0/trackers/{TRACKER}/devices/good-device/positions/latest"),
            None,
        ),
        (
            "a well-formed list read",
            "POST",
            format!("/tracking/v0/trackers/{TRACKER}/get-positions"),
            Some(json!({ "DeviceIds": ["good-device"] })),
        ),
        (
            "a well-formed create",
            "POST",
            "/tracking/v0/trackers".to_string(),
            Some(json!({ "TrackerName": TRACKER })),
        ),
        (
            "a well-formed job request",
            "POST",
            "/metadata/v0/jobs".to_string(),
            Some(start_job_request()),
        ),
    ] {
        let answered = call(&router, method, &path, body).await;
        assert_ne!(
            answered.status, 400,
            "case {case:?}: a request inside every constraint must not be refused for one, \
             got {} {:?}",
            answered.status, answered.body
        );
    }
}
