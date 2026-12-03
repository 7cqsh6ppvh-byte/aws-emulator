// SPDX-License-Identifier: CC0-1.0

//! What the suite-run and suite-definition surface REFUSES a request with, over the wire.
//!
//! Two rules, both about the refusal a client reads rather than about any stored state:
//!
//! 1. An id this service reads out of the request PATH is a LOOKUP KEY, not a value it
//!    stores: whatever the label carries is resolved, and a value that names no resource is
//!    answered with the operation's own missing-resource refusal — HTTP 404
//!    `ResourceNotFoundException` — on either side of the `@length(min: 12, max: 36)` the
//!    label's target `UUID` publishes (source:
//!    `smithy_query(query="shape",shape="UUID")`). That refusal names the identifiers the
//!    lookup resolved: `Unable to find resource with <name>: <value>`, one clause per
//!    identifier joined with ` and `, each `<name>` the member as the refusing surface
//!    spells it — the suite-RUN surface in type style (`SuiteDefinitionId`, `SuiteRunId`),
//!    the suite-DEFINITION surface in the lowerCamel wire spelling.
//! 2. A suite run's `primaryDevice` that names no device is refused with the FIXED sentence
//!    Device Advisor words that member's requirement with, which interpolates nothing from
//!    the request — not a sentence composed around the request's own member path.
//!
//! The tables below span what the rules generalise over: how long a path id is against both
//! published bounds (far under, one under, at the minimum, inside, at the maximum, one past,
//! far past), what characters it is made of, which operation reads it and which of the two
//! labels it sits in — and, for the second rule, which naming members a device carries and
//! which member of the request carries the device.
//!
//! Every case drives real HTTP requests through the same `MultiServiceRouter` the emulator
//! serves on a socket (the harness its parent suite owns).

use serde_json::{json, Value};

use super::{thing_arn, Answer, Emulator, ROLE_ARN};

/// The region every case below signs for.
const REGION: &str = "us-east-1";

/// The longest text an error of this service may carry: every error shape holds its text in
/// a `message` targeting `Message`, which is `len 1..2048` (source:
/// `smithy_query(query="shape",shape="Message")`). Written out from the MODEL rather than
/// taken from the crate, so a change to the crate's own constant fails here.
const MESSAGE_MAX: usize = 2048;

/// One path-id value the rule is asserted over.
struct Row {
    /// What this row is called in an assertion message.
    case: &'static str,
    /// The value the request carries in the label.
    value: String,
    /// True when a message can state the whole value, so the refusal's text is pinned
    /// exactly; false for a value long enough that the refusal states only part of it.
    stated_whole: bool,
}

/// The path ids no resource of the store answers to, spanning the LENGTH classes around
/// `UUID`'s published `@length(min: 12, max: 36)` — far under it, one under, at the
/// minimum, inside, at the maximum, one past, far past — and the character forms a label
/// can carry: a well-formed UUID, lowercase letters, digits, and mixed case with
/// underscores.
fn unresolvable_ids() -> Vec<Row> {
    vec![
        Row {
            case: "a single character, far under the minimum",
            value: "x".to_string(),
            stated_whole: true,
        },
        Row {
            case: "eleven characters, one under the minimum",
            value: "nx85bd2d68e".to_string(),
            stated_whole: true,
        },
        Row {
            case: "twelve characters, at the minimum",
            value: "abcdefghijkl".to_string(),
            stated_whole: true,
        },
        Row {
            case: "digits only, inside the bound",
            value: "012345678901234567".to_string(),
            stated_whole: true,
        },
        Row {
            case: "mixed case and underscores, inside the bound",
            value: "Not_A_Known_Run_Id".to_string(),
            stated_whole: true,
        },
        Row {
            case: "a well-formed UUID at the maximum",
            value: "00000000-0000-4000-8000-000000000000".to_string(),
            stated_whole: true,
        },
        Row {
            case: "thirty-seven characters, one past the maximum",
            value: "a".repeat(37),
            stated_whole: true,
        },
        Row {
            case: "two hundred characters, far past the maximum",
            value: "b".repeat(200),
            stated_whole: true,
        },
        Row {
            // Longer than a refusal can state of it, so the template's words survive whole
            // and the value is stated only as far as the `message` member can hold it.
            case: "four thousand characters, longer than a message",
            value: "c".repeat(4000),
            stated_whole: false,
        },
    ]
}

/// Assert `answer` is the modelled missing-resource refusal stating `expected`.
///
/// `stated_whole` decides how the text is pinned: the whole sentence for a value a message
/// can hold, else the template's own words plus a cut marker, inside the member's bound.
fn assert_not_found(case: &str, operation: &str, answer: &Answer, expected: &str, stated_whole: bool) {
    assert_eq!(
        (answer.status, answer.error_code.as_deref()),
        (404, Some("ResourceNotFoundException")),
        "case {case:?} on {operation}: a path id that names no resource must be refused as \
         not found, got {} {:?} {}",
        answer.status,
        answer.error_code,
        answer.body
    );
    let message = answer
        .member("message")
        .as_str()
        .unwrap_or_else(|| {
            panic!("case {case:?} on {operation}: the refusal carries no message, got {}", answer.body)
        })
        .to_string();
    let length = message.chars().count();
    assert!(
        (1..=MESSAGE_MAX).contains(&length),
        "case {case:?} on {operation}: the message must fit Message's len 1..{MESSAGE_MAX}, \
         got {length} characters"
    );
    if stated_whole {
        assert_eq!(
            message, expected,
            "case {case:?} on {operation}: expected the message {expected:?}, got {message:?}"
        );
    } else {
        let (prefix, _) = expected
            .split_once(": ")
            .expect("the template states its member name before the value");
        assert!(
            message.starts_with(prefix) && message.ends_with("..."),
            "case {case:?} on {operation}: a value longer than a message must keep the \
             template's words and be marked cut, got {message:?}"
        );
    }
}

/// RULE 1: every operation that addresses a resource by an id in its path resolves whatever
/// the label carries — a value under the published minimum and one past the published
/// maximum alike — and answers a value that names nothing with its own 404
/// `ResourceNotFoundException`, naming the identifiers it resolved. No path id is ever
/// refused as a malformed request for the `@length` its target publishes.
#[tokio::test]
async fn a_path_id_that_names_no_resource_is_refused_as_not_found() {
    let emulator = Emulator::new();
    let known = emulator
        .create_definition(
            &json!({
                "suiteDefinitionName": "path-id-lookup",
                "rootGroup": "g",
                "devicePermissionRoleArn": ROLE_ARN,
                "devices": [{ "thingArn": thing_arn(0) }],
            }),
            REGION,
        )
        .await;
    assert_eq!(
        known.status, 200,
        "setup CreateSuiteDefinition failed with {} {}",
        known.status, known.body
    );
    let known_definition = known.string("suiteDefinitionId");

    let started = emulator
        .call(
            "POST",
            &format!("/suiteDefinitions/{known_definition}/suiteRuns"),
            REGION,
            Some(json!({
                "suiteRunConfiguration": { "primaryDevice": { "thingArn": thing_arn(0) } },
            })),
        )
        .await;
    assert_eq!(
        started.status, 200,
        "setup StartSuiteRun failed with {} {}",
        started.status, started.body
    );
    let known_run = started.string("suiteRunId");

    let update_body = Some(json!({
        "suiteDefinitionConfiguration": {
            "suiteDefinitionName": "path-id-lookup",
            "rootGroup": "g",
            "devicePermissionRoleArn": ROLE_ARN,
        },
    }));

    for row in unresolvable_ids() {
        let id = row.value.as_str();

        // The RUN label, under a definition the store does hold: the readers name the run
        // they were asked for, and the stop names the pair it resolved.
        for (operation, method, path) in [
            (
                "GetSuiteRun",
                "GET",
                format!("/suiteDefinitions/{known_definition}/suiteRuns/{id}"),
            ),
            (
                "GetSuiteRunReport",
                "GET",
                format!("/suiteDefinitions/{known_definition}/suiteRuns/{id}/report"),
            ),
        ] {
            let answer = emulator.call(method, &path, REGION, None).await;
            assert_not_found(
                row.case,
                operation,
                &answer,
                &format!("Unable to find resource with SuiteRunId: {id}"),
                row.stated_whole,
            );
        }
        let stopped = emulator
            .call(
                "POST",
                &format!("/suiteDefinitions/{known_definition}/suiteRuns/{id}/stop"),
                REGION,
                None,
            )
            .await;
        assert_not_found(
            row.case,
            "StopSuiteRun",
            &stopped,
            &format!(
                "Unable to find resource with SuiteDefinitionId: {known_definition} and \
                 SuiteRunId: {id}"
            ),
            row.stated_whole,
        );

        // The DEFINITION label: the same lookup rule in the other position, over the
        // operations that resolve a definition by it. The definition READERS name the
        // member in its lowerCamel wire spelling, as their own recorded refusals do.
        for (operation, method, path, body, expected) in [
            (
                "GetSuiteDefinition",
                "GET",
                format!("/suiteDefinitions/{id}"),
                None,
                format!("Unable to find resource with suiteDefinitionId: {id}"),
            ),
            (
                "UpdateSuiteDefinition",
                "PATCH",
                format!("/suiteDefinitions/{id}"),
                update_body.clone(),
                format!("Unable to find resource with suiteDefinitionId: {id}"),
            ),
            (
                // A start is a suite-RUN call, so its refusal names the definition under
                // the type-style name that surface states an identifier with.
                "StartSuiteRun",
                "POST",
                format!("/suiteDefinitions/{id}/suiteRuns"),
                Some(json!({
                    "suiteRunConfiguration": { "primaryDevice": { "thingArn": thing_arn(1) } },
                })),
                format!("Unable to find resource with SuiteDefinitionId: {id}"),
            ),
        ] {
            let answer = emulator.call(method, &path, REGION, body).await;
            assert_not_found(row.case, operation, &answer, &expected, row.stated_whole);
        }

        // A run the store DOES hold, addressed under a definition id that names nothing:
        // the pair resolves to no run, and the reader still names the run it was asked for.
        let crossed = emulator
            .call(
                "GET",
                &format!("/suiteDefinitions/{id}/suiteRuns/{known_run}"),
                REGION,
                None,
            )
            .await;
        assert_not_found(
            row.case,
            "GetSuiteRun with a known run under an unknown definition",
            &crossed,
            &format!("Unable to find resource with SuiteRunId: {known_run}"),
            true,
        );

        // The delete of a definition the store does not hold is the same lookup with
        // nothing to remove, so it answers success rather than a constraint refusal.
        let deleted = emulator
            .call("DELETE", &format!("/suiteDefinitions/{id}"), REGION, None)
            .await;
        assert_eq!(
            deleted.status, 200,
            "case {:?} on DeleteSuiteDefinition: a delete of an id the store does not hold \
             must answer success, got {} {}",
            row.case, deleted.status, deleted.body
        );
    }

    // None of those refusals disturbed the resources the store does hold: the run the setup
    // started is still readable under its own pair of ids, whatever status the clock has
    // since given it.
    let read = emulator
        .call(
            "GET",
            &format!("/suiteDefinitions/{known_definition}/suiteRuns/{known_run}"),
            REGION,
            None,
        )
        .await;
    assert_eq!(
        (read.status, read.string("suiteRunId")),
        (200, known_run.clone()),
        "case \"the known run after the refusals\": expected HTTP 200 for the stored run, \
         got {} {}",
        read.status,
        read.body
    );
}

/// The `primaryDevice` values a run configuration names no device with: none of the three
/// members at all, and the one member that does not satisfy this member's requirement (the
/// device role, which names a device under test but not a run's primary device).
fn devices_naming_no_primary_device() -> Vec<(&'static str, Value)> {
    vec![
        ("no member at all", json!({})),
        ("only the device role", json!({ "deviceRoleArn": ROLE_ARN })),
    ]
}

/// RULE 2: a `primaryDevice` that names no device is refused with the fixed sentence Device
/// Advisor words that member's requirement with — the same sentence whichever way the
/// member fails to name a device, with nothing of the request in it.
#[tokio::test]
async fn a_primary_device_that_names_no_device_is_refused_with_the_services_sentence() {
    let emulator = Emulator::new();

    // The expected sentence, written out here rather than taken from the crate, so the case
    // pins the wording instead of mirroring whatever the handler renders. Entirely fixed
    // text: it names the two ARNs that satisfy the member, the member itself and the
    // protocol the run connects its primary device over.
    let expected = "Either thingArn or certificateArn needs to be provided for primaryDevice \
                    for regular MQTT protocol";

    for (case, primary_device) in devices_naming_no_primary_device() {
        // One definition per row, so a refused start is the only call that definition sees.
        let created = emulator
            .create_definition(
                &json!({
                    "suiteDefinitionName": format!("primary-device-{case}"),
                    "rootGroup": "g",
                    "devicePermissionRoleArn": ROLE_ARN,
                    "devices": [{ "thingArn": thing_arn(0) }],
                }),
                REGION,
            )
            .await;
        assert_eq!(
            created.status, 200,
            "case {case:?}: setup CreateSuiteDefinition failed with {} {}",
            created.status, created.body
        );
        let definition_id = created.string("suiteDefinitionId");

        let answer = emulator
            .call(
                "POST",
                &format!("/suiteDefinitions/{definition_id}/suiteRuns"),
                REGION,
                Some(json!({ "suiteRunConfiguration": { "primaryDevice": primary_device } })),
            )
            .await;
        assert_eq!(
            (answer.status, answer.error_code.as_deref()),
            (400, Some("ValidationException")),
            "case {case:?}: expected a 400 ValidationException from StartSuiteRun, got {} {:?} \
             {}",
            answer.status,
            answer.error_code,
            answer.body
        );
        assert_eq!(
            answer.member("message").as_str(),
            Some(expected),
            "case {case:?}: expected the message {expected:?}, got {}",
            answer.body
        );

        // The refusal is about the REQUEST, so it stored no run: the next start of the same
        // definition, naming a device, is accepted.
        let accepted = emulator
            .call(
                "POST",
                &format!("/suiteDefinitions/{definition_id}/suiteRuns"),
                REGION,
                Some(json!({
                    "suiteRunConfiguration": { "primaryDevice": { "thingArn": thing_arn(1) } },
                })),
            )
            .await;
        assert_eq!(
            accepted.status, 200,
            "case {case:?}: a start naming a device after the refusal must be accepted, got {} \
             {}",
            accepted.status, accepted.body
        );
    }
}

/// The sentence is the MEMBER's, not one template for every device: a device under test of
/// a suite DEFINITION that names nothing is refused for its own requirement — any of the
/// three ARNs the shape documents — and names the position in the request that carries it,
/// which a run's primary device never does.
#[tokio::test]
async fn a_definition_device_that_names_no_device_is_refused_for_its_own_requirement() {
    let emulator = Emulator::new();

    let rows: Vec<(&str, Value, &str)> = vec![
        (
            "the only device names nothing",
            json!([{}]),
            "suiteDefinitionConfiguration.devices[0] requires a thing ARN, certificate ARN or \
             device role ARN",
        ),
        (
            // `DeviceUnderTestList` is `len 0..2`, so the second entry is the last position.
            "the second device names nothing",
            json!([{ "thingArn": thing_arn(0) }, {}]),
            "suiteDefinitionConfiguration.devices[1] requires a thing ARN, certificate ARN or \
             device role ARN",
        ),
    ];

    for (case, devices, expected) in rows {
        let answer = emulator
            .create_definition(
                &json!({
                    "suiteDefinitionName": format!("definition-device-{case}"),
                    "rootGroup": "g",
                    "devicePermissionRoleArn": ROLE_ARN,
                    "devices": devices,
                }),
                REGION,
            )
            .await;
        assert_eq!(
            (answer.status, answer.error_code.as_deref()),
            (400, Some("ValidationException")),
            "case {case:?}: expected a 400 ValidationException from CreateSuiteDefinition, got \
             {} {:?} {}",
            answer.status,
            answer.error_code,
            answer.body
        );
        assert_eq!(
            answer.member("message").as_str(),
            Some(expected),
            "case {case:?}: expected the message {expected:?}, got {}",
            answer.body
        );
    }
}
