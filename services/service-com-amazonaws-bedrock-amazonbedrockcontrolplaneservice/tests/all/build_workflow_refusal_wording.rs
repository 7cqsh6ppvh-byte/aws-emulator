// SPDX-License-Identifier: CC0-1.0

//! How this service WORDS a refused request about an Automated Reasoning policy's build
//! workflows, driven end-to-end over the same `MultiServiceRouter` the emulator boots.
//!
//! Two rules, each asserted over a TABLE spanning what it generalises over rather than over
//! the one request a report cited:
//!
//! 1. **a constraint clause about a shape this service is recorded reporting WITHOUT the
//!    value states the member's position and the modelled requirement alone**, whatever the
//!    operation, the binding and the constraint class that reached it — and an ENUM clause
//!    states the value set the SERVICE publishes for that enum, which is how a caller
//!    discovers what the service accepts. The build workflow's two URI labels are both such
//!    shapes: the `buildWorkflowId` every operation addressing one workflow carries, and the
//!    `buildWorkflowType` the start of a build carries. The rows differ along the operation
//!    (five for the id, over four methods), the constraint class (the `@pattern` and the
//!    `@length` the id declares, the value set the type declares) and the FORM of the value
//!    refused (a word that is no id at all, the right form in upper case, the wrong version
//!    digit, a value past the maximum length, an unmodelled workflow type, a modelled one in
//!    the wrong case). [`the_one_advertised_value_the_model_omits_is_still_refused`] pins the
//!    one gap this rule leaves: the published set advertises a value the checked-in model
//!    does not declare, and the emulator's own enum enforcement — which reads the member
//!    schema codegen builds off that model — still refuses it;
//! 2. **the sentence an ABSENT policy is refused with is this service's own per OPERATION**:
//!    the calls that START a workflow on the policy word it as the policy's own writes do,
//!    and the calls that read the policy or its children word it their own way. The rows
//!    differ along the operation and along which part of a well-formed
//!    `AutomatedReasoningPolicyArn` names nothing (an id nothing minted, a live policy
//!    addressed in another region).
//!
//! The modelled expectations are derived from the model, cited per row
//! (`smithy_query(query="operation")` / `query="shape"`), and the patterns and the published
//! value set are the constants `tests/all/validation_message_wording.rs` and
//! `tests/all/enum_value_set_listing.rs` already hold rather than a second copy of them; the
//! SENTENCES of rule 2 are this service's recorded wording, one constant each.
//! The requests go through `crate::support` — the ONE harness every suite in this crate
//! drives the emulator with.

use serde_json::{json, Value};

use crate::automated_reasoning_policy_test_cases::create_policy;
use crate::enum_value_set_listing::BUILD_WORKFLOW_TYPE;
use crate::support::{at_millis, emulator, label, Emulator, Reply, ACCOUNT, REGION};
use crate::validation_message_wording::{
    pattern_requirement, BUILD_WORKFLOW_ID, BUILD_WORKFLOW_ID_MAX_LENGTH,
};

// ---------------------------------------------------------------------------------------
// What the model declares
// ---------------------------------------------------------------------------------------

/// The one value of the published set that the checked-in model does not declare, so the
/// emulator's own enum enforcement still refuses it
/// (`smithy_query(query="shape",shape="AutomatedReasoningPolicyBuildWorkflowType")` declares
/// the other seven). What the published set is, and where it comes from, is single-homed in
/// `tests/all/enum_value_set_listing.rs` as [`BUILD_WORKFLOW_TYPE`].
const ADVERTISED_BEYOND_THE_MODEL: &str = "BUILD_FIXED_SCHEMA_POLICY";

/// A well-formed `AutomatedReasoningPolicyArn` naming no policy: the rule-1 rows are refused
/// by the constraint walk before any handler reads state, so the policy need not exist
/// (`query="shape"`, shape `AutomatedReasoningPolicyArn`).
fn unminted_policy_arn() -> String {
    format!("arn:aws:bedrock:{REGION}:{ACCOUNT}:automated-reasoning-policy/zzzzzzzzzzzz")
}

/// A well-formed `AutomatedReasoningPolicyTestCaseId` (`^[0-9A-Z]{12}$`), so a test-result
/// row fails on the `buildWorkflowId` label and not on its sibling.
const WELL_FORMED_TEST_CASE_ID: &str = "AAAAAAAAAAAA";

/// A well-formed `AutomatedReasoningPolicyBuildWorkflowId` nothing has started, for the rows
/// whose subject is the POLICY rather than the id.
const UNSTARTED_WORKFLOW_ID: &str = "00000000-0000-4000-8000-000000000000";

// ---------------------------------------------------------------------------------------
// The sentences this service words an absent policy with
// ---------------------------------------------------------------------------------------

/// What the calls that START a workflow on the policy answer for an
/// `AutomatedReasoningPolicyArn` this account holds no policy under: wholly fixed text,
/// carrying neither the ARN nor the account looked in.
const POLICY_NOT_FOUND_ON_WRITE: &str = "Policy was not found";

/// The same class as a READ of the policy, and as a call reading its children, words it.
const POLICY_NOT_FOUND: &str = "Policy does not exist";

/// The same class as the LISTING of the policies themselves words it, whose `policyArn` is a
/// filter.
const POLICY_NOT_FOUND_ON_LISTING: &str = "Policy does not exist.";

// ---------------------------------------------------------------------------------------
// Reading a refusal
// ---------------------------------------------------------------------------------------

/// The `message` a reply carries, asserting the status and the wire error code first.
fn refusal_message(case: &str, reply: &Reply, status: u16, code: &str) -> String {
    assert_eq!(
        (reply.status, reply.error.as_deref()),
        (status, Some(code)),
        "case {case:?}: expected {status} {code}, got {} {:?}",
        reply.status,
        reply.body
    );
    reply
        .get("message")
        .as_str()
        .unwrap_or_default()
        .to_string()
}

/// One request: the operation it drives, the method, the path and the body.
struct Request {
    case: String,
    method: &'static str,
    path: String,
    body: Option<Value>,
}

/// Every operation that addresses ONE build workflow by its `buildWorkflowId` label, over
/// `workflow_id` (`smithy_query(query="operation")`:
/// `CancelAutomatedReasoningPolicyBuildWorkflow`,
/// `GetAutomatedReasoningPolicyBuildWorkflow`,
/// `DeleteAutomatedReasoningPolicyBuildWorkflow`,
/// `StartAutomatedReasoningPolicyTestWorkflow` and
/// `GetAutomatedReasoningPolicyTestResult` — four methods, and two of them carrying a
/// sibling member the rows keep well formed).
fn requests_addressing_a_workflow(
    form: &str,
    policy_arn: &str,
    workflow_id: &str,
) -> Vec<Request> {
    let workflows = format!(
        "/automated-reasoning-policies/{}/build-workflows",
        label(policy_arn)
    );
    let id = label(workflow_id);
    let updated_at = label(&at_millis("the epoch", 0));
    vec![
        Request {
            case: format!("CancelAutomatedReasoningPolicyBuildWorkflow with {form}"),
            method: "POST",
            path: format!("{workflows}/{id}/cancel"),
            body: None,
        },
        Request {
            case: format!("GetAutomatedReasoningPolicyBuildWorkflow with {form}"),
            method: "GET",
            path: format!("{workflows}/{id}"),
            body: None,
        },
        Request {
            case: format!("DeleteAutomatedReasoningPolicyBuildWorkflow with {form}"),
            method: "DELETE",
            path: format!("{workflows}/{id}?updatedAt={updated_at}"),
            body: None,
        },
        Request {
            case: format!("StartAutomatedReasoningPolicyTestWorkflow with {form}"),
            method: "POST",
            path: format!("{workflows}/{id}/test-workflows"),
            body: Some(json!({})),
        },
        Request {
            case: format!("GetAutomatedReasoningPolicyTestResult with {form}"),
            method: "GET",
            path: format!(
                "{workflows}/{id}/test-cases/{WELL_FORMED_TEST_CASE_ID}/test-results"
            ),
            body: None,
        },
    ]
}

// ---------------------------------------------------------------------------------------
// Rule 1: the URI labels of a build workflow are reported by their position alone
// ---------------------------------------------------------------------------------------

/// A `buildWorkflowId` outside its `@pattern` is refused by the member's position and the
/// modelled expression, over every operation that carries that label — and the segment the
/// caller put in the request line reaches no part of the sentence.
#[tokio::test]
async fn a_build_workflow_id_outside_its_pattern_is_reported_by_position_alone() {
    let emulator: Emulator = emulator();
    let policy_arn = unminted_policy_arn();
    // (the form of the refused id, the id)
    let forms: Vec<(&str, &str)> = vec![
        ("a word that is no workflow id", "not-a-build-workflow"),
        (
            "the right form in upper case",
            "ABCDEF12-3456-4789-8ABC-ABCDEF123456",
        ),
        (
            "the wrong version digit",
            "abcdef12-3456-1789-8abc-abcdef123456",
        ),
        (
            "the wrong variant digit",
            "abcdef12-3456-4789-7abc-abcdef123456",
        ),
        (
            "the right shape over characters outside the hex class",
            "zzzzzzzz-zzzz-4zzz-8zzz-zzzzzzzzzzzz",
        ),
    ];
    let expected = format!(
        "1 validation error detected: Value at 'buildWorkflowId' failed to satisfy \
         constraint: {}",
        pattern_requirement(BUILD_WORKFLOW_ID)
    );
    for (form, workflow_id) in forms {
        for request in requests_addressing_a_workflow(form, &policy_arn, workflow_id) {
            let case = request.case;
            let reply = emulator
                .call(request.method, &request.path, request.body)
                .await;
            let stated = refusal_message(&case, &reply, 400, "ValidationException");
            assert_eq!(
                stated, expected,
                "case {case:?}: expected {expected:?}, got {stated:?}"
            );
            // The invariant the whole-message assertion rests on, stated on its own so a
            // failure names it.
            assert!(
                !stated.contains(workflow_id) && !stated.contains("Value '"),
                "case {case:?}: the id the request carried must not reach the sentence, got \
                 {stated:?}"
            );
        }
    }
}

/// The same member past its `@length` maximum: another constraint class on the same shape,
/// reported the same way — so the subject is the shape's and not the class's.
#[tokio::test]
async fn a_build_workflow_id_past_its_length_is_reported_by_position_alone() {
    let emulator: Emulator = emulator();
    let policy_arn = unminted_policy_arn();
    // One character past the declared maximum, so the value breaks the `@length` as well as
    // the `@pattern`: two clauses about one member, each stating its position alone.
    let workflow_id = "a".repeat(BUILD_WORKFLOW_ID_MAX_LENGTH + 1);
    let length_clause = format!(
        "Value at 'buildWorkflowId' failed to satisfy constraint: Member must have length \
         less than or equal to {BUILD_WORKFLOW_ID_MAX_LENGTH}"
    );
    let pattern_clause = format!(
        "Value at 'buildWorkflowId' failed to satisfy constraint: {}",
        pattern_requirement(BUILD_WORKFLOW_ID)
    );
    for request in requests_addressing_a_workflow(
        "an id one character past the maximum",
        &policy_arn,
        &workflow_id,
    ) {
        let case = request.case;
        let reply = emulator
            .call(request.method, &request.path, request.body)
            .await;
        let stated = refusal_message(&case, &reply, 400, "ValidationException");
        assert!(
            stated.starts_with("2 validation errors detected: "),
            "case {case:?}: expected the envelope over the two clauses the value broke, got \
             {stated:?}"
        );
        for clause in [&length_clause, &pattern_clause] {
            assert!(
                stated.contains(clause),
                "case {case:?}: expected the clause {clause:?}, got {stated:?}"
            );
        }
        assert!(
            !stated.contains(&workflow_id) && !stated.contains("Value '"),
            "case {case:?}: the id the request carried must not reach the sentence, got \
             {stated:?}"
        );
    }
}

/// A `buildWorkflowType` label outside the enum states the set this service PUBLISHES for
/// that enum — the model's seven values and the one the live service advertises beside them,
/// in the order it lists them — and quotes nothing of the label it refused.
#[tokio::test]
async fn a_build_workflow_type_clause_states_the_published_set_and_quotes_no_value() {
    let emulator: Emulator = emulator();
    let policy_arn = unminted_policy_arn();
    // The forms a caller reaches this clause with: a workflow type of another service's
    // vocabulary, a modelled value in the wrong case, a modelled value with a separator of
    // its own, and a word of no vocabulary at all.
    let labels = [
        "SUMMARIZE_CONTENT",
        "ingest_content",
        "INGEST-CONTENT",
        "NOT_A_WORKFLOW_TYPE",
    ];
    let expected = format!(
        "1 validation error detected: Value at 'buildWorkflowType' failed to satisfy \
         constraint: Member must satisfy enum value set: [{}]",
        BUILD_WORKFLOW_TYPE.join(", ")
    );
    let mut last_stated = String::new();
    for workflow_type in labels {
        let case = format!("StartAutomatedReasoningPolicyBuildWorkflow with {workflow_type:?}");
        let reply = emulator
            .call(
                "POST",
                &format!(
                    "/automated-reasoning-policies/{}/build-workflows/{}/start",
                    label(&policy_arn),
                    label(workflow_type)
                ),
                Some(json!({})),
            )
            .await;
        let stated = refusal_message(&case, &reply, 400, "ValidationException");
        assert_eq!(
            stated, expected,
            "case {case:?}: expected {expected:?}, got {stated:?}"
        );
        assert!(
            !stated.contains("Value '"),
            "case {case:?}: the label the request carried must not reach the sentence, got \
             {stated:?}"
        );
        last_stated = stated;
    }
    // The invariant the rows rest on, stated on its own over the sentence the EMULATOR
    // answered: the set it advertises holds every value this service publishes, the one the
    // checked-in model omits included.
    for workflow_type in BUILD_WORKFLOW_TYPE {
        assert!(
            last_stated.contains(workflow_type),
            "case {workflow_type:?}: every published workflow type must be advertised, got \
             {last_stated:?}"
        );
    }
}

/// The one value the published set advertises ahead of the checked-in model: this emulator
/// enforces the enum from the member schema codegen builds off that model, so the label is
/// still refused — with the clause that names it admitted.
///
/// Pinned rather than left in prose: the gap is observable by a caller, and it closes the
/// moment the checked-in enum grows the value, at which point this test fails and says so
/// instead of the divergence widening unnoticed. The live service SERVES this workflow type;
/// what is asserted here is only what the emulator does while its model omits the value.
#[tokio::test]
async fn the_one_advertised_value_the_model_omits_is_still_refused() {
    let emulator: Emulator = emulator();
    let policy_arn = unminted_policy_arn();
    let case = format!(
        "StartAutomatedReasoningPolicyBuildWorkflow with {ADVERTISED_BEYOND_THE_MODEL:?}, which \
         the published set advertises"
    );
    assert!(
        BUILD_WORKFLOW_TYPE.contains(&ADVERTISED_BEYOND_THE_MODEL),
        "case {case:?}: the published set must advertise {ADVERTISED_BEYOND_THE_MODEL:?}, got \
         {BUILD_WORKFLOW_TYPE:?}"
    );
    let reply = emulator
        .call(
            "POST",
            &format!(
                "/automated-reasoning-policies/{}/build-workflows/{}/start",
                label(&policy_arn),
                label(ADVERTISED_BEYOND_THE_MODEL)
            ),
            Some(json!({})),
        )
        .await;
    let stated = refusal_message(&case, &reply, 400, "ValidationException");
    assert!(
        stated.contains(ADVERTISED_BEYOND_THE_MODEL),
        "case {case:?}: the clause advertises the value it refused, got {stated:?}"
    );
}

// ---------------------------------------------------------------------------------------
// Rule 2: the absent policy is worded per operation
// ---------------------------------------------------------------------------------------

/// Every request this suite drives at an `AutomatedReasoningPolicyArn` naming no policy,
/// with the sentence its operation words that class in: the two calls that START a workflow
/// on the policy answer the wording the policy's own writes answer, and the calls that read
/// the policy, read its children or filter the policy listing answer their own
/// (`smithy_query(query="operation")` for each path).
fn absent_policy_requests(policy_arn: &str) -> Vec<(Request, &'static str)> {
    let policy = format!("/automated-reasoning-policies/{}", label(policy_arn));
    let workflows = format!("{policy}/build-workflows");
    vec![
        (
            Request {
                case: "StartAutomatedReasoningPolicyBuildWorkflow".to_string(),
                method: "POST",
                path: format!("{workflows}/INGEST_CONTENT/start"),
                body: Some(json!({
                    "workflowContent": {
                        "documents": [{
                            "document": "cnVsZXM=",
                            "documentContentType": "txt",
                            "documentName": "rules.txt",
                        }],
                    },
                })),
            },
            POLICY_NOT_FOUND_ON_WRITE,
        ),
        (
            Request {
                case: "StartAutomatedReasoningPolicyTestWorkflow".to_string(),
                method: "POST",
                path: format!("{workflows}/{UNSTARTED_WORKFLOW_ID}/test-workflows"),
                body: Some(json!({})),
            },
            POLICY_NOT_FOUND_ON_WRITE,
        ),
        (
            Request {
                case: "GetAutomatedReasoningPolicy".to_string(),
                method: "GET",
                path: policy.clone(),
                body: None,
            },
            POLICY_NOT_FOUND,
        ),
        (
            Request {
                case: "ListAutomatedReasoningPolicyBuildWorkflows".to_string(),
                method: "GET",
                path: workflows.clone(),
                body: None,
            },
            POLICY_NOT_FOUND,
        ),
        (
            Request {
                case: "GetAutomatedReasoningPolicyTestResult".to_string(),
                method: "GET",
                path: format!(
                    "{workflows}/{UNSTARTED_WORKFLOW_ID}/test-cases/\
                     {WELL_FORMED_TEST_CASE_ID}/test-results"
                ),
                body: None,
            },
            POLICY_NOT_FOUND,
        ),
        (
            Request {
                case: "ListAutomatedReasoningPolicies".to_string(),
                method: "GET",
                path: format!(
                    "/automated-reasoning-policies?policyArn={}",
                    label(policy_arn)
                ),
                body: None,
            },
            POLICY_NOT_FOUND_ON_LISTING,
        ),
    ]
}

/// The start of a build workflow and the start of a test workflow word an absent policy the
/// way the policy's own writes word it, while the calls that read the policy or its children
/// keep their own sentence — over two ARNs that name no policy, and with none of them
/// carrying any part of the request.
#[tokio::test]
async fn a_workflow_start_words_an_absent_policy_as_the_policys_own_writes_do() {
    let emulator: Emulator = emulator();
    // A policy that IS there, so the second ARN below names a policy this account holds in a
    // region it does not — and so the rows are refused for the ARN they carried rather than
    // for an empty store.
    let live = create_policy(&emulator, "build-workflow-refusal-wording").await;
    let elsewhere = live.replace(REGION, "eu-west-1");
    let unminted = unminted_policy_arn();
    let arns = [
        ("a policy id nothing minted", unminted.as_str()),
        ("a live policy addressed in another region", elsewhere.as_str()),
    ];

    for (arn_case, policy_arn) in arns {
        for (request, expected) in absent_policy_requests(policy_arn) {
            let case = format!("{} / {arn_case}", request.case);
            let reply = emulator
                .call(request.method, &request.path, request.body)
                .await;
            let stated = refusal_message(&case, &reply, 404, "ResourceNotFoundException");
            assert_eq!(
                stated, expected,
                "case {case:?}: expected {expected:?}, got {stated:?}"
            );
            assert!(
                !stated.contains(policy_arn) && !stated.contains(ACCOUNT),
                "case {case:?}: the sentence must carry neither the ARN nor the account, got \
                 {stated:?}"
            );
        }
    }

    // The same start against the policy that IS there is refused for its build WORKFLOW, so
    // every row above was refused for the policy the ARN named and not for the request it
    // was.
    let case = "StartAutomatedReasoningPolicyTestWorkflow against the live policy";
    let reply = emulator
        .call(
            "POST",
            &format!(
                "/automated-reasoning-policies/{}/build-workflows/{UNSTARTED_WORKFLOW_ID}/\
                 test-workflows",
                label(&live)
            ),
            Some(json!({})),
        )
        .await;
    let stated = refusal_message(case, &reply, 404, "ResourceNotFoundException");
    assert!(
        stated != POLICY_NOT_FOUND_ON_WRITE && stated != POLICY_NOT_FOUND,
        "case {case:?}: a policy this account holds is not reported absent, got {stated:?}"
    );
}
