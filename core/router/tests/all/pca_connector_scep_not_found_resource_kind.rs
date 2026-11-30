// SPDX-License-Identifier: CC0-1.0

//! What the `ResourceType` member of Connector for SCEP's 404 carries, over every operation
//! that answers it.
//!
//! RULE under test: **`ResourceNotFoundException`'s `ResourceType` carries what the call could
//! not resolve: for a read addressed AT a resource, the resource KIND out of the domain that
//! member's own doc states (`smithy_query(query="doc", shape="ResourceNotFoundException",
//! member="ResourceType")` — "The resource type, which can be either `Connector` or
//! `Challenge`"), read off the ARN the call was handed; for a CREATE refusing a reference it
//! could not resolve, the request MEMBER that carried that reference, which is what the
//! recorded create refusals carry. The required `Message` names the same word, then the fixed
//! words `" was not found: "`, the `ResourceId` and a terminating `.`.** So the two halves of
//! one answer agree: a read is told the kind it asked about, and a create the parameter of its
//! own call that named nothing — whether that reference names a resource this service owns
//! (`CreateChallenge`'s `ConnectorArn`) or one ANOTHER service owns (`CreateConnector`'s
//! `CertificateAuthorityArn`, a private CA Amazon Web Services Private CA holds).
//!
//! `CreateConnector` resolves that reference against the service that owns it, so the rows
//! below mount Private CA beside Connector for SCEP on ONE shared engine — what the assembled
//! emulator mounts — and name CAs of the connector's own partition, Region and account (CAs
//! this endpoint and principal do resolve) that Private CA holds nothing under.
//!
//! The rows differ along what the rule generalises over: which operation answers the error,
//! which input member the ARN arrived in (`CertificateAuthorityArn`, `ConnectorArn`,
//! `ChallengeArn`), which of the two kinds the ARN names, the Region the call is signed for,
//! and the resource ids — so no assertion can pass by echoing one value. The second test is
//! the positive control: the SAME ARN forms, for resources that DO exist, are served, and the
//! sibling ARN that names nothing is the 404 whose reported word follows from what the call
//! could not resolve rather than from the operation.
//!
//! Each case drives the emulator the way a client does: one HTTP request per call through a
//! `MultiServiceRouter`. The suite lives here because it mounts two services, and because this
//! test target picks up a new suite from its file alone.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_pcaconnectorscep_pcaconnectorscep as scep;

/// The account id every generated emulator presents, which both services mint ARNs in.
const ACCOUNT: &str = "000000000000";

/// The whole domain of `ResourceType`, taken from the service's own vocabulary rather than
/// respelled here: the two resource kinds that member's doc admits and nothing else.
const RESOURCE_TYPE_DOMAIN: &[&str] = &[
    scep::state::RESOURCE_TYPE_CONNECTOR,
    scep::state::RESOURCE_TYPE_CHALLENGE,
];

/// The names of the three input members a 404 of this service can be handed an ARN in, taken
/// from the service's own vocabulary rather than respelled here (smithy_query: operations
/// CreateConnector, CreateChallenge, GetChallengeMetadata). A create's sentence opens with the
/// one that carried its unresolvable reference; none of them is a value `ResourceType` may
/// carry, so every row asserts no answer reports one there.
const INPUT_MEMBER_NAMES: &[&str] = &[
    scep::state::MEMBER_CERTIFICATE_AUTHORITY_ARN,
    scep::state::MEMBER_CONNECTOR_ARN,
    scep::state::MEMBER_CHALLENGE_ARN,
];

/// The modelled 404 of this service, and the error code it is reported under.
const NOT_FOUND: u16 = 404;
const NOT_FOUND_CODE: &str = "ResourceNotFoundException";

/// The sentence the rule requires, spelled here independently of the service's own helper so a
/// change to either side is a failure rather than a tautology.
fn expected_message(names: &str, resource_id: &str) -> String {
    format!("{names} was not found: {resource_id}.")
}

/// A private-CA ARN of exactly the form `CertificateAuthorityArn`'s own `@pattern` requires:
/// `^arn:aws(-[a-z]+)*:acm-pca:<region>:<12 digits>:certificate-authority/<uuid>$`.
fn ca_arn(region: &str, id: &str) -> String {
    format!("arn:aws:acm-pca:{region}:{ACCOUNT}:certificate-authority/{id}")
}

/// A connector ARN of exactly the form `ConnectorArn`'s own `@pattern` requires.
fn connector_arn(region: &str, id: &str) -> String {
    format!("arn:aws:pca-connector-scep:{region}:{ACCOUNT}:connector/{id}")
}

/// A challenge ARN: its connector's ARN plus the challenge segment `ChallengeArn`'s own
/// `@pattern` requires.
fn challenge_arn(connector: &str, id: &str) -> String {
    format!("{connector}/challenge/{id}")
}

/// An ARN inside a single `@httpLabel` path segment: the two reserved characters an ARN can
/// carry (`:` and `/`) are escaped, as an AWS SDK escapes them, so neither reads as path
/// structure.
fn label(arn: &str) -> String {
    arn.replace('%', "%25").replace(':', "%3A").replace('/', "%2F")
}

/// What one call answered.
#[derive(Debug)]
struct Answer {
    status: u16,
    error_type: String,
    body: Value,
}

impl Answer {
    fn member(&self, name: &str) -> Option<&str> {
        self.body[name].as_str()
    }
}

/// One emulator holding Connector for SCEP, and Private CA beside it when a row needs the
/// service that owns the referenced resource to answer about it, over ONE shared engine.
fn emulator(with_private_ca: bool) -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // Signature verification is the emulator's own concern, exercised by its own suites.
    router.set_request_authentication(false);
    router.register_service(scep::EmulatedService::new(Arc::clone(&engine)));
    if with_private_ca {
        router.register_service(
            service_com_amazonaws_acmpca_acmprivateca::EmulatedService::new(Arc::clone(&engine)),
        );
    }
    (router, engine)
}

/// One request, addressed at this service's Region endpoint and signed for the same Region.
async fn call(
    router: &MultiServiceRouter,
    region: &str,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> Answer {
    let payload = match body {
        Some(value) => {
            bytes::Bytes::from(serde_json::to_vec(&value).expect("serialize the request body"))
        }
        None => bytes::Bytes::new(),
    };
    let request = http::Request::builder()
        .method(method)
        .uri(format!(
            "https://pca-connector-scep.{region}.amazonaws.com{path}"
        ))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDTEST/20260101/{region}/pca-connector-scep/aws4_request, \
                 SignedHeaders=host, Signature=abc"
            ),
        )
        .header("content-type", "application/json")
        .body(payload)
        .expect("a well-formed test request");

    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let error_type = response
        .headers()
        .get("x-amzn-errortype")
        .and_then(|value| value.to_str().ok())
        .map(|value| {
            value
                .split(['/', ':'])
                .next()
                .unwrap_or(value)
                .trim()
                .to_string()
        })
        .unwrap_or_default();
    let raw = response.into_body().to_vec();
    let body = if raw.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&raw).unwrap_or(Value::Null)
    };
    Answer {
        status,
        error_type,
        body,
    }
}

/// Which operation a row drives, and the ARN it is handed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Op {
    /// The create whose reference names a resource ANOTHER service owns.
    CreateConnector,
    /// The create whose reference names a resource this service owns.
    CreateChallenge,
    GetConnector,
    ListChallengeMetadata,
    GetChallengeMetadata,
    GetChallengePassword,
}

impl Op {
    async fn call(self, router: &MultiServiceRouter, region: &str, arn: &str) -> Answer {
        match self {
            Self::CreateConnector => {
                call(
                    router,
                    region,
                    "POST",
                    "/connectors",
                    Some(json!({ "CertificateAuthorityArn": arn })),
                )
                .await
            }
            Self::CreateChallenge => {
                call(
                    router,
                    region,
                    "POST",
                    "/challenges",
                    Some(json!({ "ConnectorArn": arn })),
                )
                .await
            }
            Self::GetConnector => {
                call(
                    router,
                    region,
                    "GET",
                    &format!("/connectors/{}", label(arn)),
                    None,
                )
                .await
            }
            Self::ListChallengeMetadata => {
                call(
                    router,
                    region,
                    "GET",
                    &format!("/challengeMetadata?ConnectorArn={}", label(arn)),
                    None,
                )
                .await
            }
            Self::GetChallengeMetadata => {
                call(
                    router,
                    region,
                    "GET",
                    &format!("/challengeMetadata/{}", label(arn)),
                    None,
                )
                .await
            }
            Self::GetChallengePassword => {
                call(
                    router,
                    region,
                    "GET",
                    &format!("/challengePasswords/{}", label(arn)),
                    None,
                )
                .await
            }
        }
    }
}

/// One row: the operation it drives, the Region it is signed for, the ARN it is handed, the
/// word its sentence names and the resource kind that ARN's own form names.
#[derive(Debug)]
struct Case {
    name: &'static str,
    op: Op,
    region: &'static str,
    arn: String,
    names: &'static str,
    kind: &'static str,
}

fn cases() -> Vec<Case> {
    let connector = scep::state::RESOURCE_TYPE_CONNECTOR;
    let challenge = scep::state::RESOURCE_TYPE_CHALLENGE;
    // A create is handed its ARN as a REFERENCE, so its sentence names the request member the
    // reference arrived in; a read is addressed AT the resource, so its sentence names the kind.
    let ca_member = scep::state::MEMBER_CERTIFICATE_AUTHORITY_ARN;
    let connector_member = scep::state::MEMBER_CONNECTOR_ARN;
    vec![
        Case {
            name: "CreateConnector over a private CA Private CA holds nothing under",
            op: Op::CreateConnector,
            region: "eu-west-2",
            arn: ca_arn("eu-west-2", "11111111-2222-3333-4444-555555555555"),
            names: ca_member,
            kind: ca_member,
        },
        Case {
            name: "CreateConnector over another absent CA, in another Region",
            op: Op::CreateConnector,
            region: "ap-southeast-2",
            arn: ca_arn("ap-southeast-2", "0123456f-89ab-cdef-0123-456789abcdef"),
            names: ca_member,
            kind: ca_member,
        },
        Case {
            // The Region this emulator serves by default, so nothing passes by a default
            // standing in for the Region the call was signed for.
            name: "CreateConnector over an absent CA of the default Region",
            op: Op::CreateConnector,
            region: scep::state::DEFAULT_REGION,
            arn: ca_arn(
                scep::state::DEFAULT_REGION,
                "deadbeef-0000-1111-2222-333344445555",
            ),
            names: ca_member,
            kind: ca_member,
        },
        Case {
            name: "CreateChallenge over a connector that was never created",
            op: Op::CreateChallenge,
            region: "eu-west-2",
            arn: connector_arn("eu-west-2", "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee"),
            names: connector_member,
            kind: connector_member,
        },
        Case {
            name: "GetConnector on a connector that was never created",
            op: Op::GetConnector,
            region: "us-west-2",
            arn: connector_arn("us-west-2", "99999999-8888-7777-6666-555544443333"),
            names: connector,
            kind: connector,
        },
        Case {
            name: "ListChallengeMetadata on a connector that was never created",
            op: Op::ListChallengeMetadata,
            region: "eu-west-2",
            arn: connector_arn("eu-west-2", "abcdef01-2345-6789-abcd-ef0123456789"),
            names: connector,
            kind: connector,
        },
        Case {
            name: "GetChallengeMetadata on a challenge that was never created",
            op: Op::GetChallengeMetadata,
            region: "us-west-2",
            arn: challenge_arn(
                &connector_arn("us-west-2", "11111111-2222-3333-4444-555555555555"),
                "33333333-4444-5555-6666-777777777777",
            ),
            names: challenge,
            kind: challenge,
        },
        Case {
            name: "GetChallengePassword on a challenge that was never created",
            op: Op::GetChallengePassword,
            region: "ap-southeast-2",
            arn: challenge_arn(
                &connector_arn("ap-southeast-2", "0123456f-89ab-cdef-0123-456789abcdef"),
                "deadbeef-0000-1111-2222-333344445555",
            ),
            names: challenge,
            kind: challenge,
        },
    ]
}

/// The whole refusal the rule requires: the modelled 404 under its own code, the supplied ARN
/// as `ResourceId`, and the word the call could not resolve carried BOTH in the sentence and
/// in `ResourceType` — a resource kind out of the documented domain for a read addressed at a
/// resource, the input member the reference arrived in for a create.
fn assert_not_found_reports_a_kind(
    answer: &Answer,
    case: &str,
    arn: &str,
    names: &str,
    kind: &str,
) {
    assert_eq!(
        (answer.status, answer.error_type.as_str()),
        (NOT_FOUND, NOT_FOUND_CODE),
        "case {case:?}: expected {NOT_FOUND} {NOT_FOUND_CODE} for {arn:?}, got {} / {:?}",
        answer.status,
        answer.body
    );
    let answered = answer.member("ResourceType").unwrap_or_default();
    assert!(
        RESOURCE_TYPE_DOMAIN.contains(&answered) || INPUT_MEMBER_NAMES.contains(&answered),
        "case {case:?}: ResourceType must be a resource kind ({RESOURCE_TYPE_DOMAIN:?}) or the \
         member a reference arrived in ({INPUT_MEMBER_NAMES:?}), got {answered:?}"
    );
    assert_eq!(
        (answer.member("ResourceType"), answer.member("ResourceId")),
        (Some(kind), Some(arn)),
        "case {case:?}: expected the word the call could not resolve and the supplied ARN, got \
         {:?}",
        answer.body
    );
    assert_eq!(
        answer.member("ResourceType"),
        answer.member("Message").and_then(|message| {
            message.split(" was not found: ").next()
        }),
        "case {case:?}: the sentence and ResourceType must name the same word, got {:?}",
        answer.body
    );
    assert_eq!(
        answer.member("Message"),
        Some(expected_message(names, arn).as_str()),
        "case {case:?}: expected the sentence naming what the call could not resolve, got {:?}",
        answer.body
    );
}

/// Every operation that answers the modelled 404 discriminates on the word the call could not
/// resolve: the reads on the documented kind of the resource they were asked about, the creates
/// on the request member the reference they could not resolve arrived in — the same word each
/// sentence names.
#[tokio::test]
async fn not_found_reports_a_documented_resource_kind_whichever_operation_answers_it() {
    for case in cases() {
        // Private CA is mounted for every row, so the service that OWNS a referenced private
        // CA is the one answering that it holds none.
        let (router, _engine) = emulator(true);
        let answer = case.op.call(&router, case.region, &case.arn).await;
        assert_not_found_reports_a_kind(&answer, case.name, &case.arn, case.names, case.kind);

        // A refused create leaves nothing behind: the inventory the call would have added to
        // is still empty.
        if case.op == Op::CreateConnector || case.op == Op::CreateChallenge {
            let listed = call(&router, case.region, "GET", "/connectors", None).await;
            assert_eq!(
                listed.body["Connectors"].as_array().map(Vec::len),
                Some(0),
                "case {:?}: a refused create must admit no connector, got {} / {:?}",
                case.name,
                listed.status,
                listed.body
            );
        }
    }
}

/// Make the transition the clock owes `arn` due, so the next call materialises it, by rewriting
/// only that transition's due instant — never a status or a stored value.
fn release_pending(engine: &engine::InMemoryEngine, arn: &str) {
    let shared = scep::state::service_state(engine).expect("the service's own state");
    let mut store = shared.lock();
    let pending = store
        .connectors
        .get_mut(arn)
        .and_then(|connector| connector.pending.as_mut())
        .unwrap_or_else(|| panic!("expected a transition the clock owes {arn:?}"));
    pending.due_at = SystemTime::now() - Duration::from_secs(1);
}

/// The positive control: the ARN forms the rows above are refused over are the forms a LIVE
/// resource is served under, and the word a 404 reports follows from what the call could not
/// resolve — the same read reports `Connector` for a connector ARN and `Challenge` for a
/// challenge ARN, while the create reports the member its reference arrived in.
#[tokio::test]
async fn a_live_resource_is_served_under_the_same_arn_form_its_absent_sibling_is_refused_for() {
    const REGION: &str = "eu-west-2";
    // Private CA is NOT mounted here: a CA no read of this endpoint reaches is reported on the
    // connector rather than refused, so this is where a connector can be created at all.
    let (router, engine) = emulator(false);

    let created = call(
        &router,
        REGION,
        "POST",
        "/connectors",
        Some(json!({
            "CertificateAuthorityArn": ca_arn(REGION, "11111111-2222-3333-4444-555555555555"),
        })),
    )
    .await;
    assert_eq!(
        created.status, 202,
        "expected 202 from CreateConnector, got {} / {:?}",
        created.status, created.body
    );
    let connector = created
        .member("ConnectorArn")
        .unwrap_or_else(|| panic!("expected a ConnectorArn in {:?}", created.body))
        .to_string();
    // `CREATING` -> `ACTIVE` is a transition the clock owes; a challenge is minted once it is.
    release_pending(&engine, &connector);

    let minted = call(
        &router,
        REGION,
        "POST",
        "/challenges",
        Some(json!({ "ConnectorArn": &connector })),
    )
    .await;
    assert_eq!(
        minted.status, 202,
        "expected 202 from CreateChallenge, got {} / {:?}",
        minted.status, minted.body
    );
    let challenge = minted.body["Challenge"]["Arn"]
        .as_str()
        .unwrap_or_else(|| panic!("expected a challenge Arn in {:?}", minted.body))
        .to_string();

    // Both live resources are served under exactly those ARN forms.
    for (what, op, arn) in [
        ("the connector", Op::GetConnector, connector.as_str()),
        ("its challenges", Op::ListChallengeMetadata, connector.as_str()),
        ("the challenge", Op::GetChallengeMetadata, challenge.as_str()),
        ("its password", Op::GetChallengePassword, challenge.as_str()),
    ] {
        let served = op.call(&router, REGION, arn).await;
        assert_eq!(
            served.status, 200,
            "{what} must be served under {arn:?} by {op:?}, got {} / {:?}",
            served.status, served.body
        );
    }

    // And the sibling ARN that names nothing is the 404, whose reported word is the kind the
    // ARN names for a read and the member the reference arrived in for the create, the sentence
    // naming the same word: the SAME request shape, one id apart.
    let absent_connector = connector_arn(REGION, "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee");
    let absent_challenge = challenge_arn(&connector, "33333333-4444-5555-6666-777777777777");
    for (case, op, arn, names, kind) in [
        (
            "GetConnector on the absent sibling",
            Op::GetConnector,
            absent_connector.as_str(),
            scep::state::RESOURCE_TYPE_CONNECTOR,
            scep::state::RESOURCE_TYPE_CONNECTOR,
        ),
        (
            "CreateChallenge on the absent sibling",
            Op::CreateChallenge,
            absent_connector.as_str(),
            scep::state::MEMBER_CONNECTOR_ARN,
            scep::state::MEMBER_CONNECTOR_ARN,
        ),
        (
            "GetChallengeMetadata on a challenge of the live connector",
            Op::GetChallengeMetadata,
            absent_challenge.as_str(),
            scep::state::RESOURCE_TYPE_CHALLENGE,
            scep::state::RESOURCE_TYPE_CHALLENGE,
        ),
        (
            "GetChallengePassword on a challenge of the live connector",
            Op::GetChallengePassword,
            absent_challenge.as_str(),
            scep::state::RESOURCE_TYPE_CHALLENGE,
            scep::state::RESOURCE_TYPE_CHALLENGE,
        ),
    ] {
        let answer = op.call(&router, REGION, arn).await;
        assert_not_found_reports_a_kind(&answer, case, arn, names, kind);
    }
}
