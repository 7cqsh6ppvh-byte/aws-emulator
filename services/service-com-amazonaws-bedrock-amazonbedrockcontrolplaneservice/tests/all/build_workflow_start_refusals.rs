// SPDX-License-Identifier: CC0-1.0

//! How `StartAutomatedReasoningPolicyBuildWorkflow` REFUSES a start, driven end to end over
//! HTTP through the same `MultiServiceRouter` the emulator boots (`crate::support`).
//!
//! # The rules
//!
//! 1. **An idempotency token answers for ONE request.** `clientRequestToken` makes the
//!    operation "complete no more than once"
//!    (`smithy_query(query="operation",operation="StartAutomatedReasoningPolicyBuildWorkflow")`),
//!    which is a statement about the request it was first bound to: a start carrying a token
//!    already bound to a DIFFERENT request — one asking for another workflow type, or
//!    carrying other source content — is refused with the modelled `ConflictException` (400)
//!    in Amazon Bedrock's fixed sentence, and starts nothing; only a start whose content is
//!    the one that token accepted is answered with the workflow it already started.
//! 2. **A policy a build is still working on is named in the refusal, and nothing else is.**
//!    The second start is refused with the modelled `ResourceInUseException` (400) whose
//!    fixed text is "Existing build workflow in progress for policy arn: " and whose only
//!    variable part is the `policyArn` the request carried — so neither the in-flight
//!    workflow's id nor its status word appears in it.
//!
//! # What the tables below generalise over
//!
//! Rule 1 is asserted over the members a start carries, one row per member a divergent retry
//! can differ in: the workflow type, the document's bytes, its name, its content type, its
//! description, the FORM of `workflowContent` the source carries, and the policy definition
//! the build would start from. Each row runs the same three calls (the start, the identical
//! replay, the divergent replay) against its own policy, so the refusal is about the token's
//! binding rather than about one payload. Rule 2 is asserted over policies whose ARNs differ
//! (the variable part of the sentence) and over pairs of workflow types, with the aged-out
//! control asserting that the guard still admits a start once the build is terminal.

use std::time::Duration;

use serde_json::{json, Value};
use service_com_amazonaws_bedrock_amazonbedrockcontrolplaneservice as bedrock;

use crate::support::{age_build_workflow, emulator, label, Emulator, Reply, REGION};

/// The `ConflictException` sentence a token already bound to another request is refused with.
/// Written out here rather than read off the crate, so the recorded sentence is pinned by
/// this suite independently of the constant that produces it.
const TOKEN_CONFLICT: &str =
    "A different request was previously submitted with the same ClientRequestToken";

/// The fixed text of the `ResourceInUseException` sentence, which the `policyArn` the request
/// carried completes.
const IN_PROGRESS_PREFIX: &str = "Existing build workflow in progress for policy arn: ";

/// A source document's bytes on the wire: `AutomatedReasoningPolicyBuildDocumentBlob` is a
/// `blob` (`@length(1, 5000000)`), which this protocol carries base64-encoded — this is
/// `policy rules`.
const DOCUMENT_BLOB: &str = "cG9saWN5IHJ1bGVz";

/// Other bytes, so a row can differ in the document's CONTENT alone — `other rules`.
const OTHER_DOCUMENT_BLOB: &str = "b3RoZXIgcnVsZXM=";

/// The build workflow type whose content is the source `documents` member
/// (`AutomatedReasoningPolicyWorkflowTypeContent$documents`, "the list of documents to be
/// processed in a document ingestion workflow").
const INGEST_CONTENT: &str = "INGEST_CONTENT";

/// A build workflow type the model names no content form for, so a start of it accepts any
/// form of `workflowContent` — which is what lets a row differ in the FORM alone.
const GENERATE_POLICY_SCENARIOS: &str = "GENERATE_POLICY_SCENARIOS";

/// A second such type, for the row that differs in the workflow TYPE alone.
const RESOLVE_POLICY_AMBIGUITIES: &str = "RESOLVE_POLICY_AMBIGUITIES";

/// The output member the build workflow listing carries its page under.
const SUMMARIES: &str = "automatedReasoningPolicyBuildWorkflowSummaries";

/// How far a workflow a start accepted must be aged to be past the completion the clock owes
/// it: the whole progression the start arms, and a little more.
const PAST_THE_BUILD: Duration =
    bedrock::state::BUILD_WORKFLOW_COMPLETE_AFTER.saturating_add(Duration::from_millis(150));

/// Create a policy and hand back the `policyArn` it minted.
async fn policy(emu: &Emulator, name: &str) -> String {
    let created = emu
        .call(
            "POST",
            "/automated-reasoning-policies",
            Some(json!({ "name": name })),
        )
        .await;
    assert_eq!(
        created.status, 200,
        "case {name:?}: CreateAutomatedReasoningPolicy must answer 200, got {} {:?}",
        created.status, created.body
    );
    created.text("policyArn")
}

/// `StartAutomatedReasoningPolicyBuildWorkflow`: the `sourceContent` is the request's
/// `@httpPayload`, the policy ARN and the workflow type are path labels, and
/// `clientRequestToken` is the `@idempotencyToken` the model binds to the
/// `x-amz-client-token` HEADER.
async fn start(
    emu: &Emulator,
    policy_arn: &str,
    workflow_type: &str,
    source: Value,
    client_request_token: Option<&str>,
) -> Reply {
    let path = format!(
        "/automated-reasoning-policies/{}/build-workflows/{workflow_type}/start",
        label(policy_arn)
    );
    let headers: Vec<(&str, &str)> = client_request_token
        .map(|token| vec![("x-amz-client-token", token)])
        .unwrap_or_default();
    emu.call_with_headers(REGION, "POST", &path, Some(source), &headers)
        .await
}

/// `ListAutomatedReasoningPolicyBuildWorkflows`, whose page is what proves a refused start
/// stored nothing.
async fn started_workflow_ids(emu: &Emulator, case: &str, policy_arn: &str) -> Vec<String> {
    let reply = emu
        .call(
            "GET",
            &format!(
                "/automated-reasoning-policies/{}/build-workflows",
                label(policy_arn)
            ),
            None,
        )
        .await;
    assert_eq!(
        reply.status, 200,
        "case {case:?}: the listing must answer 200, got {} {:?}",
        reply.status, reply.body
    );
    reply
        .get(SUMMARIES)
        .as_array()
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: {SUMMARIES} is a required list, got {:?}",
                reply.body
            )
        })
        .iter()
        .map(|summary| {
            summary
                .get("buildWorkflowId")
                .and_then(Value::as_str)
                .unwrap_or_else(|| {
                    panic!("case {case:?}: a summary carries a buildWorkflowId, got {summary:?}")
                })
                .to_string()
        })
        .collect()
}

/// One source document, as `AutomatedReasoningPolicyBuildWorkflowDocument` spells it.
fn document(blob: &str, name: &str, content_type: &str, description: Option<&str>) -> Value {
    let mut document = json!({
        "document": blob,
        "documentContentType": content_type,
        "documentName": name,
    });
    if let Some(description) = description {
        document["documentDescription"] = json!(description);
    }
    document
}

/// `sourceContent` carrying one document under `workflowContent$documents`, which is
/// modelled `@length(1, 1)`.
fn documents_source(blob: &str, name: &str, content_type: &str, description: Option<&str>) -> Value {
    json!({
        "workflowContent": { "documents": [document(blob, name, content_type, description)] },
    })
}

/// The baseline source every row's FIRST start carries.
fn baseline_source() -> Value {
    documents_source(DOCUMENT_BLOB, "rules.txt", "txt", Some("the baseline"))
}

/// `sourceContent` carrying repair annotations rather than a document — another FORM of
/// `workflowContent` (`AutomatedReasoningPolicyBuildWorkflowRepairContent$annotations`).
fn repair_source() -> Value {
    json!({
        "workflowContent": {
            "policyRepairAssets": {
                "annotations": [{ "deleteRule": { "ruleId": "R00000000001" } }],
            },
        },
    })
}

/// The baseline source with the policy definition a build may start from added beside it
/// (`AutomatedReasoningPolicyBuildWorkflowSource$policyDefinition`).
fn source_with_definition() -> Value {
    let mut source = baseline_source();
    source["policyDefinition"] = json!({
        "version": "1",
        "types": [],
        "variables": [],
        "rules": [{ "id": "R00000000001", "expression": "returnWindow == Open" }],
    });
    source
}

/// One row of rule 1: what the first start asks for, and what the divergent retry asks for
/// under the SAME token.
struct Divergence {
    case: &'static str,
    first_type: &'static str,
    first_source: Value,
    other_type: &'static str,
    other_source: Value,
}

/// Every member a divergent retry can differ in: the workflow type, each member of the
/// document the source carries, the form of `workflowContent`, and the policy definition the
/// build starts from. The rows whose divergence is NOT the type use a type the model names no
/// content form for, so the two sources are both content that type is built from and the row
/// isolates the member it varies.
fn divergences() -> Vec<Divergence> {
    vec![
        Divergence {
            case: "the workflow type",
            first_type: GENERATE_POLICY_SCENARIOS,
            first_source: baseline_source(),
            other_type: RESOLVE_POLICY_AMBIGUITIES,
            other_source: baseline_source(),
        },
        Divergence {
            case: "the document's bytes",
            first_type: INGEST_CONTENT,
            first_source: baseline_source(),
            other_type: INGEST_CONTENT,
            other_source: documents_source(
                OTHER_DOCUMENT_BLOB,
                "rules.txt",
                "txt",
                Some("the baseline"),
            ),
        },
        Divergence {
            case: "the document's name",
            first_type: INGEST_CONTENT,
            first_source: baseline_source(),
            other_type: INGEST_CONTENT,
            other_source: documents_source(
                DOCUMENT_BLOB,
                "other-rules.txt",
                "txt",
                Some("the baseline"),
            ),
        },
        Divergence {
            case: "the document's content type",
            first_type: INGEST_CONTENT,
            first_source: baseline_source(),
            other_type: INGEST_CONTENT,
            // `AutomatedReasoningPolicyBuildDocumentContentType` admits `pdf` beside `txt`.
            other_source: documents_source(
                DOCUMENT_BLOB,
                "rules.txt",
                "pdf",
                Some("the baseline"),
            ),
        },
        Divergence {
            case: "the document's description",
            first_type: INGEST_CONTENT,
            first_source: baseline_source(),
            other_type: INGEST_CONTENT,
            other_source: documents_source(DOCUMENT_BLOB, "rules.txt", "txt", None),
        },
        Divergence {
            case: "the form of workflowContent",
            first_type: GENERATE_POLICY_SCENARIOS,
            first_source: baseline_source(),
            other_type: GENERATE_POLICY_SCENARIOS,
            other_source: repair_source(),
        },
        Divergence {
            case: "the policy definition the build starts from",
            first_type: GENERATE_POLICY_SCENARIOS,
            first_source: baseline_source(),
            other_type: GENERATE_POLICY_SCENARIOS,
            other_source: source_with_definition(),
        },
    ]
}

/// RULE 1: a token replayed with the request it was bound to answers with the workflow it
/// already started, and a token replayed with ANY other request is refused
/// `ConflictException` in one fixed sentence and starts nothing.
#[tokio::test]
async fn a_token_replayed_with_other_content_is_refused_and_starts_nothing() {
    let emu = emulator();

    for (index, row) in divergences().into_iter().enumerate() {
        let case = row.case;
        // One policy per row, so the divergent retry is weighed against its own token's
        // binding rather than against another row's workflow.
        let policy_arn = policy(&emu, &format!("token policy {index}")).await;
        let token = format!("token{index}");

        let first = start(
            &emu,
            &policy_arn,
            row.first_type,
            row.first_source.clone(),
            Some(&token),
        )
        .await;
        assert_eq!(
            first.status, 200,
            "case {case:?}: the first start must answer 200, got {} {:?}",
            first.status, first.body
        );
        let started = first.text("buildWorkflowId");

        // The replay of the request the token WAS bound to is the workflow it started.
        let replay = start(
            &emu,
            &policy_arn,
            row.first_type,
            row.first_source,
            Some(&token),
        )
        .await;
        assert_eq!(
            (replay.status, replay.get("buildWorkflowId")),
            (200, json!(started)),
            "case {case:?}: an identical replay must answer with the workflow the token \
             already started, got {} {:?}",
            replay.status,
            replay.body
        );

        // The same token with another request is a conflict.
        let diverged = start(
            &emu,
            &policy_arn,
            row.other_type,
            row.other_source,
            Some(&token),
        )
        .await;
        assert_eq!(
            (diverged.status, diverged.error.as_deref()),
            (400, Some("ConflictException")),
            "case {case:?}: a token bound to another request must be refused 400 \
             ConflictException, got {} {:?}",
            diverged.status,
            diverged.body
        );
        let answered = message(&diverged);
        assert_eq!(
            answered, TOKEN_CONFLICT,
            "case {case:?}: expected the fixed sentence {TOKEN_CONFLICT:?}, got {answered:?}"
        );

        // The refused start created nothing: the policy still holds the ONE workflow its
        // token started.
        let listed = started_workflow_ids(&emu, case, &policy_arn).await;
        assert_eq!(
            listed,
            vec![started.clone()],
            "case {case:?}: the refused start must store no workflow, got {listed:?}"
        );
    }
}

/// RULE 1, the other half: the conflict is about the TOKEN's binding, so the very request
/// that was refused under a bound token is accepted under a fresh one, and under no token at
/// all.
#[tokio::test]
async fn the_same_content_is_accepted_under_another_token() {
    let emu = emulator();

    for (index, token) in [Some("freshtoken"), None].into_iter().enumerate() {
        let case = format!("under the token {token:?}");
        let policy_arn = policy(&emu, &format!("fresh token policy {index}")).await;
        let bound = start(
            &emu,
            &policy_arn,
            GENERATE_POLICY_SCENARIOS,
            baseline_source(),
            Some("boundtoken"),
        )
        .await;
        assert_eq!(
            bound.status, 200,
            "case {case:?}: the first start must answer 200, got {} {:?}",
            bound.status, bound.body
        );
        // The first workflow is carried past its build, so the second start is weighed by
        // the token rule alone rather than by the one-build-at-a-time rule.
        age_build_workflow(
            &emu,
            &policy_arn,
            &bound.text("buildWorkflowId"),
            PAST_THE_BUILD,
        );

        let accepted = start(
            &emu,
            &policy_arn,
            GENERATE_POLICY_SCENARIOS,
            repair_source(),
            token,
        )
        .await;
        assert_eq!(
            accepted.status, 200,
            "case {case:?}: content no token binds must still start a workflow, got {} {:?}",
            accepted.status, accepted.body
        );
        assert_ne!(
            accepted.text("buildWorkflowId"),
            bound.text("buildWorkflowId"),
            "case {case:?}: a start under another token is another workflow"
        );
    }
}

/// RULE 2: the busy-policy refusal names the policy the request addressed, in fixed text, and
/// carries nothing of the build that is holding it.
#[tokio::test]
async fn the_busy_policy_refusal_names_the_policy_and_nothing_else() {
    let emu = emulator();

    // Rows differ in the pair of workflow types asked for and in the policy (so the ARN the
    // sentence carries differs row by row), which is what shows the variable part comes from
    // the request.
    let rows: &[(&str, &str, &str)] = &[
        ("the same type twice", INGEST_CONTENT, INGEST_CONTENT),
        (
            "two different types",
            INGEST_CONTENT,
            GENERATE_POLICY_SCENARIOS,
        ),
        (
            "a scenario build after an ingestion",
            GENERATE_POLICY_SCENARIOS,
            RESOLVE_POLICY_AMBIGUITIES,
        ),
    ];

    for (index, (case, first_type, second_type)) in rows.iter().enumerate() {
        let policy_arn = policy(&emu, &format!("in use policy {index}")).await;
        let first = start(&emu, &policy_arn, first_type, baseline_source(), None).await;
        assert_eq!(
            first.status, 200,
            "case {case:?}: the first start must answer 200, got {} {:?}",
            first.status, first.body
        );
        let first_id = first.text("buildWorkflowId");

        let refused = start(&emu, &policy_arn, second_type, baseline_source(), None).await;
        assert_eq!(
            (refused.status, refused.error.as_deref()),
            (400, Some("ResourceInUseException")),
            "case {case:?}: a policy a build is working on cannot take another (400 \
             ResourceInUseException), got {} {:?}",
            refused.status,
            refused.body
        );
        let answered = message(&refused);
        let expected = format!("{IN_PROGRESS_PREFIX}{policy_arn}");
        assert_eq!(
            answered, expected,
            "case {case:?}: expected {expected:?}, got {answered:?}"
        );
        // Nothing of the in-flight build appears in it: not its id, and no status word of
        // the progression a build passes through.
        for forbidden in [
            first_id.as_str(),
            bedrock::state::BUILD_WORKFLOW_STATUS_SCHEDULED,
            bedrock::state::BUILD_WORKFLOW_STATUS_PREPROCESSING,
            bedrock::state::BUILD_WORKFLOW_STATUS_BUILDING,
        ] {
            assert!(
                !answered.contains(forbidden),
                "case {case:?}: the sentence must not carry {forbidden:?}, got {answered:?}"
            );
        }

        // The detection itself is unchanged: once the first workflow is terminal the policy
        // takes another start. It is aged past the progression the start armed rather than
        // waited out.
        age_build_workflow(&emu, &policy_arn, &first_id, PAST_THE_BUILD);
        let admitted = start(&emu, &policy_arn, second_type, baseline_source(), None).await;
        assert_eq!(
            admitted.status, 200,
            "case {case:?}: a policy whose build is terminal takes another, got {} {:?}",
            admitted.status, admitted.body
        );
    }
}

/// The `$.message` of an error envelope, or the empty string when it carries none.
fn message(reply: &Reply) -> String {
    reply
        .body
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}
