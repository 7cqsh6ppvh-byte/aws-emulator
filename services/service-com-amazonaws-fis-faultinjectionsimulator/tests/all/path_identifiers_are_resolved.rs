// SPDX-License-Identifier: CC0-1.0

//! What FIS does with an identifier carried in the request PATH, end to end over HTTP.
//!
//! Every assertion here goes through the router, so each case exercises routing,
//! deserialization, the handler and serialization — the same path a client takes.
//!
//! The rule under test: an id FIS reads out of the URI is a NAME the operation RESOLVES,
//! so the `pattern ^[\S]+$` its target publishes is not turned into a request-rejection —
//! a value that pattern does not admit names no resource either, and the caller is told
//! what the lookup found, in the words that operation words its miss in. What IS still
//! refused ahead of the lookup is the label target's published `@length` maximum, with the
//! one length wording this service answers that class with.
//!
//! The rows span what the rule generalises over:
//!
//! * every operation of this service that names a resource in its path — an experiment, an
//!   experiment template, a published action, the account's safety lever, and the
//!   sub-resource calls that resolve a parent first — across GET, POST, PATCH and DELETE;
//! * the FORM of the whitespace the pattern refuses: inside the value, leading, trailing,
//!   a tab, a newline, several spaces, and a value made of whitespace alone;
//! * whether the operation's miss is worded as fixed text or built from the request, where
//!   the id echoed back is the one the path carried;
//! * the complement at each label's published ceiling: one character past it is still a
//!   length refusal naming the member, and a value AT it is not one.
//!
//! The ceilings and the refusal sentences are spelled out here rather than imported from
//! the crate, so a wrong bound or a reworded refusal fails this suite. The HTTP harness is
//! the lifecycle suite's, as the sibling suites use it.

use serde_json::{json, Value};

use crate::experiment_lifecycle::{
    create_template, emulator, send, token, Answer, FALLBACK_REGION, WAIT_DURATION,
};

/// `ExperimentId`'s and `ExperimentTemplateId`'s published `@length` maximum
/// (`smithy_query(query="shape", shape="ExperimentId,ExperimentTemplateId", …)`:
/// `@length(min: 0, max: 64)`, `pattern ^[\S]+$`). `SafetyLeverId` publishes the same.
const ID_CEILING: usize = 64;

/// `ActionId`'s published `@length` maximum (`@length(min: 0, max: 128)`,
/// `pattern ^[\S]+$`).
const ACTION_ID_CEILING: usize = 128;

/// A well-formed IAM role ARN for the template every create here would have written to.
const ROLE_ARN: &str = "arn:aws:iam::000000000000:role/fis-path-identifiers";

/// A role of the account `111122223333`, the account every target account configuration
/// row names in its path: both halves of that name have to be admissible, so such a row is
/// about the TEMPLATE id in the path and nothing else.
const TARGET_ACCOUNT_ROLE_ARN: &str = "arn:aws:iam::111122223333:role/fis-path-identifiers";

/// How FIS words the miss of an experiment template: fixed text, naming nothing from the
/// request.
const TEMPLATE_MISS: &str = "ExperimentTemplate not found.";

/// How FIS words the miss of an experiment to an operation addressing a CHILD of one.
const CHILD_EXPERIMENT_MISS: &str = "Experiment not found.";

/// The same miss as the resolved-target listing words it — FIS leaves that sentence
/// unterminated.
const RESOLVED_TARGET_EXPERIMENT_MISS: &str = "Experiment not found";

/// How FIS words an `actionId` the published catalog holds no entry for.
const ACTION_MISS: &str = "Invalid actionId.";

/// How FIS words an id that names no safety lever of the account.
const LEVER_MISS: &str = "Safety lever not found";

/// How FIS words the miss of a target account configuration of a template.
const CONFIGURATION_MISS: &str = "TargetAccountConfiguration not found.";

/// How one operation words the resource its path named but did not find.
#[derive(Debug, Clone, Copy)]
enum Miss {
    /// Fixed text: the sentence names nothing the request carried.
    Fixed(&'static str),
    /// Built from the request: "Experiment with ID <id> not found.", with the id the path
    /// carried between the two fixed halves.
    NamesTheExperiment,
}

impl Miss {
    /// The message this operation refuses `id` with.
    fn message(self, id: &str) -> String {
        match self {
            Self::Fixed(text) => text.to_string(),
            Self::NamesTheExperiment => format!("Experiment with ID {id} not found."),
        }
    }
}

/// What a row sends in the request body, beyond the path that is what the row is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Payload {
    /// No body at all.
    None,
    /// An update of a template: one member, admissible on its own.
    TemplateUpdate,
    /// A safety-lever state asking for a status the input enum admits.
    LeverState,
    /// A target account configuration naming a role of the account the path names.
    Configuration,
}

impl Payload {
    fn body(self) -> Option<Value> {
        match self {
            Self::None => None,
            Self::TemplateUpdate => Some(json!({ "description": "a path-identifier row" })),
            Self::LeverState => {
                Some(json!({ "state": { "status": "engaged", "reason": "a row" } }))
            }
            Self::Configuration => Some(json!({
                "clientToken": token("path-identifier-configuration"),
                "roleArn": TARGET_ACCOUNT_ROLE_ARN,
                "description": "a path-identifier row"
            })),
        }
    }
}

/// One operation that names a resource in its path.
struct Row {
    operation: &'static str,
    method: &'static str,
    /// The path it addresses, with `{id}` standing for the label this row is about.
    path: &'static str,
    /// The member a length refusal of that label names.
    member: &'static str,
    /// The published `@length` maximum of that label's target.
    ceiling: usize,
    /// How this operation words the miss the lookup reports.
    miss: Miss,
    payload: Payload,
}

/// Every operation of this service whose path carries an identifier of one of its own
/// collections: the experiment, the template, the action and the safety lever reads and
/// writes, and the sub-resource calls that resolve a parent by one of those ids.
fn rows() -> Vec<Row> {
    vec![
        Row {
            operation: "GetExperiment",
            method: "GET",
            path: "/experiments/{id}",
            member: "id",
            ceiling: ID_CEILING,
            miss: Miss::NamesTheExperiment,
            payload: Payload::None,
        },
        Row {
            operation: "StopExperiment",
            method: "DELETE",
            path: "/experiments/{id}",
            member: "id",
            ceiling: ID_CEILING,
            miss: Miss::NamesTheExperiment,
            payload: Payload::None,
        },
        Row {
            operation: "GetExperimentTemplate",
            method: "GET",
            path: "/experimentTemplates/{id}",
            member: "id",
            ceiling: ID_CEILING,
            miss: Miss::Fixed(TEMPLATE_MISS),
            payload: Payload::None,
        },
        Row {
            operation: "DeleteExperimentTemplate",
            method: "DELETE",
            path: "/experimentTemplates/{id}",
            member: "id",
            ceiling: ID_CEILING,
            miss: Miss::Fixed(TEMPLATE_MISS),
            payload: Payload::None,
        },
        Row {
            operation: "UpdateExperimentTemplate",
            method: "PATCH",
            path: "/experimentTemplates/{id}",
            member: "id",
            ceiling: ID_CEILING,
            miss: Miss::Fixed(TEMPLATE_MISS),
            payload: Payload::TemplateUpdate,
        },
        Row {
            operation: "GetAction",
            method: "GET",
            path: "/actions/{id}",
            member: "id",
            ceiling: ACTION_ID_CEILING,
            miss: Miss::Fixed(ACTION_MISS),
            payload: Payload::None,
        },
        Row {
            operation: "GetSafetyLever",
            method: "GET",
            path: "/safetyLevers/{id}",
            member: "id",
            ceiling: ID_CEILING,
            miss: Miss::Fixed(LEVER_MISS),
            payload: Payload::None,
        },
        Row {
            operation: "UpdateSafetyLeverState",
            method: "PATCH",
            path: "/safetyLevers/{id}/state",
            member: "id",
            ceiling: ID_CEILING,
            miss: Miss::Fixed(LEVER_MISS),
            payload: Payload::LeverState,
        },
        Row {
            operation: "ListExperimentResolvedTargets",
            method: "GET",
            path: "/experiments/{id}/resolvedTargets",
            member: "experimentId",
            ceiling: ID_CEILING,
            miss: Miss::Fixed(RESOLVED_TARGET_EXPERIMENT_MISS),
            payload: Payload::None,
        },
        Row {
            operation: "ListExperimentTargetAccountConfigurations",
            method: "GET",
            path: "/experiments/{id}/targetAccountConfigurations",
            member: "experimentId",
            ceiling: ID_CEILING,
            miss: Miss::Fixed(CHILD_EXPERIMENT_MISS),
            payload: Payload::None,
        },
        Row {
            operation: "GetExperimentTargetAccountConfiguration",
            method: "GET",
            path: "/experiments/{id}/targetAccountConfigurations/111122223333",
            member: "experimentId",
            ceiling: ID_CEILING,
            miss: Miss::Fixed(CHILD_EXPERIMENT_MISS),
            payload: Payload::None,
        },
        Row {
            operation: "ListTargetAccountConfigurations",
            method: "GET",
            path: "/experimentTemplates/{id}/targetAccountConfigurations",
            member: "experimentTemplateId",
            ceiling: ID_CEILING,
            miss: Miss::Fixed(TEMPLATE_MISS),
            payload: Payload::None,
        },
        Row {
            operation: "GetTargetAccountConfiguration",
            method: "GET",
            path: "/experimentTemplates/{id}/targetAccountConfigurations/111122223333",
            member: "experimentTemplateId",
            ceiling: ID_CEILING,
            miss: Miss::Fixed(TEMPLATE_MISS),
            payload: Payload::None,
        },
        Row {
            operation: "CreateTargetAccountConfiguration",
            method: "POST",
            path: "/experimentTemplates/{id}/targetAccountConfigurations/111122223333",
            member: "experimentTemplateId",
            ceiling: ID_CEILING,
            miss: Miss::Fixed(TEMPLATE_MISS),
            payload: Payload::Configuration,
        },
        Row {
            operation: "UpdateTargetAccountConfiguration",
            method: "PATCH",
            path: "/experimentTemplates/{id}/targetAccountConfigurations/111122223333",
            member: "experimentTemplateId",
            ceiling: ID_CEILING,
            miss: Miss::Fixed(TEMPLATE_MISS),
            payload: Payload::Configuration,
        },
        Row {
            operation: "DeleteTargetAccountConfiguration",
            method: "DELETE",
            path: "/experimentTemplates/{id}/targetAccountConfigurations/111122223333",
            member: "experimentTemplateId",
            ceiling: ID_CEILING,
            miss: Miss::Fixed(CONFIGURATION_MISS),
            payload: Payload::None,
        },
    ]
}

/// The whitespace-bearing identifiers `^[\S]+$` does not admit: the path segment a client
/// sends, and the value that segment decodes to — the value the lookup is performed with
/// and the one an operation that words its miss from the request echoes back.
///
/// The rows differ along WHERE the whitespace sits and WHAT it is, so no row is the
/// recorded case's shape alone.
fn whitespace_identifiers() -> Vec<(&'static str, &'static str, String)> {
    vec![
        ("a space inside", "sim2real-probe%20x", "sim2real-probe x".to_string()),
        ("a trailing space", "EXP000000000001%20", "EXP000000000001 ".to_string()),
        ("a leading space", "%20EXP000000000001", " EXP000000000001".to_string()),
        ("a tab inside", "aws%3Afis%09wait", "aws:fis\twait".to_string()),
        ("a newline inside", "exp%0Aid", "exp\nid".to_string()),
        ("several spaces", "a%20%20%20b", "a   b".to_string()),
        ("whitespace alone", "%20", " ".to_string()),
        ("a tab alone", "%09", "\t".to_string()),
    ]
}

/// The `message` an answer carries.
fn message(answer: &Answer) -> String {
    answer.body["message"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

/// Assert that `answer` is `status` with error code `code` and exactly the message
/// `expected`.
fn assert_refusal(case: &str, answer: &Answer, status: u16, code: &str, expected: &str) {
    assert_eq!(
        answer.status, status,
        "case {case:?}: expected HTTP {status}, got {} with {:?}",
        answer.status, answer.body
    );
    assert_eq!(
        answer.error_code(),
        code,
        "case {case:?}: expected error code {code:?}, got {:?}",
        answer.body
    );
    assert_eq!(
        message(answer),
        expected,
        "case {case:?}: expected message {expected:?}, got {:?}",
        message(answer)
    );
}

/// RULE: an identifier FIS reads out of the request path is RESOLVED, so a value its
/// target's `pattern ^[\S]+$` does not admit is answered with the operation's own
/// not-found refusal — 404 `ResourceNotFoundException`, in that operation's words — and
/// never with a report of the pattern.
#[tokio::test]
async fn a_whitespace_bearing_path_identifier_is_resolved_and_reported_missing() {
    let router = emulator();

    for row in rows() {
        for (form, segment, decoded) in whitespace_identifiers() {
            let case = format!("{} / {form}", row.operation);
            let answer = send(
                &router,
                row.method,
                &row.path.replace("{id}", segment),
                row.payload.body(),
                FALLBACK_REGION,
            )
            .await;

            assert_refusal(
                &case,
                &answer,
                404,
                "ResourceNotFoundException",
                &row.miss.message(&decoded),
            );
            assert!(
                !message(&answer).contains("pattern"),
                "case {case:?}: the pattern is not what a path identifier is refused on, \
                 got {:?}",
                answer.body
            );
        }
    }
}

/// The complement the rule keeps: the label target's published `@length` MAXIMUM is still
/// refused ahead of the lookup, with the one length wording naming the member — and a
/// value AT that ceiling is no length refusal, whitespace or not, but the miss the lookup
/// reports.
#[tokio::test]
async fn the_published_length_maximum_of_a_path_identifier_is_still_refused() {
    let router = emulator();

    for row in rows() {
        // One character past the ceiling and far past it, each in a value carrying no
        // whitespace and in one that does: the length refusal is earned by the LENGTH,
        // whatever else the value holds.
        for (overshoot_case, overshoot) in [("one past", 1), ("far past", 40)] {
            for (filler_case, segment_filler, filler) in
                [("plain", "k", "k"), ("whitespace-bearing", "%20", " ")]
            {
                let case = format!(
                    "{} / {overshoot_case} the ceiling / {filler_case}",
                    row.operation
                );
                let length = row.ceiling + overshoot;
                let segment = segment_filler.repeat(length);
                let answer = send(
                    &router,
                    row.method,
                    &row.path.replace("{id}", &segment),
                    row.payload.body(),
                    FALLBACK_REGION,
                )
                .await;

                assert_refusal(
                    &case,
                    &answer,
                    400,
                    "ValidationException",
                    &format!("Maximum length exceeded: {}", row.member),
                );
                assert!(
                    !message(&answer).contains(&filler.repeat(length)),
                    "case {case:?}: the refused value must not be echoed back, got {:?}",
                    answer.body
                );
            }
        }

        // At the ceiling: the value is admitted as a name and the answer is the lookup's.
        for (filler_case, segment_filler, filler) in
            [("plain", "k", "k"), ("whitespace-bearing", "%20", " ")]
        {
            let case = format!("{} / at the ceiling / {filler_case}", row.operation);
            let decoded = filler.repeat(row.ceiling);
            let answer = send(
                &router,
                row.method,
                &row.path.replace("{id}", &segment_filler.repeat(row.ceiling)),
                row.payload.body(),
                FALLBACK_REGION,
            )
            .await;

            assert_refusal(
                &case,
                &answer,
                404,
                "ResourceNotFoundException",
                &row.miss.message(&decoded),
            );
        }
    }
}

/// The other complement: the identifiers this service MINTS still resolve, so the label a
/// handler now judges itself is the same label the lookup is performed with.
#[tokio::test]
async fn a_minted_path_identifier_still_resolves_to_its_resource() {
    let router = emulator();

    let created = create_template(
        &router,
        json!({
            "clientToken": token("path-identifier-round-trip"),
            "description": "the path-identifier suite's template",
            "roleArn": ROLE_ARN,
            "stopConditions": [{ "source": "none" }],
            "targets": {},
            "actions": {
                "wait": { "actionId": "aws:fis:wait", "parameters": { "duration": WAIT_DURATION } }
            }
        }),
    )
    .await;
    assert_eq!(
        created.status, 200,
        "case \"round-trip\": expected HTTP 200 from CreateExperimentTemplate, got {} with {:?}",
        created.status, created.body
    );
    let template_id = created.member("experimentTemplate")["id"]
        .as_str()
        .expect("the create reports the template's minted id")
        .to_string();

    let read = send(
        &router,
        "GET",
        &format!("/experimentTemplates/{template_id}"),
        None,
        FALLBACK_REGION,
    )
    .await;
    assert_eq!(
        read.status, 200,
        "case \"round-trip\": expected the minted id to resolve, got {} with {:?}",
        read.status, read.body
    );
    assert_eq!(
        read.member("experimentTemplate")["id"].as_str(),
        Some(template_id.as_str()),
        "case \"round-trip\": expected the read to report the template that was created, \
         got {:?}",
        read.body
    );

    // The published action catalog is reached by the same kind of label, and its own
    // published id resolves too.
    let action = send(&router, "GET", "/actions/aws:fis:wait", None, FALLBACK_REGION).await;
    assert_eq!(
        action.status, 200,
        "case \"round-trip\": expected a published actionId to resolve, got {} with {:?}",
        action.status, action.body
    );

    // And so is the account's own safety lever.
    let lever = send(&router, "GET", "/safetyLevers/default", None, FALLBACK_REGION).await;
    assert_eq!(
        lever.status, 200,
        "case \"round-trip\": expected the account's lever to resolve, got {} with {:?}",
        lever.status, lever.body
    );
    assert_eq!(
        lever.member("safetyLever")["id"].as_str(),
        Some("default"),
        "case \"round-trip\": expected the lever to name itself, got {:?}",
        lever.body
    );
}
