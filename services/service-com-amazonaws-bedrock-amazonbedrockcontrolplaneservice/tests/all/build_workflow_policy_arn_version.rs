// SPDX-License-Identifier: CC0-1.0

//! A version-qualified Automated Reasoning policy ARN submitted to a call that acts on the
//! POLICY ITSELF, driven end to end over HTTP through the same `MultiServiceRouter` the
//! emulator boots (`crate::support`).
//!
//! # The rule
//!
//! `AutomatedReasoningPolicyArn` admits an optional `:<version>` suffix
//! (`^arn:aws(-[^:]+)?:bedrock:[a-z0-9-]{1,20}:[0-9]{12}:automated-reasoning-policy/[a-z0-9]{12}(:([1-9][0-9]{0,11}))?$`,
//! `smithy_query(query="operation",operation="StartAutomatedReasoningPolicyBuildWorkflow")`),
//! and a version is a FROZEN snapshot of the policy's definition. So a call that acts on the
//! policy itself — rewriting its draft, cutting a version from it, starting a build on it —
//! does not take the suffix the shared shape admits: it is an identifier the operation does
//! not accept, refused with 400 `ValidationException` BEFORE the policy is resolved, so a
//! caller that sent one is told to drop the version rather than told its policy does not
//! exist. The message is the wording Amazon Bedrock answers that validation with
//! (`simparity-wire-aws-v1`): fixed text around the ARN the request carried, which is its
//! only variable part ([`version_refusal`]).
//!
//! A call that addresses a CHILD of the policy — a read, a listing or a cancel of one of its
//! build workflows — resolves the pair against the store instead and reports what it finds,
//! which `automated_reasoning_policy_build_workflows.rs` pins; a delete takes the version on
//! purpose, since that is how one version is removed
//! (`automated_reasoning_policy_deletion.rs`).
//!
//! # What the table below generalises over
//!
//! One row per independent input along the axes the rule spans: WHICH call acts on the
//! policy (the three, each with its own HTTP binding and its own body), the version NUMBER
//! the suffix carries (one the policy has actually cut, one it never cut, and the largest
//! the pattern's `[1-9][0-9]{0,11}` admits), and whether the policy the ARN names exists at
//! all — the refusal is about the identifier, so it does not depend on the store.

use serde_json::{json, Value};

use crate::support::{emulator, label, Emulator, Reply, ACCOUNT, REGION};

/// The fixed text the refusal carries around the ARN the request submitted, written out
/// here rather than read off the crate so this suite pins the sentence a client reads.
fn version_refusal(policy_arn: &str) -> String {
    format!("PolicyArn: +{policy_arn} should not contain version.")
}

/// A policy definition the definition shapes admit
/// (`smithy_query(query="closure",operation="CreateAutomatedReasoningPolicy")`: a type name
/// is `^\p{L}[\p{L}\p{M}0-9_]*( [\p{L}\p{M}0-9_]+)*$`, a rule id `^[A-Z][0-9A-Z]{11}$`), so
/// the draft these rows address carries one and the calls that require a definition have one
/// to send.
fn definition() -> Value {
    json!({
        "version": "1",
        "types": [{
            "name": "Type0",
            "description": "type 0",
            "values": [{ "value": "Value0A" }],
        }],
        "variables": [{
            "name": "variable0",
            "type": "Type0",
            "description": "variable 0",
        }],
        "rules": [{ "id": "R00000000000", "expression": "variable0 == Value0A" }],
    })
}

/// Create a policy carrying a definition, as `(policyArn, definitionHash)`: the unversioned
/// ARN names the policy's draft, and the hash is the concurrency token the calls below carry.
async fn given_policy(emu: &Emulator, name: &str) -> (String, String) {
    let created = emu
        .call(
            "POST",
            "/automated-reasoning-policies",
            Some(json!({ "name": name, "policyDefinition": definition() })),
        )
        .await;
    assert_eq!(
        created.status, 200,
        "setup {name:?}: CreateAutomatedReasoningPolicy must answer 200, got {} {:?}",
        created.status, created.body
    );
    (created.text("policyArn"), created.text("definitionHash"))
}

/// Cut a version of `policy_arn` and hand back the versioned ARN that version is addressed
/// by: the policy's own ARN with the `:<version>` suffix the cut reports.
async fn given_version(emu: &Emulator, policy_arn: &str, definition_hash: &str) -> String {
    let created = emu
        .call(
            "POST",
            &format!(
                "/automated-reasoning-policies/{}/versions",
                label(policy_arn)
            ),
            Some(json!({ "lastUpdatedDefinitionHash": definition_hash })),
        )
        .await;
    assert_eq!(
        created.status, 200,
        "setup: CreateAutomatedReasoningPolicyVersion must answer 200, got {} {:?}",
        created.status, created.body
    );
    format!("{policy_arn}:{}", created.text("version"))
}

/// The calls that act on the policy itself, each as the request a client makes.
#[derive(Clone, Copy, Debug)]
enum Acts {
    /// `StartAutomatedReasoningPolicyBuildWorkflow` — a build runs on the policy's draft.
    StartBuildWorkflow,
    /// `UpdateAutomatedReasoningPolicy` — `policyArn` "must be the ARN of a draft policy".
    UpdateDraft,
    /// `CreateAutomatedReasoningPolicyVersion` — a version is cut from the draft.
    CutVersion,
}

impl Acts {
    /// Make this call against `policy_arn`, carrying `definition_hash` where the call
    /// requires the draft's concurrency token.
    async fn call(self, emu: &Emulator, policy_arn: &str, definition_hash: &str) -> Reply {
        let encoded = label(policy_arn);
        match self {
            Self::StartBuildWorkflow => {
                emu.call(
                    "POST",
                    &format!(
                        "/automated-reasoning-policies/{encoded}/build-workflows/\
                         INGEST_CONTENT/start"
                    ),
                    Some(json!({
                        "workflowContent": {
                            "documents": [{
                                // `AutomatedReasoningPolicyBuildDocumentBlob` is a blob,
                                // which this protocol carries base64-encoded.
                                "document": "cG9saWN5IHJ1bGVz",
                                "documentContentType": "txt",
                                "documentName": "versioned-arn.txt",
                            }]
                        }
                    })),
                )
                .await
            }
            Self::UpdateDraft => {
                emu.call(
                    "PATCH",
                    &format!("/automated-reasoning-policies/{encoded}"),
                    Some(json!({
                        "name": "renamed-by-the-version-suite",
                        "policyDefinition": definition(),
                    })),
                )
                .await
            }
            Self::CutVersion => {
                emu.call(
                    "POST",
                    &format!("/automated-reasoning-policies/{encoded}/versions"),
                    Some(json!({ "lastUpdatedDefinitionHash": definition_hash })),
                )
                .await
            }
        }
    }
}

/// RULE: every call that acts on the policy itself refuses a version-qualified `policyArn`
/// with 400 `ValidationException` and the service's wording, whichever version the suffix
/// names and whether or not the policy is there.
#[tokio::test]
async fn a_version_qualified_policy_arn_is_refused_by_every_call_acting_on_the_policy() {
    let emu = emulator();
    let (policy_arn, hash) = given_policy(&emu, "versioned-arn-policy").await;
    // A version the policy has actually cut, so a row carries an ARN that DOES name a
    // revision this account holds.
    let cut = given_version(&emu, &policy_arn, &hash).await;
    // An ARN of a policy nothing minted, carrying a version too.
    let unminted =
        format!("arn:aws:bedrock:{REGION}:{ACCOUNT}:automated-reasoning-policy/00000000000z");

    // (case, the versioned ARN the request carries)
    let rows: Vec<(&str, String)> = vec![
        ("the version the policy cut", cut),
        ("a version the policy never cut", format!("{policy_arn}:7")),
        (
            "the largest version the shape admits",
            format!("{policy_arn}:999999999999"),
        ),
        (
            "a version of a policy nothing minted",
            format!("{unminted}:1"),
        ),
    ];

    for (row, versioned) in rows {
        for acts in [Acts::StartBuildWorkflow, Acts::UpdateDraft, Acts::CutVersion] {
            let case = format!("{acts:?} with {row}");
            let refused = acts.call(&emu, &versioned, &hash).await;
            assert_eq!(
                (refused.status, refused.error.as_deref()),
                (400, Some("ValidationException")),
                "case {case:?}: a version-qualified policyArn is an identifier this call \
                 does not take, got {} {:?}",
                refused.status,
                refused.body
            );
            assert_eq!(
                refused
                    .body
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or_default(),
                version_refusal(&versioned),
                "case {case:?}: expected the service's wording for the version suffix, got \
                 {:?}",
                refused.body
            );
        }
    }

    // The same calls on the UNVERSIONED ARN are served, so the refusals above are about the
    // suffix and not about the calls. The update goes first: a build this start accepts is
    // work on the policy, and what a call does while one is running is another rule's
    // business (`automated_reasoning_policy_build_workflows.rs`).
    let renamed = Acts::UpdateDraft.call(&emu, &policy_arn, &hash).await;
    assert_eq!(
        renamed.status, 200,
        "case \"the unversioned ARN\": the update must be served, got {} {:?}",
        renamed.status, renamed.body
    );
    let served = Acts::StartBuildWorkflow
        .call(&emu, &policy_arn, &hash)
        .await;
    assert_eq!(
        served.status, 200,
        "case \"the unversioned ARN\": the start must be served, got {} {:?}",
        served.status, served.body
    );
    assert_eq!(
        served.text("policyArn"),
        policy_arn,
        "case \"the unversioned ARN\": the start reports the policy it built, got {:?}",
        served.body
    );
}

/// RULE, the ordering half: the suffix is refused BEFORE the policy is resolved, so a
/// version-qualified ARN of a policy that does not exist is answered as the unsupported
/// identifier it is and never as a missing policy — the two answers a client branches on.
#[tokio::test]
async fn the_version_suffix_is_refused_before_the_policy_is_resolved() {
    let emu = emulator();
    let unminted =
        format!("arn:aws:bedrock:{REGION}:{ACCOUNT}:automated-reasoning-policy/00000000000z");
    // A hash of the shape `AutomatedReasoningPolicyHash` admits (`^[0-9a-z]{128}$`), so the
    // rows below reach the handler rather than the modelled constraint ahead of it.
    let hash = "0".repeat(128);

    // The unversioned ARN of a policy nothing minted IS a missing policy, which is what
    // makes the contrast: same store, same call, only the suffix differs.
    let missing = Acts::StartBuildWorkflow
        .call(&emu, &unminted, &hash)
        .await;
    assert_eq!(
        (missing.status, missing.error.as_deref()),
        (404, Some("ResourceNotFoundException")),
        "case \"an unversioned ARN of a policy nothing minted\": it names no policy, got {} \
         {:?}",
        missing.status,
        missing.body
    );

    let versioned = format!("{unminted}:3");
    let refused = Acts::StartBuildWorkflow
        .call(&emu, &versioned, &hash)
        .await;
    assert_eq!(
        (refused.status, refused.error.as_deref()),
        (400, Some("ValidationException")),
        "case \"a versioned ARN of a policy nothing minted\": the suffix is refused ahead of \
         the lookup, got {} {:?}",
        refused.status,
        refused.body
    );
    assert_eq!(
        refused
            .body
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or_default(),
        version_refusal(&versioned),
        "case \"a versioned ARN of a policy nothing minted\": expected the service's wording \
         for the version suffix, got {:?}",
        refused.body
    );
}
