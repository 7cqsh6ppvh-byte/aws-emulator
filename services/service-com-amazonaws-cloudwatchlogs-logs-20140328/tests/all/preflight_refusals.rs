// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the refusals CloudWatch Logs decides BEFORE it resolves anything
//! against its store: the checks an operation makes on a value on its own face.
//!
//! The rule under test, over every surface that applies it: an identifier that is not an
//! identifier of the kind the member takes — a value that is no ARN, an ARN that is no log
//! group's, a name longer than a log group name may be, a blank identifier, a filter value
//! outside the set an operation accepts — names no resource that could exist, so the operation
//! refuses it where it reads it, with the class and the sentence that surface states, instead
//! of resolving it and reporting whatever the lookup says. A client told the resource is
//! missing retries or re-creates; a client told the parameter is wrong fixes its request.
//!
//! Each test spans what the rule generalises over rather than one request: every operation of
//! the surface, and several ways one value fails to be the identifier the member takes. The
//! BOUNDARY of each rule is a row as well — a value of the right form naming a resource the
//! account does not hold is still a missing resource, and one naming a resource it holds is
//! still served — so a test that passes by refusing everything cannot.
//!
//! Every case drives the service the way a client does — `POST /` with
//! `X-Amz-Target: Logs_20140328.<Operation>` through the router that mounts it — so a response
//! a handler does not compute cannot pass.

use serde_json::{json, Value};

use service_com_amazonaws_cloudwatchlogs_logs_20140328::state::log_group_arn;

use crate::harness::{Logs, REGION};

/// The codes these refusals are answered under.
const INVALID_PARAMETER: &str = "InvalidParameterException";
const VALIDATION: &str = "ValidationException";
const NOT_FOUND: &str = "ResourceNotFoundException";

/// The sentences the service states, spelled here rather than read off the service so each
/// test pins the text instead of restating whatever the service produced.
const INVALID_ARN: &str = "Invalid ARN";
const INVALID_RESOURCE_ARN: &str = "Invalid resourceArn";
const BLANK_LOG_GROUP: &str = "LogGroup cannot be empty.";
const LOG_NAME_TOO_LONG: &str =
    "Invalid LogGroup or LogStream, both must have length less than or equal to 512.";

/// The longest log group name CloudWatch Logs holds, from the `@length` the model declares on
/// `LogGroupName` (1..512) — the bound a name arriving on `logGroupIdentifier` is held to even
/// though that member is bounded wider (`LogGroupIdentifier`, 1..2048).
const MAX_LOG_GROUP_NAME_CHARS: usize = 512;

/// The longest value `logGroupIdentifier` and `filterLogGroupArn` take, from the `@length` the
/// model declares on each (1..2048).
const MAX_IDENTIFIER_CHARS: usize = 2048;

/// A log group the account holds, created so every "the account does not hold it" row below is
/// about the identifier rather than about an empty store.
async fn held_group(logs: &Logs, name: &str) -> String {
    logs.ok("CreateLogGroup", &json!({"logGroupName": name}))
        .await;
    log_group_arn(REGION, name, false)
}

/// An anomaly detector the account holds, watching `group_arn`.
async fn held_detector(logs: &Logs, group_arn: &str) -> String {
    logs.ok(
        "CreateLogAnomalyDetector",
        &json!({"logGroupArnList": [group_arn]}),
    )
    .await
    .get("anomalyDetectorArn")
    .and_then(Value::as_str)
    .unwrap_or_else(|| panic!("a create answers anomalyDetectorArn"))
    .to_string()
}

/// Every operation that addresses an anomaly detector by `anomalyDetectorArn` refuses a value
/// that is no ARN as the parameter it is, before the detector is resolved — while an ARN of
/// the form the member takes, naming a detector the account does not hold, is still a missing
/// resource, and the detector it does hold is still readable after every refusal.
#[tokio::test]
async fn an_arn_member_handed_something_that_is_no_arn_is_refused_before_resolution() {
    let logs = Logs::new();
    let group = held_group(&logs, "/preflight/detected").await;
    let held = held_detector(&logs, &group).await;

    // (case, a value that holds no ARN). Each one is inside the member's own character class
    // (`AnomalyDetectorArn`, `@pattern ^[\w#+=/:,.@-]*$`), so the modelled walk admits it and
    // the operation's own ARN parse is what refuses it; the blank value fails that member's
    // `@length` minimum instead, and holds no ARN either.
    let no_arn: Vec<(&str, String)> = vec![
        ("a bare word", "detector-1".to_string()),
        ("a path", "preflight/detected".to_string()),
        ("the blank value", String::new()),
        ("an ARN prefix with no fields", "arn:".to_string()),
        ("an ARN missing its account and resource", "arn:aws:logs".to_string()),
        (
            "a value longer than the member takes",
            "a".repeat(MAX_IDENTIFIER_CHARS + 1),
        ),
    ];

    for (case, value) in &no_arn {
        // One row per operation that resolves an `anomalyDetectorArn`: the read, the delete,
        // the update, the finding-suppression write and the anomaly enumeration.
        let requests: Vec<(&str, Value)> = vec![
            (
                "GetLogAnomalyDetector",
                json!({"anomalyDetectorArn": value}),
            ),
            (
                "DeleteLogAnomalyDetector",
                json!({"anomalyDetectorArn": value}),
            ),
            (
                "UpdateLogAnomalyDetector",
                json!({"anomalyDetectorArn": value, "enabled": true}),
            ),
            (
                "UpdateAnomaly",
                json!({"anomalyDetectorArn": value, "anomalyId": "a".repeat(36)}),
            ),
            ("ListAnomalies", json!({"anomalyDetectorArn": value})),
        ];
        for (operation, body) in &requests {
            let (code, message) = logs.refusal(operation, body).await;
            assert_eq!(
                (code.as_str(), message.as_str()),
                (INVALID_PARAMETER, INVALID_ARN),
                "case {case} ({operation}): expected {INVALID_PARAMETER} {INVALID_ARN:?}, got \
                 {code} {message:?}"
            );
        }
    }

    // The boundary: an ARN of the form the member takes, for a detector nothing minted, is a
    // resource that is not there — and names the ARN that was looked for.
    let absent = format!(
        "arn:aws:logs:{REGION}:{}:anomaly-detector:ffffffff-ffff-ffff-ffff-ffffffffffff",
        engine::emulator_account_id()
    );
    let (code, message) = logs
        .refusal(
            "GetLogAnomalyDetector",
            &json!({"anomalyDetectorArn": &absent}),
        )
        .await;
    assert_eq!(
        (code.as_str(), message.as_str()),
        (
            NOT_FOUND,
            format!("The specified ARN does not exist or already deleted : {absent}").as_str()
        ),
        "case an ARN of the form for a detector nothing minted: got {code} {message:?}"
    );

    // Nothing a refused call touched: the detector the account holds reads back.
    let read = logs
        .ok("GetLogAnomalyDetector", &json!({"anomalyDetectorArn": held}))
        .await;
    assert_eq!(
        read.get("logGroupArnList").and_then(Value::as_array),
        Some(&vec![json!(group)]),
        "case the held detector: every refusal left it as it was, got {read}"
    );
}

/// `ListLogAnomalyDetectors` reads `filterLogGroupArn` as the ARN of a log group: a value
/// outside the form such an ARN is written in is refused as the ARN it is not, whichever field
/// of it is not a log group ARN's — while an ARN of that form is resolved, to a missing
/// resource or to the detectors of the group it names.
#[tokio::test]
async fn a_log_group_filter_outside_the_arn_form_is_refused_as_the_arn_it_is_not() {
    const LIST: &str = "ListLogAnomalyDetectors";
    let logs = Logs::new();
    let group = held_group(&logs, "/preflight/filtered").await;
    let held = held_detector(&logs, &group).await;
    let account = engine::emulator_account_id();

    // (case, a value that is not the ARN of a log group). Every row is inside the member's own
    // character class (`LogGroupArn`, `@pattern ^[\w#+=/:,.@-]*$`), so each reaches the
    // operation; the field each one gets wrong is a different one.
    let not_a_group_arn: Vec<(&str, String)> = vec![
        ("not an ARN at all", "preflight/filtered".to_string()),
        (
            "another service's resource",
            "arn:aws:s3:::preflight-bucket".to_string(),
        ),
        ("another kind of this service's resource", held.clone()),
        (
            "a log stream of the group",
            format!("{group}:log-stream:preflight-stream"),
        ),
        (
            "no log group name at all",
            format!("arn:aws:logs:{REGION}:{account}:log-group:"),
        ),
        (
            "a name no log group name can be",
            format!("arn:aws:logs:{REGION}:{account}:log-group:preflight,filtered@x"),
        ),
        (
            "a name longer than a log group name may be",
            format!(
                "arn:aws:logs:{REGION}:{account}:log-group:{}",
                "a".repeat(MAX_LOG_GROUP_NAME_CHARS + 1)
            ),
        ),
        (
            "a Region field that is no Region label",
            format!("arn:aws:logs:EU-WEST-2:{account}:log-group:preflight"),
        ),
        (
            "no Region field",
            format!("arn:aws:logs::{account}:log-group:preflight"),
        ),
        (
            "an account field that is no account id",
            format!("arn:aws:logs:{REGION}:123:log-group:preflight"),
        ),
        (
            "no account field",
            format!("arn:aws:logs:{REGION}::log-group:preflight"),
        ),
        (
            "the resource written with another separator",
            format!("arn:aws:logs:{REGION}:{account}:log-group/preflight"),
        ),
        (
            "a value longer than the member takes",
            format!(
                "arn:aws:logs:{REGION}:{account}:log-group:{}",
                "a".repeat(MAX_IDENTIFIER_CHARS)
            ),
        ),
        ("the blank value", String::new()),
    ];

    for (case, filter) in &not_a_group_arn {
        let (code, message) = logs
            .refusal(LIST, &json!({"filterLogGroupArn": filter}))
            .await;
        assert_eq!(
            (code.as_str(), message.as_str()),
            (INVALID_PARAMETER, INVALID_ARN),
            "case {case}: expected {INVALID_PARAMETER} {INVALID_ARN:?}, got {code} {message:?}"
        );
    }

    // The boundary: an ARN of the form, for a group the account does not hold, is a missing
    // resource; for the group it does hold, the detectors of that group are enumerated.
    let (code, message) = logs
        .refusal(
            LIST,
            &json!({"filterLogGroupArn": log_group_arn(REGION, "/preflight/never-created", false)}),
        )
        .await;
    assert_eq!(
        (code.as_str(), message.as_str()),
        (NOT_FOUND, "The specified log group does not exist."),
        "case an ARN of the form naming a group the account does not hold: got {code} {message:?}"
    );
    let listed = logs.ok(LIST, &json!({"filterLogGroupArn": group})).await;
    let arns: Vec<&str> = listed
        .get("anomalyDetectors")
        .and_then(Value::as_array)
        .map(|rows| {
            rows.iter()
                .filter_map(|row| row.get("anomalyDetectorArn").and_then(Value::as_str))
                .collect()
        })
        .unwrap_or_default();
    assert_eq!(
        arns,
        vec![held.as_str()],
        "case the group the account holds: its detector is enumerated, got {listed}"
    );
}

/// The generic resource-tagging surface reads `resourceArn` as an ARN before it reports a
/// modelled constraint of that member, so a value it cannot read as one carries that surface's
/// own sentence — except a value holding NO characters, which has no ARN to read and is
/// reported as the empty value it is.
#[tokio::test]
async fn a_tagging_arn_the_surface_will_not_take_carries_its_own_sentence() {
    let logs = Logs::new();
    let group = held_group(&logs, "/preflight/tagged").await;

    // (case, a resourceArn the surface will not take)
    let refused: Vec<(&str, String)> = vec![
        ("not an ARN at all", "preflight-tagged".to_string()),
        ("an ARN prefix with no fields", "arn:".to_string()),
        (
            "an ARN longer than the member takes",
            format!("arn:aws:logs:{REGION}:{}:log-group:{}", engine::emulator_account_id(), "a".repeat(1011)),
        ),
        (
            "an ARN carrying a character no ARN holds",
            format!("{group}:*"),
        ),
    ];

    for (case, resource_arn) in &refused {
        // One row per operation of the surface: the read, the write and the removal.
        let requests: Vec<(&str, Value)> = vec![
            ("ListTagsForResource", json!({"resourceArn": resource_arn})),
            (
                "TagResource",
                json!({"resourceArn": resource_arn, "tags": {"Owner": "preflight"}}),
            ),
            (
                "UntagResource",
                json!({"resourceArn": resource_arn, "tagKeys": ["Owner"]}),
            ),
        ];
        for (operation, body) in &requests {
            let (code, message) = logs.refusal(operation, body).await;
            assert_eq!(
                (code.as_str(), message.as_str()),
                (VALIDATION, INVALID_RESOURCE_ARN),
                "case {case} ({operation}): expected {VALIDATION} {INVALID_RESOURCE_ARN:?}, got \
                 {code} {message:?}"
            );
        }
    }

    // A member holding no characters at all is reported as the empty value it is, under the
    // operation's own parameter error.
    for operation in ["ListTagsForResource", "TagResource", "UntagResource"] {
        let body = match operation {
            "TagResource" => json!({"resourceArn": "", "tags": {"Owner": "preflight"}}),
            "UntagResource" => json!({"resourceArn": "", "tagKeys": ["Owner"]}),
            _ => json!({"resourceArn": ""}),
        };
        let (code, message) = logs.refusal(operation, &body).await;
        assert_eq!(
            (code.as_str(), message.as_str()),
            (
                INVALID_PARAMETER,
                "1 validation error detected: Value at 'resourceArn' failed to satisfy \
                 constraint: Member must have length greater than or equal to 1"
            ),
            "case a blank resourceArn ({operation}): got {code} {message:?}"
        );
    }

    // The boundary: the ARN of the log group the account holds is served, and tags round-trip
    // through it.
    logs.ok(
        "TagResource",
        &json!({"resourceArn": &group, "tags": {"Owner": "preflight"}}),
    )
    .await;
    let listed = logs
        .ok("ListTagsForResource", &json!({"resourceArn": &group}))
        .await;
    assert_eq!(
        listed.get("tags"),
        Some(&json!({"Owner": "preflight"})),
        "case the group the account holds: the tag written reads back, got {listed}"
    );
}

/// The operations that address a log group by a name-or-ARN `logGroupIdentifier` hold the NAME
/// form to the bound a log group name has, and refuse a BLANK identifier as the log group it
/// names none of — both before the group is resolved, while a name within the bound is
/// resolved as it always was.
#[tokio::test]
async fn an_identifier_no_log_group_name_can_be_is_refused_before_resolution() {
    let logs = Logs::new();
    let group_name = "/preflight/identified";
    let group = held_group(&logs, group_name).await;
    let index_document = json!({"Fields": ["requestId"]}).to_string();

    // One row per operation that addresses a log group by that member, with whatever else the
    // request requires: the index-policy write, delete and read, the data-protection read and
    // delete, the transformer read and delete, the log-stream listing, the event reads and the
    // field-index read.
    let addressing: Vec<(&str, Value)> = vec![
        ("DeleteIndexPolicy", json!({})),
        ("PutIndexPolicy", json!({"policyDocument": index_document})),
        ("DescribeIndexPolicies", json!({})),
        ("DescribeFieldIndexes", json!({})),
        ("GetDataProtectionPolicy", json!({})),
        ("DeleteDataProtectionPolicy", json!({})),
        ("GetTransformer", json!({})),
        ("DeleteTransformer", json!({})),
        ("DescribeLogStreams", json!({})),
        ("FilterLogEvents", json!({})),
        ("GetLogGroupFields", json!({})),
        ("GetLogEvents", json!({"logStreamName": "preflight-stream"})),
    ];

    /// The body `operation` takes to address the log group `identifier` names: the two
    /// field-index reads name their groups in a LIST, the rest on the scalar member.
    fn addressed(operation: &str, extra: &Value, identifier: &str) -> Value {
        let mut body = extra.clone();
        let object = body
            .as_object_mut()
            .unwrap_or_else(|| panic!("case {operation}: the request body is an object"));
        if matches!(operation, "DescribeIndexPolicies" | "DescribeFieldIndexes") {
            object.insert("logGroupIdentifiers".to_string(), json!([identifier]));
        } else {
            object.insert("logGroupIdentifier".to_string(), json!(identifier));
        }
        body
    }

    // (case, a name longer than a log group name may be). Each is inside the member's own
    // bound (1..2048), so the modelled walk admits it and the operation's own reading of the
    // name is what refuses it.
    let too_long: Vec<(&str, String)> = vec![
        (
            "one character past the name bound",
            "a".repeat(MAX_LOG_GROUP_NAME_CHARS + 1),
        ),
        ("a name of a thousand characters", "b".repeat(1_000)),
        (
            "a name as long as the member takes",
            "c".repeat(MAX_IDENTIFIER_CHARS),
        ),
    ];
    for (case, identifier) in &too_long {
        for (operation, extra) in &addressing {
            let body = addressed(operation, extra, identifier);
            let (code, message) = logs.refusal(operation, &body).await;
            assert_eq!(
                (code.as_str(), message.as_str()),
                (INVALID_PARAMETER, LOG_NAME_TOO_LONG),
                "case {case} ({operation}): expected {INVALID_PARAMETER} {LOG_NAME_TOO_LONG:?}, \
                 got {code} {message:?}"
            );
        }
    }

    // A BLANK identifier is no name and no ARN: the surface states that there is no log group
    // there, as the request-validation failure it is. The two reads that name their groups in
    // a list carry the element's own clause instead, so they are not rows here.
    for (operation, extra) in &addressing {
        if matches!(*operation, "DescribeIndexPolicies" | "DescribeFieldIndexes") {
            continue;
        }
        let body = addressed(operation, extra, "");
        let (code, message) = logs.refusal(operation, &body).await;
        assert_eq!(
            (code.as_str(), message.as_str()),
            (VALIDATION, BLANK_LOG_GROUP),
            "case a blank identifier ({operation}): expected {VALIDATION} {BLANK_LOG_GROUP:?}, \
             got {code} {message:?}"
        );
    }

    // The boundary: a name AT the bound is a name, so it is resolved — to the group the
    // account does not hold — and the group it does hold is still read by name and by ARN.
    let at_bound = "d".repeat(MAX_LOG_GROUP_NAME_CHARS);
    let code = logs
        .err(
            "DeleteIndexPolicy",
            &json!({"logGroupIdentifier": &at_bound}),
        )
        .await;
    assert_eq!(
        code, NOT_FOUND,
        "case a name at the bound: it is a name, so it is resolved, got {code}"
    );
    for (case, identifier) in [("by name", group_name.to_string()), ("by ARN", group.clone())] {
        logs.ok(
            "PutIndexPolicy",
            &json!({"logGroupIdentifier": &identifier, "policyDocument": index_document}),
        )
        .await;
        let read = logs
            .ok(
                "DescribeIndexPolicies",
                &json!({"logGroupIdentifiers": [identifier]}),
            )
            .await;
        assert_eq!(
            read.get("indexPolicies")
                .and_then(Value::as_array)
                .map(Vec::len),
            Some(1),
            "case the held group {case}: the policy written reads back, got {read}"
        );
    }
}

/// The KMS-key association reads `resourceIdentifier` as an ARN before it resolves a target,
/// so a value it cannot parse carries that surface's sentence around the identifier the
/// request submitted — while a well-formed ARN naming neither target kind stays the bad value
/// it is.
#[tokio::test]
async fn a_key_target_identifier_that_is_no_arn_is_refused_as_one_that_would_not_parse() {
    let logs = Logs::new();
    held_group(&logs, "/preflight/encrypted").await;
    let key = format!(
        "arn:aws:kms:{REGION}:{}:key/aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa",
        engine::emulator_account_id()
    );

    // (case, a resourceIdentifier that parses as no ARN)
    let no_arn = [
        ("a bare word", "a"),
        ("a log group name", "/preflight/encrypted"),
        ("an ARN prefix with no fields", "arn:"),
        ("an ARN missing its account and resource", "arn:aws:logs"),
    ];
    for (case, identifier) in no_arn {
        let expected = format!("Failed to parse {identifier} to ARN");
        for (operation, body) in [
            (
                "AssociateKmsKey",
                json!({"resourceIdentifier": identifier, "kmsKeyId": &key}),
            ),
            (
                "DisassociateKmsKey",
                json!({"resourceIdentifier": identifier}),
            ),
        ] {
            let (code, message) = logs.refusal(operation, &body).await;
            assert_eq!(
                (code.as_str(), message.as_str()),
                (VALIDATION, expected.as_str()),
                "case {case} ({operation}): expected {VALIDATION} {expected:?}, got {code} \
                 {message:?}"
            );
        }
    }

    // The boundary: a value that IS an ARN, of neither target kind, is the incorrectly
    // specified parameter it was before — not the ARN the surface could not parse.
    let (code, message) = logs
        .refusal(
            "DisassociateKmsKey",
            &json!({"resourceIdentifier": "arn:aws:s3:::preflight-bucket"}),
        )
        .await;
    assert_eq!(
        code, INVALID_PARAMETER,
        "case a well-formed ARN of neither target kind: got {code} {message:?}"
    );
    assert!(
        !message.starts_with("Failed to parse"),
        "case a well-formed ARN of neither target kind: the ARN parsed, got {message:?}"
    );
}

/// The resource-scoped resource-policy delete states the resource it found no policy for; a
/// delete that NAMES a policy is answered for the policy it named.
#[tokio::test]
async fn a_resource_with_no_policy_is_refused_for_the_resource_arn() {
    const DELETE: &str = "DeleteResourcePolicy";
    let logs = Logs::new();

    // Several log groups the account holds, differing in the characters a log group name
    // admits, so the sentence is shown to carry nothing of the resource it is about.
    for name in [
        "/preflight/policy-free",
        "preflight-policy-free",
        "/a/deeply/nested/#policy-free",
    ] {
        let group = held_group(&logs, name).await;
        let (code, message) = logs
            .refusal(DELETE, &json!({"resourceArn": &group}))
            .await;
        assert_eq!(
            (code.as_str(), message.as_str()),
            (NOT_FOUND, "No policy found for ResourceArn"),
            "case {name}: a resource carrying no policy, got {code} {message:?}"
        );

        // Naming a policy asks for that policy, which is what the refusal is then about.
        let (code, message) = logs
            .refusal(
                DELETE,
                &json!({"resourceArn": &group, "policyName": "preflight"}),
            )
            .await;
        assert_eq!(
            (code.as_str(), message.as_str()),
            (NOT_FOUND, "Policy with name [preflight] does not exist."),
            "case {name} naming a policy: got {code} {message:?}"
        );
    }
}

/// `DescribeImportTaskBatches` reads its status filter before it resolves the import: a status
/// the filter does not accept is refused with the accepted set, whether or not the account
/// holds the import the request names.
#[tokio::test]
async fn a_batch_status_filter_outside_the_accepted_set_is_refused_before_resolution() {
    const DESCRIBE: &str = "DescribeImportTaskBatches";
    const EXPECTED: &str = "BatchStatus must be one of: IN_PROGRESS, COMPLETED, FAILED";
    let logs = Logs::new();

    // The one `ImportStatus` value a BATCH is never selected by, named on its own and beside
    // statuses the filter does accept.
    let filters = [
        json!(["CANCELLED"]),
        json!(["IN_PROGRESS", "CANCELLED"]),
        json!(["CANCELLED", "COMPLETED", "FAILED"]),
    ];
    for filter in filters {
        let (code, message) = logs
            .refusal(
                DESCRIBE,
                &json!({
                    "importId": "c0000000-0000-4000-8000-00000000000c",
                    "batchImportStatus": filter,
                }),
            )
            .await;
        assert_eq!(
            (code.as_str(), message.as_str()),
            (INVALID_PARAMETER, EXPECTED),
            "case {filter}: expected {INVALID_PARAMETER} {EXPECTED:?}, got {code} {message:?}"
        );
    }

    // The boundary: a filter naming only statuses it accepts leaves the import to be resolved,
    // and an import the account does not hold is the missing resource it is.
    let (code, message) = logs
        .refusal(
            DESCRIBE,
            &json!({
                "importId": "c0000000-0000-4000-8000-00000000000c",
                "batchImportStatus": ["IN_PROGRESS", "COMPLETED", "FAILED"],
            }),
        )
        .await;
    assert_eq!(
        (code.as_str(), message.as_str()),
        (NOT_FOUND, "No matching import found."),
        "case a filter of accepted statuses: the import is resolved, got {code} {message:?}"
    );
}
