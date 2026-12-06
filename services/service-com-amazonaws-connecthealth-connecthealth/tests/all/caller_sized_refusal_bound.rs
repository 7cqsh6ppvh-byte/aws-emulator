// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP coverage of the rule that ONE REQUEST CANNOT SIZE THE RESPONSE IT IS
//! ANSWERED WITH, on the surface where the value a refusal is about carries no modelled
//! bound at all.
//!
//! The RULE under test, asserted over a table rather than one recorded request: the tagging
//! plane refuses a `resourceArn` it resolves to no resource of this service with ONE FIXED
//! sentence, which names nothing of the request — so the body answering a request is sized
//! by this service whatever the caller sent, and the ceiling the service holds the values it
//! DOES echo to (`service::error_detail::echoed`) is never even reached on this path.
//!
//! The rows differ along what the rule generalises over: the SIZE of the value (an
//! ordinary one, one byte short of the ceiling that bounds an echoed value, exactly that
//! ceiling, one byte past it, and far past it) and WHICH operation is addressed by it (the
//! reader, the writer and the remover of a resource's tags, which must all answer one ARN
//! the same way).
//!
//! Sources for every bound written by hand here:
//!
//! * `smithy_query(query="operation",operation="ListTagsForResource,TagResource,UntagResource",model_path="services/service-com-amazonaws-connecthealth-connecthealth/smithy-model/com-amazonaws-connecthealth-connecthealth.json")`
//!   — `resourceArn` is an `@httpLabel` targeting the prelude `String`: required, and
//!   bounded by neither `@length` nor `@pattern`, so nothing below the service bounds what
//!   a refusal naming it would echo.
//! * The sentence itself is RECORDED behaviour, written out below rather than borrowed from
//!   the crate; the suite that asserts it over every way an ARN fails to resolve is
//!   `tests/all/resource_tagging/recorded_refusal_form.rs`.
//!
//! The multi-byte FORM of the echo rule — a value that may not be cut mid-character — is
//! asserted on the rendering itself, in `service::error_detail`'s own tests.
//!
//! The harness (`Emulator`, `error_code`, `string_at`) and the routes are the sibling
//! suites': one way of driving this service, not two.

use serde_json::{json, Value};

use service_com_amazonaws_connecthealth_connecthealth::service::error_detail::MAX_ECHOED_VALUE_LEN;

use crate::domain_subscription_lifecycle::{error_code, string_at, Emulator};
use crate::resource_tag_removal::untag_path;
use crate::resource_tagging::tags_path;

/// The FIXED sentence the tagging plane refuses an unresolvable `resourceArn` with — the
/// whole message, with no variable part at all. Written out here rather than borrowed from
/// the crate, so this expectation is independent of the code under test.
const RESOURCE_NOT_FOUND: &str = "Resource was not found";

/// The `Message` member of a refusal body, which every refusal of this service carries.
fn message(case: &str, body: &Value) -> String {
    body.get("message")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: the refusal must carry a Message, got {body}"))
        .to_string()
}

/// Assert that `message` is the fixed sentence: it names no part of `value`, however large
/// the caller made it, and it is the same length whatever the request carried.
fn names_nothing_of_the_request(case: &str, message: &str, value: &str) {
    assert_eq!(
        message, RESOURCE_NOT_FOUND,
        "case {case:?}: expected the fixed sentence {RESOURCE_NOT_FOUND:?}, got {message:?}"
    );
    // A prefix of the value no shorter than an ARN's fixed opening: a sentence that
    // interpolated any of it would contain this.
    let opening = &value[..value.len().min(32)];
    assert!(
        !message.contains(opening),
        "case {case:?}: the sentence must name nothing from the request, got {message:?}"
    );
    assert!(
        message.len() <= RESOURCE_NOT_FOUND.len(),
        "case {case:?}: the sentence must not grow with the request, got {} bytes for a \
         {}-byte value",
        message.len(),
        value.len()
    );
}

/// One `resourceArn` per size the rule distinguishes, none of them naming a resource this
/// service holds: a well-formed ARN of ordinary length, then ARNs padded in the resource
/// field to each side of the ceiling and far past it.
fn arns_around_the_ceiling() -> Vec<(String, String)> {
    let prefix = "arn:aws:health-agent:us-west-2:000000000000:domain/dom-";
    let pad = |total: usize| -> String {
        let filler = total.saturating_sub(prefix.len());
        format!("{prefix}{}", "a".repeat(filler))
    };
    vec![
        ("an ARN of ordinary length".to_string(), pad(prefix.len() + 20)),
        (
            "one byte short of the ceiling".to_string(),
            pad(MAX_ECHOED_VALUE_LEN - 1),
        ),
        ("exactly the ceiling".to_string(), pad(MAX_ECHOED_VALUE_LEN)),
        (
            "one byte past the ceiling".to_string(),
            pad(MAX_ECHOED_VALUE_LEN + 1),
        ),
        (
            "far past the ceiling".to_string(),
            pad(16 * MAX_ECHOED_VALUE_LEN),
        ),
    ]
}

#[tokio::test]
async fn the_arn_not_found_refusal_is_sized_by_the_service() {
    let emulator = Emulator::new("us-west-2");
    // A live domain, so the refusals below are answered by a service that holds records
    // rather than by an empty store.
    let created = emulator
        .create_domain(&json!({ "name": "clinic", "tags": { "env": "prod" } }))
        .await;
    let held_arn = string_at(&created, "arn");

    for (case, arn) in arns_around_the_ceiling() {
        // Every operation addressed by `resourceArn`: the reader, the writer and the
        // remover answer one ARN the same way, so the bound cannot hold on one of them
        // only.
        let requests: Vec<(&str, &str, String, Option<Value>)> = vec![
            ("ListTagsForResource", "GET", tags_path(&arn), None),
            (
                "TagResource",
                "POST",
                tags_path(&arn),
                Some(json!({ "tags": { "env": "prod" } })),
            ),
            (
                "UntagResource",
                "DELETE",
                untag_path(&arn, &["env".to_string()]),
                None,
            ),
        ];
        for (operation, method, path, body) in requests {
            let label = format!("{operation}: {case}");
            let (status, refused) = emulator.send(method, &path, body.as_ref()).await;
            assert_eq!(
                (status, error_code(&refused).as_str()),
                (404, "ResourceNotFoundException"),
                "case {label:?}: expected 404 ResourceNotFoundException, got {status} with \
                 a {}-byte body",
                refused.to_string().len()
            );
            let stated = message(&label, &refused);
            names_nothing_of_the_request(&label, &stated, &arn);
        }
    }

    // The bound changes nothing about the service's answers: the ARN it does hold is
    // still served, and an ARN of ordinary length earns the same fixed refusal as one the
    // caller sized.
    let (status, listed) = emulator.send("GET", &tags_path(&held_arn), None).await;
    assert_eq!(
        status, 200,
        "the held ARN must still be served, got {status} with {listed}"
    );
    let unheld = format!("{held_arn}-nope");
    let (status, refused) = emulator.send("GET", &tags_path(&unheld), None).await;
    assert_eq!(status, 404, "an unheld ARN must be refused, got {refused}");
    assert_eq!(
        message("an ARN of ordinary length", &refused),
        RESOURCE_NOT_FOUND,
        "an ARN of ordinary length must earn the same fixed sentence, got {refused}"
    );
}
