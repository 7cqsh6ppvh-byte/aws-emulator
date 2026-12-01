// SPDX-License-Identifier: CC0-1.0

//! Which actions this front door resolves, against the operations its model declares.
//!
//! RULE: an `awsQuery` call is refused `400` `InvalidAction` only when its `Action` names no
//! operation THIS service's model declares; every action the model does declare resolves to
//! that operation's own handler, which answers the operation — or, for one this emulator has
//! not implemented yet, the `501` `NotImplemented` that says so.
//!
//! The distinction is the one a client acts on: `InvalidAction` says the API has no such
//! call, so retrying or upgrading the SDK is pointless, while `501` says the call exists and
//! nobody has written it here yet.
//!
//! Neither side of the rule is spelled out as a list here. The actions come from the SERVICE
//! shape of this crate's own `smithy-model/` file — the same file the schemas are rendered
//! from — and which of them are still stubs comes from the stub census, the
//! `//! SCAFFOLDED, NOT IMPLEMENTED:` marker line in `src/ops/`. So the next model refresh
//! that adds an operation fails here until that operation is routed, rather than silently
//! answering a client that the API has no such call.

use std::collections::{BTreeMap, BTreeSet};

use super::sts_sessions::{call, element, emulator_with_iam, LONG_TERM_KEY};

/// The code AWS answers an action its API does not declare with.
const INVALID_ACTION: &str = "InvalidAction";

/// The code and status the scaffold channel answers an operation nobody has implemented
/// with (`src/scaffolded.rs`).
const NOT_IMPLEMENTED: &str = "NotImplemented";
const NOT_IMPLEMENTED_STATUS: u16 = 501;

/// This service's own Smithy model: the one statement of which operations it has.
const MODEL_JSON: &str =
    include_str!("../../smithy-model/com-amazonaws-sts-awssecuritytokenservicev20110615.json");

/// The marker line that records an operation nobody has implemented yet.
const SCAFFOLD_MARKER: &str = "//! SCAFFOLDED, NOT IMPLEMENTED:";

/// The header line each handler names its operation in.
const OP_HEADER: &str = "//! @op ";

/// Every operation the model BINDS to the service, by short name.
fn modelled_actions() -> BTreeSet<String> {
    let model: serde_json::Value =
        serde_json::from_str(MODEL_JSON).expect("this crate's model is JSON");
    let shapes = model
        .get("shapes")
        .and_then(serde_json::Value::as_object)
        .expect("a Smithy model has shapes");
    let service = shapes
        .values()
        .find(|shape| shape.get("type").and_then(serde_json::Value::as_str) == Some("service"))
        .expect("this model declares one service shape");
    let bound = service
        .get("operations")
        .and_then(serde_json::Value::as_array)
        .expect("the service shape binds operations");
    let actions: BTreeSet<String> = bound
        .iter()
        .filter_map(|entry| entry.get("target").and_then(serde_json::Value::as_str))
        .filter_map(|target| target.rsplit('#').next())
        .map(str::to_string)
        .collect();
    assert!(
        !actions.is_empty(),
        "the model must bind at least one operation, got {bound:?}"
    );
    actions
}

/// The operations still carrying the stub census marker, by the name their own header states.
fn scaffolded_actions() -> BTreeSet<String> {
    let ops = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("src")
        .join("ops");
    let mut scaffolded = BTreeSet::new();
    for entry in std::fs::read_dir(&ops).expect("the crate has an ops directory") {
        let path = entry.expect("a readable directory entry").path();
        if path.extension().is_none_or(|extension| extension != "rs") {
            continue;
        }
        let source = std::fs::read_to_string(&path).expect("a readable handler");
        if !source.contains(SCAFFOLD_MARKER) {
            continue;
        }
        let named = source
            .lines()
            .find_map(|line| line.strip_prefix(OP_HEADER))
            .unwrap_or_else(|| panic!("{path:?} carries the census marker but names no @op"));
        scaffolded.insert(named.trim().to_string());
    }
    scaffolded
}

/// One form parameter.
fn field(name: &'static str, value: &str) -> (&'static str, String) {
    (name, value.to_string())
}

/// A PEM-encoded PKCS #10 request's envelope: `certificateSigningRequestType` is
/// `@length 1..32768` over `^[\u0009\u000A\u000D\u0020-\u00FF]+$`
/// (`smithy_query(query="operation",operation="GetCertificate")`), which this satisfies, so
/// the call reaches the handler rather than the boundary.
const CERTIFICATE_SIGNING_REQUEST: &str = "-----BEGIN CERTIFICATE REQUEST-----\n\
     MIIBETCBuAIBADBWMQswCQYDVQQGEwJVUzELMAkGA1UECAwCV0ExEDAOBgNVBAcM\n\
     -----END CERTIFICATE REQUEST-----\n";

/// A workload identity provider ARN of the form the member documents:
/// "arn:aws:iam::444455556666:workload-identity-provider/provider-id"
/// (`smithy_query(query="doc",shape="GetTrustBundlesRequest",member="ProviderArn")`).
const PROVIDER_ARN: &str = "arn:aws:iam::444455556666:workload-identity-provider/provider-id";

/// A workload identity template ARN inside `workloadIdentityTemplateArnType`'s pattern
/// (`^arn:[^:]+:iam::(\d{12}|o-[a-z0-9]{10,32}):workload-identity-template/[\w+=,.@/-]+$`).
const TEMPLATE_ARN: &str = "arn:aws:iam::444455556666:workload-identity-template/example";

/// Enough members per operation to pass its modelled constraints and REACH its handler, so a
/// row's answer is the handler's own and not the boundary walk's. An operation whose input
/// needs nothing has no entry.
fn members_reaching_the_handler() -> BTreeMap<&'static str, Vec<(&'static str, String)>> {
    BTreeMap::from([
        (
            "AssumeRole",
            vec![
                field("RoleArn", "arn:aws:iam::000000000000:role/demo"),
                field("RoleSessionName", "probe"),
            ],
        ),
        (
            "AssumeRoleWithSAML",
            vec![
                field("RoleArn", "arn:aws:iam::000000000000:role/demo"),
                field(
                    "PrincipalArn",
                    "arn:aws:iam::000000000000:saml-provider/demo",
                ),
                field("SAMLAssertion", "dGhlLWFzc2VydGlvbg=="),
            ],
        ),
        (
            "AssumeRoleWithWebIdentity",
            vec![
                field("RoleArn", "arn:aws:iam::000000000000:role/demo"),
                field("RoleSessionName", "probe"),
                field("WebIdentityToken", "a.b.c"),
            ],
        ),
        (
            "AssumeRoot",
            vec![
                field("TargetPrincipal", "000000000000"),
                field("TaskPolicyArn.arn", "arn:aws:iam::aws:policy/root-task/demo"),
            ],
        ),
        (
            "DecodeAuthorizationMessage",
            vec![field("EncodedMessage", "not-an-encoded-message")],
        ),
        (
            "GetAccessKeyInfo",
            vec![field("AccessKeyId", "AKIAEXAMPLEKEYID0001")],
        ),
        (
            "GetCertificate",
            vec![field(
                "CertificateSigningRequest",
                CERTIFICATE_SIGNING_REQUEST,
            )],
        ),
        (
            "GetDelegatedAccessToken",
            vec![field("TradeInToken", "a-trade-in-token")],
        ),
        ("GetFederationToken", vec![field("Name", "probe")]),
        ("GetTrustBundles", vec![field("ProviderArn", PROVIDER_ARN)]),
        (
            "GetWebIdentityToken",
            vec![
                field("SigningAlgorithm", "RS256"),
                field("Audience.member.1", "https://relying.party"),
            ],
        ),
        (
            "IssueWorkloadIdentityContext",
            vec![
                field("AttestationDocument", "{\"aws/example\":\"value\"}"),
                field("WorkloadIdentityTemplateArn", TEMPLATE_ARN),
            ],
        ),
    ])
}

#[tokio::test]
async fn every_action_the_model_binds_resolves_to_an_operation() {
    let (router, _engine) = emulator_with_iam();

    // No members at all: routing happens before the boundary walk, so an action that
    // resolves answers its own refusal for what the request lacks — never `InvalidAction`.
    for action in modelled_actions() {
        let (status, body) = call(&router, LONG_TERM_KEY, &action, &[]).await;
        assert_ne!(
            element(&body, "Code").as_deref(),
            Some(INVALID_ACTION),
            "case {action:?}: an action the model binds was answered as one the API does not \
             have: {status} {body}"
        );
    }
}

#[tokio::test]
async fn the_stub_census_decides_which_bound_actions_answer_the_scaffold_signal() {
    let (router, _engine) = emulator_with_iam();
    let scaffolded = scaffolded_actions();
    let members = members_reaching_the_handler();

    for action in modelled_actions() {
        let reaching = members.get(action.as_str()).cloned().unwrap_or_default();
        let (status, body) = call(&router, LONG_TERM_KEY, &action, &reaching).await;
        if scaffolded.contains(&action) {
            assert_eq!(
                (status, element(&body, "Code").as_deref()),
                (NOT_IMPLEMENTED_STATUS, Some(NOT_IMPLEMENTED)),
                "case {action:?}: an operation still carrying the census marker must answer \
                 the scaffold signal, got {status} {body}"
            );
        } else {
            assert_ne!(
                status, NOT_IMPLEMENTED_STATUS,
                "case {action:?}: an operation with no census marker answered the scaffold \
                 signal: {body}"
            );
        }
    }
}

#[tokio::test]
async fn an_action_the_model_binds_no_operation_for_is_the_invalid_action_refusal() {
    let (router, _engine) = emulator_with_iam();

    // The rows differ along HOW the action misses the model: a call of another service, a
    // near miss of one this model declares, a plural of one, and the empty action.
    let rows = [
        ("another service's call", "CreateRole"),
        ("a near miss of a bound action", "GetCertificates"),
        ("a plural of a bound action", "IssueWorkloadIdentityContexts"),
        ("no action name at all", ""),
    ];
    let bound = modelled_actions();

    for (case, action) in rows {
        assert!(
            !bound.contains(action),
            "case {case:?}: {action:?} is an action the model binds, so it is the wrong row \
             for this rule"
        );
        let (status, body) = call(&router, LONG_TERM_KEY, action, &[]).await;
        assert_eq!(
            (status, element(&body, "Code").as_deref()),
            (400, Some(INVALID_ACTION)),
            "case {case:?}: expected 400 {INVALID_ACTION}, got {status} {body}"
        );
        assert_eq!(
            element(&body, "Message").as_deref(),
            Some(format!("Could not find operation {action} for version 2011-06-15").as_str()),
            "case {case:?}: expected the sentence naming the action and the version, got {body}"
        );
    }
}
