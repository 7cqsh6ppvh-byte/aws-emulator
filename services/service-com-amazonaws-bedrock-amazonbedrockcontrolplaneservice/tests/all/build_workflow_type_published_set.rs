// SPDX-License-Identifier: CC0-1.0

//! What a refusal of the `buildWorkflowType` URI label STATES, driven end-to-end through
//! the same `MultiServiceRouter` the emulator boots.
//!
//! One rule, asserted over a TABLE rather than over the one request a report cited: **an
//! enum clause about a member this service reports by its position alone states the member's
//! path and the value set the SERVICE publishes for that enum — the membership the model
//! declares together with the value the live service admits beyond it, in the order the
//! service lists them — and carries no part of the segment the caller sent.** Both halves
//! are facts about the ENUM and the MEMBER, so neither can vary with the request: the rows
//! differ along the FORM of the refused label (a word of another vocabulary, a modelled
//! value in the wrong case, a modelled value carrying a separator or a suffix of its own, a
//! value another enum of this service declares, a bare digit, a label far longer than any
//! value, and the one value this service advertises past its checked-in model) and along the
//! CONTEXT the request arrives in (a policy this account holds, a policy id nothing minted,
//! a live policy addressed in another region, a request carrying well-formed source content,
//! a request carrying an idempotency token header).
//!
//! `tests/all/build_workflow_refusal_wording.rs` pins the sentence for this label beside the
//! other labels of a build workflow, and `tests/all/enum_value_set_listing.rs` pins the
//! ORDER the set is listed in as a fact about the enum; what these rows add is the half a
//! caller reads the set FOR — that it advertises everything the service accepts, which is
//! strictly more than the checked-in model declares — and that neither the set nor the
//! subject moves with the context the refused request arrived in.
//!
//! The published set and the readers a refusal is read through are the ones the suites above
//! already hold rather than a second copy of them; the model's own declared set is cited
//! from the model below.

use std::collections::BTreeSet;

use serde_json::{json, Value};

use crate::automated_reasoning_policy_test_cases::create_policy;
use crate::enum_value_set_listing::BUILD_WORKFLOW_TYPE;
use crate::enum_value_set_order::{bracketed, expected_message, message};
use crate::support::{emulator, label, Emulator, Reply, ACCOUNT, REGION};

// ---------------------------------------------------------------------------------------
// What the model declares, and what the service publishes
// ---------------------------------------------------------------------------------------

/// Every value the MODEL declares for `AutomatedReasoningPolicyBuildWorkflowType`
/// (`smithy_query(query="shape",shape="AutomatedReasoningPolicyBuildWorkflowType")`): the
/// set the constraint walk ENFORCES, read off the member schema codegen builds from that
/// model. The set a clause ADVERTISES is [`BUILD_WORKFLOW_TYPE`], which this is a strict
/// subset of.
const MODEL_DECLARED: &[&str] = &[
    "INGEST_CONTENT",
    "REFINE_POLICY",
    "IMPORT_POLICY",
    "GENERATE_FIDELITY_REPORT",
    "GENERATE_POLICY_SCENARIOS",
    "RESOLVE_POLICY_AMBIGUITIES",
    "ITERATIVELY_REFINE_POLICY",
];

/// The member the clause is reported at, as the model binds it in the request line
/// (`smithy_query(query="operation",operation="StartAutomatedReasoningPolicyBuildWorkflow")`:
/// `buildWorkflowType` is a required `@httpLabel`).
const MEMBER: &str = "buildWorkflowType";

/// The base64 blob a source document carries, so a row whose body is well formed really is.
const DOCUMENT_BLOB: &str = "cG9saWN5IHJ1bGVz";

// ---------------------------------------------------------------------------------------
// The requests
// ---------------------------------------------------------------------------------------

/// A well-formed `AutomatedReasoningPolicyArn` naming no policy of this account
/// (`query="shape"`, shape `AutomatedReasoningPolicyArn`): a row refused by the constraint
/// walk never reaches a handler, so the policy need not exist.
fn unminted_policy_arn() -> String {
    format!("arn:aws:bedrock:{REGION}:{ACCOUNT}:automated-reasoning-policy/zzzzzzzzzzzz")
}

/// `sourceContent` carrying one source document, as
/// `AutomatedReasoningPolicyWorkflowTypeContent$documents` spells it — the `@httpPayload` of
/// this operation, so it IS the request body.
fn documents_source() -> Value {
    json!({
        "workflowContent": {
            "documents": [{
                "document": DOCUMENT_BLOB,
                "documentContentType": "txt",
                "documentName": "rules.txt",
            }],
        },
    })
}

/// The start of a build workflow of type `workflow_type` on `policy_arn`, with `headers`
/// beside the ones every request here carries.
async fn start(
    emulator: &Emulator,
    policy_arn: &str,
    workflow_type: &str,
    body: Value,
    headers: &[(&str, &str)],
) -> Reply {
    let path = format!(
        "/automated-reasoning-policies/{}/build-workflows/{}/start",
        label(policy_arn),
        label(workflow_type)
    );
    emulator
        .call_with_headers(REGION, "POST", &path, Some(body), headers)
        .await
}

/// The `message` a refusal carries, asserting the status and the wire error code first.
fn refusal_message(case: &str, reply: &Reply) -> String {
    assert_eq!(
        (reply.status, reply.error.as_deref()),
        (400, Some("ValidationException")),
        "case {case:?}: expected 400 ValidationException, got {} {:?}",
        reply.status,
        reply.body
    );
    message(case, reply)
}

/// The forms of label a caller reaches this clause with: none of them a value the model
/// declares, and each differing from the next along what the rule generalises over.
fn refused_labels() -> Vec<(String, String)> {
    let mut labels: Vec<(String, String)> = vec![
        ("a word of another vocabulary", "SUMMARIZE_CONTENT"),
        ("a modelled value in lower case", "ingest_content"),
        ("a modelled value in mixed case", "Ingest_Content"),
        ("a modelled value with a separator of its own", "INGEST-CONTENT"),
        ("a modelled value with a suffix of its own", "INGEST_CONTENT_V2"),
        (
            "a value another enum of this service declares",
            "CreationTime",
        ),
        ("a bare digit", "7"),
        ("no vocabulary at all", "NOT_A_WORKFLOW_TYPE"),
        (
            "the value this service advertises past its checked-in model",
            "BUILD_FIXED_SCHEMA_POLICY",
        ),
    ]
    .into_iter()
    .map(|(form, value)| (form.to_string(), value.to_string()))
    .collect();
    // A label far longer than any value the enum holds, so a row proves the sentence does
    // not grow with the segment the caller sent.
    labels.push((
        "a label far longer than any value".to_string(),
        "A".repeat(300),
    ));
    labels
}

/// One context a refused start arrives in: the policy the request addresses, the body it
/// carries and the headers it was signed with.
struct Context {
    name: &'static str,
    policy_arn: String,
    body: Value,
    token: Option<&'static str>,
}

/// The contexts the rows are driven in, over a policy this account really holds.
fn contexts(live: &str) -> Vec<Context> {
    vec![
        Context {
            name: "a policy this account holds, with no workflow content",
            policy_arn: live.to_string(),
            body: json!({}),
            token: None,
        },
        Context {
            name: "a policy id nothing minted",
            policy_arn: unminted_policy_arn(),
            body: json!({}),
            token: None,
        },
        Context {
            name: "a live policy addressed in another region",
            policy_arn: live.replace(REGION, "eu-west-1"),
            body: documents_source(),
            token: None,
        },
        Context {
            name: "a policy this account holds, with well-formed source content",
            policy_arn: live.to_string(),
            body: documents_source(),
            token: None,
        },
        Context {
            name: "a request carrying an idempotency token",
            policy_arn: live.to_string(),
            body: documents_source(),
            token: Some("buildworkflowtype1"),
        },
    ]
}

// ---------------------------------------------------------------------------------------
// The subject and the set a refused label is stated with
// ---------------------------------------------------------------------------------------

/// Whatever the form of the label and whatever the context it arrived in, the clause states
/// the member's position and the published set — and the segment the caller sent reaches no
/// part of it.
#[tokio::test]
async fn a_refused_workflow_type_states_the_published_set_by_position_alone() {
    let emulator: Emulator = emulator();
    let live = create_policy(&emulator, "build-workflow-type-published-set").await;
    let expected = expected_message(None, MEMBER, BUILD_WORKFLOW_TYPE);

    for context in contexts(&live) {
        let headers: Vec<(&str, &str)> = context
            .token
            .map(|token| vec![("x-amz-client-token", token)])
            .unwrap_or_default();
        for (form, workflow_type) in refused_labels() {
            let case = format!("{form} / {}", context.name);
            let reply = start(
                &emulator,
                &context.policy_arn,
                &workflow_type,
                context.body.clone(),
                &headers,
            )
            .await;
            let stated = refusal_message(&case, &reply);
            assert_eq!(
                stated, expected,
                "case {case:?}: expected {expected:?}, got {stated:?}"
            );
            // The two invariants the whole-message assertion rests on, each stated on its
            // own so a failure names the one that broke: the subject is the member's
            // position, never the value it held, and a label the published set does not
            // hold reaches no part of the sentence.
            assert!(
                !stated.contains("Value '"),
                "case {case:?}: the subject must be the member's position alone, got \
                 {stated:?}"
            );
            if !BUILD_WORKFLOW_TYPE.contains(&workflow_type.as_str()) {
                assert!(
                    !stated.contains(&workflow_type),
                    "case {case:?}: the label the request carried must not reach the \
                     sentence, got {stated:?}"
                );
            }
        }
    }
}

/// The set the clause advertises is the model's declared membership AND the value the live
/// service admits beyond it: a caller reading this sentence discovers every workflow type
/// the service accepts, not just the ones the checked-in model happens to declare.
#[tokio::test]
async fn the_advertised_set_is_a_strict_superset_of_the_models_declared_enum() {
    let emulator: Emulator = emulator();
    let live = create_policy(&emulator, "build-workflow-type-superset").await;
    let unminted = unminted_policy_arn();
    // Two refusals that share nothing but the enum they reached: a different label, a
    // different policy and a different body.
    let rows = [
        (
            "an unmodelled label against a live policy",
            live.as_str(),
            "SUMMARIZE_CONTENT",
            documents_source(),
        ),
        (
            "another unmodelled label against a policy nothing minted",
            unminted.as_str(),
            "NOT_A_WORKFLOW_TYPE",
            json!({}),
        ),
    ];

    let mut sets: Vec<Vec<String>> = Vec::new();
    for (case, policy_arn, workflow_type, body) in rows {
        let reply = start(&emulator, policy_arn, workflow_type, body, &[]).await;
        let stated = refusal_message(case, &reply);
        let advertised = bracketed(case, &stated);
        let published: Vec<String> = BUILD_WORKFLOW_TYPE
            .iter()
            .map(|value| (*value).to_string())
            .collect();
        assert_eq!(
            advertised, published,
            "case {case:?}: expected the published set {published:?}, got {stated:?}"
        );

        let advertised_set: BTreeSet<&str> = advertised.iter().map(String::as_str).collect();
        let declared: BTreeSet<&str> = MODEL_DECLARED.iter().copied().collect();
        assert!(
            declared.is_subset(&advertised_set),
            "case {case:?}: every value the model declares must be advertised, missing {:?} \
             from {stated:?}",
            declared.difference(&advertised_set).collect::<Vec<_>>()
        );
        let beyond: Vec<&&str> = advertised_set.difference(&declared).collect();
        assert_eq!(
            beyond.len(),
            1,
            "case {case:?}: the service advertises one value past the values the model \
             declares, got {beyond:?} from {stated:?}"
        );
        sets.push(advertised);
    }

    // The set is a fact about the ENUM, so the two refusals state the same one.
    let case = "two refusals of the same enum";
    assert_eq!(
        sets[0], sets[1],
        "case {case:?}: one enum states one set, got {:?} and {:?}",
        sets[0], sets[1]
    );
}

/// The same clause beside ANOTHER member's: a refusal that reports the label and the
/// idempotency token together states each member's own requirement, and still carries no
/// part of the label the caller sent.
#[tokio::test]
async fn the_clause_keeps_its_subject_and_its_set_beside_another_members() {
    let emulator: Emulator = emulator();
    let live = create_policy(&emulator, "build-workflow-type-beside").await;
    // `clientRequestToken` is modelled `@length(1, 256)` with
    // `^[a-zA-Z0-9]([-a-zA-Z0-9]{0,254}[a-zA-Z0-9])?$`, so a token opening with the
    // separator offends its pattern (`query="operation"` for this operation).
    let rows = [
        ("a token opening with a separator", "-not-a-token"),
        ("a token closing with a separator", "not-a-token-"),
        ("a token carrying a character outside the class", "not_a_token"),
    ];
    let enum_clause = format!(
        "Value at '{MEMBER}' failed to satisfy constraint: Member must satisfy enum value \
         set: [{}]",
        BUILD_WORKFLOW_TYPE.join(", ")
    );
    let workflow_type = "SUMMARIZE_CONTENT";

    for (case, token) in rows {
        let reply = start(
            &emulator,
            &live,
            workflow_type,
            documents_source(),
            &[("x-amz-client-token", token)],
        )
        .await;
        let stated = refusal_message(case, &reply);
        assert!(
            stated.starts_with("2 validation errors detected: "),
            "case {case:?}: expected the envelope over the two clauses the request broke, \
             got {stated:?}"
        );
        assert!(
            stated.contains(&enum_clause),
            "case {case:?}: expected the clause {enum_clause:?}, got {stated:?}"
        );
        assert!(
            stated.contains("at 'clientRequestToken' failed to satisfy constraint:"),
            "case {case:?}: expected the token's own clause, got {stated:?}"
        );
        assert!(
            !stated.contains(workflow_type),
            "case {case:?}: the label the request carried must not reach the sentence, got \
             {stated:?}"
        );
    }
}
