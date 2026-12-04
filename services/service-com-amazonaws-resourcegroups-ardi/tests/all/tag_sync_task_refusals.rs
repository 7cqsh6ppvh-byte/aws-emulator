// SPDX-License-Identifier: CC0-1.0

//! How this service WORDS and statuses the refusals of its tag-sync-task and tagging
//! paths, and how it answers a request that names no operation of its model.
//!
//! Every request goes through the same `MultiServiceRouter::dispatch` the served emulator
//! uses (the harness is the `resource_group_lifecycle` suite's `Emulator`), so these
//! exercise the whole restJson1 path: routing, boundary validation, the handler, and
//! serialization.
//!
//! The rules under test, each asserted over a TABLE of inputs rather than one row:
//!
//! * a request whose method and URI place it on no operation of this model carries no
//!   action for the layer in front of the service to authorize, so it is refused HTTP 403
//!   under this model's 403 class with that layer's one fixed sentence — never as an
//!   operation this emulator has yet to write;
//! * a task ARN that addresses no tag-sync task this service holds is `NotFoundException`
//!   (404) whose message is the fixed text `Cannot find task: ` followed by the ARN the
//!   request supplied, on every operation that addresses one task by its ARN;
//! * a tag key inside the reserved `aws:` namespace is `BadRequestException` (400) with
//!   the one fixed sentence naming the prefix, on every path a caller supplies tag keys
//!   through;
//! * a constraint one of a tag map's VALUES broke is stated ONCE at the map member, with no
//!   value and with the modelled value shape's whole declared constraint set, however many
//!   entries of that map broke it and however many constraints one value broke.

use serde_json::{json, Value};

use service_com_amazonaws_resourcegroups_ardi::state::{
    MAX_TAG_VALUE_LENGTH, RESERVED_TAG_KEY_PREFIX,
};

use super::group_tags::{group_arn, pct, tag, tag_json};
use super::group_untag::untag;
use super::resource_group_lifecycle::{error_code, Emulator};

/// The whole sentence the layer ahead of this service answers a request it cannot place
/// on one of the model's operations with. Entirely fixed text: it names neither the
/// method, the URI nor any operation.
const UNAUTHORIZABLE_REQUEST: &str = "Unable to determine service/operation name to be authorized";

/// A 26-character id of the form the modelled ARNs are written with (`[a-z0-9]{26}`).
///
/// Source: `smithy_query(query="operation",operation="GetTagSyncTask")` — `TaskArn` is
/// `…:group/<name>/[a-z0-9]{26}/tag-sync-task/[a-z0-9]{26}$`.
fn modelled_id(seed: char) -> String {
    std::iter::repeat_n(seed, 26).collect()
}

/// A task ARN shaped exactly like the modelled `TagSyncTaskArn`, so the boundary validator
/// admits it and the handler decides the answer.
fn task_arn(region: &str, account: &str, group: &str, seed: char) -> String {
    format!(
        "arn:aws:resource-groups:{region}:{account}:group/{group}/{}/tag-sync-task/{}",
        modelled_id(seed),
        modelled_id(seed),
    )
}

/// Requests that name no operation of this model, spanning how a request can miss the
/// routing table: a modelled path reached with a method the model binds elsewhere, a
/// modelled path reached with a method it binds nowhere, and a path the model does not
/// bind at all.
///
/// The method/URI pairs the model DOES bind come from
/// `smithy_query(query="digest")` on this service's model.
fn unroutable_requests() -> Vec<(&'static str, &'static str, &'static str)> {
    vec![
        (
            "a modelled POST path reached with GET",
            "GET",
            "/cancel-tag-sync-task",
        ),
        (
            "another modelled POST path reached with GET",
            "GET",
            "/get-tag-sync-task",
        ),
        (
            "a modelled POST path reached with DELETE",
            "DELETE",
            "/start-tag-sync-task",
        ),
        (
            "the modelled group collection reached with DELETE",
            "DELETE",
            "/groups",
        ),
        (
            "a path this model does not bind at all",
            "POST",
            "/not-an-operation-of-this-service",
        ),
        (
            "a path this model does not bind, reached with GET",
            "GET",
            "/groups/list/extra/segments",
        ),
    ]
}

/// The class that layer refuses such a request under: its own, not one this model declares,
/// since the refusal is made before the request reaches the service.
const UNAUTHORIZABLE_ERROR_TYPE: &str = "AccessDeniedException";

/// RULE: a request that names no operation of this model is refused 403 with the
/// authorization layer's own fixed sentence, reported in the `Message` member every error
/// shape of this model declares, and naming that layer's class in `x-amzn-errortype`.
#[tokio::test]
async fn a_request_naming_no_modelled_operation_is_refused_as_unauthorizable() {
    let emulator = Emulator::new();
    for (case, method, path) in unroutable_requests() {
        let (status, answered, error_type) =
            emulator.dispatch_in("us-east-1", method, path, None).await;
        assert_eq!(
            status, 403,
            "case {case:?}: expected {method} {path} to answer 403, got {status} {answered}",
        );
        assert_eq!(
            answered["Message"].as_str(),
            Some(UNAUTHORIZABLE_REQUEST),
            "case {case:?}: expected the message {UNAUTHORIZABLE_REQUEST:?}, got {answered}",
        );
        assert_eq!(
            error_type.as_deref(),
            Some(UNAUTHORIZABLE_ERROR_TYPE),
            "case {case:?}: expected the x-amzn-errortype {UNAUTHORIZABLE_ERROR_TYPE:?}, \
             got {error_type:?}",
        );
    }
}

/// RULE (the other side of it): a request the model DOES bind is served by its operation,
/// so the 403 fallback never swallows one — each row is answered by the handler or by the
/// boundary validator, never 403 and never 501.
#[tokio::test]
async fn a_request_the_model_binds_is_still_served_by_its_operation() {
    let emulator = Emulator::new();
    emulator.ok("/groups", &json!({ "Name": "routed-group" })).await;
    let arn = group_arn("us-east-1", "routed-group");
    // (case, method, path, body, the status the operation itself answers)
    let served: Vec<(&str, &str, String, Option<Value>, u16)> = vec![
        (
            "a modelled POST with a valid body",
            "POST",
            "/get-group".to_string(),
            Some(json!({ "Group": "routed-group" })),
            200,
        ),
        (
            "a modelled POST whose body breaks a constraint",
            "POST",
            "/list-grouping-statuses".to_string(),
            Some(json!({})),
            400,
        ),
        (
            "a modelled GET whose member is bound to the URI",
            "GET",
            format!("/resources/{}/tags", pct(&arn)),
            None,
            200,
        ),
        (
            "a modelled PUT whose member is bound to the URI",
            "PUT",
            format!("/resources/{}/tags", pct(&arn)),
            Some(json!({ "Tags": { "Stage": "Test" } })),
            200,
        ),
    ];
    for (case, method, path, body, expected) in served {
        let (status, answered, _) = emulator
            .dispatch_in("us-east-1", method, &path, body.as_ref())
            .await;
        assert_eq!(
            status, expected,
            "case {case:?}: expected {method} {path} to be served with {expected}, \
             got {status} {answered}",
        );
    }
}

/// Task ARNs that address no task this service holds, spanning how an ARN can address
/// nothing: a group that exists and one that does not, another account, another partition
/// region, and a group name qualified by an application id.
fn unheld_task_arns() -> Vec<(&'static str, String)> {
    vec![
        (
            "an ARN nothing was minted for, on a group that exists",
            task_arn("us-east-1", "000000000000", "refusal-group", 'a'),
        ),
        (
            "an ARN nothing was minted for, on a group that does not exist",
            task_arn("us-east-1", "000000000000", "never-created", 'b'),
        ),
        (
            "an ARN of another account",
            task_arn("us-east-1", "111111111111", "refusal-group", 'c'),
        ),
        (
            "an ARN of another region",
            task_arn("ap-southeast-2", "000000000000", "refusal-group", 'd'),
        ),
        (
            "an ARN of another partition",
            format!(
                "arn:aws-us-gov:resource-groups:us-gov-west-1:000000000000:group/refusal-group/{}/tag-sync-task/{}",
                modelled_id('e'),
                modelled_id('e'),
            ),
        ),
    ]
}

/// RULE: a task ARN addressing no held task is 404 `NotFoundException` whose message is
/// the fixed text followed by the ARN the request supplied — on BOTH operations that
/// address one task by its ARN, so the wording belongs to the service and not to one
/// handler.
#[tokio::test]
async fn an_unheld_task_arn_is_not_found_with_the_arn_in_its_message() {
    let emulator = Emulator::new();
    emulator
        .ok("/groups", &json!({ "Name": "refusal-group" }))
        .await;
    for (label, arn) in unheld_task_arns() {
        for path in ["/get-tag-sync-task", "/cancel-tag-sync-task"] {
            let case = format!("{path} with {label}");
            let (status, answered) = emulator.call(path, &json!({ "TaskArn": &arn })).await;
            assert_eq!(
                (status, error_code(&answered)),
                (404, "NotFoundException"),
                "case {case:?}: expected 404 NotFoundException, got {status} {answered}",
            );
            let expected = format!("Cannot find task: {arn}");
            assert_eq!(
                answered["Message"].as_str(),
                Some(expected.as_str()),
                "case {case:?}: expected the message {expected:?}, got {answered}",
            );
        }
    }
}

/// RULE: a task ARN the store DOES hold is served by both operations, so the refusal
/// above is decided by the store rather than by the shape of the ARN.
#[tokio::test]
async fn a_held_task_arn_is_served_by_both_operations() {
    let emulator = Emulator::new();
    emulator.ok("/groups", &json!({ "Name": "held-group" })).await;
    let started = emulator
        .ok(
            "/start-tag-sync-task",
            &json!({
                "Group": "held-group",
                "RoleArn": "arn:aws:iam::000000000000:role/ResourceGroupsTagSync",
                "TagKey": "Stage",
                "TagValue": "Test",
            }),
        )
        .await;
    let arn = started["TaskArn"]
        .as_str()
        .unwrap_or_else(|| panic!("expected a TaskArn, got {started}"))
        .to_string();
    let read = emulator
        .ok("/get-tag-sync-task", &json!({ "TaskArn": &arn }))
        .await;
    assert_eq!(
        read["TaskArn"].as_str(),
        Some(arn.as_str()),
        "expected the read to report the stored task, got {read}",
    );
    let (status, answered) = emulator
        .call("/cancel-tag-sync-task", &json!({ "TaskArn": &arn }))
        .await;
    assert_eq!(
        status, 200,
        "expected the held task to be cancellable, got {status} {answered}",
    );
}

/// Tag keys inside the reserved namespace, spanning how much of the key the prefix is,
/// how it is cased and what follows it.
fn reserved_keys() -> Vec<(String, String)> {
    let prefix = RESERVED_TAG_KEY_PREFIX;
    vec![
        ("the bare prefix".to_string(), prefix.to_string()),
        (
            "the prefix with an ordinary suffix".to_string(),
            format!("{prefix}createdBy"),
        ),
        (
            "the prefix in upper case".to_string(),
            format!("{}createdBy", prefix.to_uppercase()),
        ),
        (
            "the prefix with a suffix carrying another colon".to_string(),
            format!("{prefix}cloudformation:stack-name"),
        ),
        (
            "the prefix followed by non-ASCII letters".to_string(),
            format!("{prefix}créateur"),
        ),
    ]
}

/// RULE: a reserved tag key is 400 `BadRequestException` carrying the one fixed sentence
/// about the prefix — on every path a caller supplies tag keys through (the `Tags` map of
/// a create and of a tagging call, and the `Keys` list of an untagging call), so the
/// sentence belongs to the key rule and not to one operation.
#[tokio::test]
async fn a_reserved_tag_key_is_refused_with_one_fixed_sentence_everywhere() {
    let emulator = Emulator::new();
    emulator
        .ok("/groups", &json!({ "Name": "reserved-sentence" }))
        .await;
    let arn = group_arn("us-east-1", "reserved-sentence");
    let expected = format!("Tag keys must not start with '{RESERVED_TAG_KEY_PREFIX}'");

    for (index, (label, key)) in reserved_keys().into_iter().enumerate() {
        let pairs = vec![
            ("Legal".to_string(), "yes".to_string()),
            (key.clone(), "system".to_string()),
        ];
        // (case, status, body) for each path a caller supplies the key through.
        let mut answers: Vec<(String, u16, Value)> = Vec::new();

        let (status, body) = emulator
            .call(
                "/groups",
                &json!({
                    "Name": format!("reserved-sentence-{index}"),
                    "Tags": tag_json(&pairs),
                }),
            )
            .await;
        answers.push((format!("CreateGroup with {label}"), status, body));

        let (status, body) = tag(&emulator, "us-east-1", &arn, &tag_json(&pairs)).await;
        answers.push((format!("Tag with {label}"), status, body));

        let (status, body) = untag(&emulator, "us-east-1", &arn, std::slice::from_ref(&key)).await;
        answers.push((format!("Untag with {label}"), status, body));

        for (case, status, body) in answers {
            assert_eq!(
                (status, error_code(&body)),
                (400, "BadRequestException"),
                "case {case:?}: expected 400 BadRequestException for the key {key:?}, \
                 got {status} {body}",
            );
            assert_eq!(
                body["Message"].as_str(),
                Some(expected.as_str()),
                "case {case:?}: expected the message {expected:?}, got {body}",
            );
        }
    }
}

/// The whole constraint set a tag VALUE has to satisfy, in the order a clause lists it: the
/// `@length` maximum, its minimum, then the `@pattern` as the model publishes it.
///
/// Source: `smithy_query(query="shape",shape="TagValue")` — `@length 0..256`,
/// `@pattern ^([\p{L}\p{Z}\p{N}_.:/=+\-@]*)$` — which is also what `Tags`'s value member
/// targets.
fn tag_value_constraint_set() -> String {
    format!(
        "Map value must satisfy constraint: [Member must have length less than or equal to \
         {MAX_TAG_VALUE_LENGTH}, Member must have length greater than or equal to 0, Member \
         must satisfy regular expression pattern: ^([\\p{{L}}\\p{{Z}}\\p{{N}}_.:/=+\\-@]*)$]"
    )
}

/// Tag maps one of whose VALUES the model rules out, spanning what the grouping generalises
/// over: which constraint the value broke, how far past the bound it is, how many entries of
/// one map are offending, where the offending entry sits among admitted ones, and the shape
/// of the key it sits at.
fn offending_tag_maps() -> Vec<(&'static str, Vec<(String, String)>)> {
    let over = "v".repeat(MAX_TAG_VALUE_LENGTH + 1);
    vec![
        (
            "one character past the length maximum",
            vec![("valkey".to_string(), over.clone())],
        ),
        (
            "far past the length maximum",
            vec![("valkey".to_string(), "v".repeat(MAX_TAG_VALUE_LENGTH * 4))],
        ),
        (
            "a value outside the modelled character class",
            vec![("valkey".to_string(), "control\u{0007}character".to_string())],
        ),
        (
            "two offending entries in one map",
            vec![
                ("first".to_string(), over.clone()),
                ("second".to_string(), "bell\u{0007}".to_string()),
            ],
        ),
        (
            "an offending entry between admitted ones",
            vec![
                ("before".to_string(), "short".to_string()),
                ("offender".to_string(), over.clone()),
                ("after".to_string(), String::new()),
            ],
        ),
        (
            "an offending entry at a dotted key",
            vec![("team.cost.centre".to_string(), over.clone())],
        ),
        (
            "an offending entry at a key spelled like the path's collection step",
            vec![("member".to_string(), over)],
        ),
    ]
}

/// RULE: a constraint a tag VALUE broke is ONE validation error stated at the map member,
/// with no value and the value shape's whole declared set — on `Tag` and on `CreateGroup`
/// alike, since the set belongs to the modelled map and not to one operation.
#[tokio::test]
async fn a_broken_tag_value_constraint_is_stated_once_at_the_map_member() {
    let emulator = Emulator::new();
    emulator
        .ok("/groups", &json!({ "Name": "map-value-clause" }))
        .await;
    let arn = group_arn("us-east-1", "map-value-clause");
    let expected = format!(
        "1 validation error detected: Value at 'tags' failed to satisfy constraint: {}",
        tag_value_constraint_set(),
    );

    for (index, (label, pairs)) in offending_tag_maps().into_iter().enumerate() {
        let mut answers: Vec<(String, u16, Value)> = Vec::new();

        let (status, body) = emulator
            .call(
                "/groups",
                &json!({
                    "Name": format!("map-value-clause-{index}"),
                    "Tags": tag_json(&pairs),
                }),
            )
            .await;
        answers.push((format!("CreateGroup with {label}"), status, body));

        let (status, body) = tag(&emulator, "us-east-1", &arn, &tag_json(&pairs)).await;
        answers.push((format!("Tag with {label}"), status, body));

        for (case, status, body) in answers {
            assert_eq!(
                (status, error_code(&body)),
                (400, "BadRequestException"),
                "case {case:?}: expected 400 BadRequestException, got {status} {body}",
            );
            assert_eq!(
                body["Message"].as_str(),
                Some(expected.as_str()),
                "case {case:?}: expected the message {expected:?}, got {body}",
            );
        }
    }
}

/// RULE (the bounds themselves): a value AT each published bound is admitted and reads back,
/// so the clause above reports a value the model really excludes.
#[tokio::test]
async fn a_tag_value_at_each_published_bound_is_stored() {
    let emulator = Emulator::new();
    emulator
        .ok("/groups", &json!({ "Name": "map-value-bounds" }))
        .await;
    let arn = group_arn("us-east-1", "map-value-bounds");
    let at_bounds = [
        ("the declared maximum", "at-max", "v".repeat(MAX_TAG_VALUE_LENGTH)),
        ("the declared minimum", "at-min", String::new()),
    ];
    for (case, key, value) in at_bounds {
        let pairs = vec![(key.to_string(), value.clone())];
        let (status, body) = tag(&emulator, "us-east-1", &arn, &tag_json(&pairs)).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the bound itself to be admitted, got {status} {body}",
        );
        let (read_status, read_body) = emulator
            .request_in(
                "us-east-1",
                "GET",
                &format!("/resources/{}/tags", pct(&arn)),
                None,
            )
            .await;
        assert_eq!(
            (read_status, read_body["Tags"][key].as_str()),
            (200, Some(value.as_str())),
            "case {case:?}: expected the stored value to read back, got {read_status} \
             {read_body}",
        );
    }
}
