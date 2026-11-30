// SPDX-License-Identifier: CC0-1.0

//! What an `AWS_IAM`-authorized REST method answers the SAME request asked AGAIN, and what it
//! answers once the documents behind that request have changed.
//!
//! The RULE the rows assert, one level above any recorded case:
//!
//! > The `execute-api:Invoke` decision taken for a deployed `AWS_IAM` method is a function of
//! > the documents in force at that request and of the method ARN the request names, and of
//! > nothing an earlier request left behind: asking one identical request again is answered
//! > identically — the same status, the same `x-amzn-ErrorType` class and the same body — so a
//! > refusal stays a refusal and an admitted invoke is served its integration's own answer
//! > again, and the decision follows the documents LIVE, so a grant written after a refusal
//! > admits the very next request by the same credential and deleting that grant refuses the
//! > one after it.
//!
//! Both halves are what a client that drives such a method depends on. A client that probes a
//! least-privilege caller until it has seen the SAME refusal twice, and then re-probes the
//! repaired caller until it is served, only terminates if neither answer wanders: an invoke
//! must neither cache its verdict nor consume anything that would change the next one, and the
//! repair must take effect on the next request rather than on some later one.
//!
//! The rows span what the rule generalises over: WHICH document the signing session holds (none
//! at all, a grant on another verb of the same stage, a grant naming this same stage, verb and
//! path under ANOTHER api id, a grant on this method's own ARN), HOW the client spelled the
//! request target (plain, a doubled slash after the stage, a doubled slash inside the path —
//! all three selecting and being judged about one method ARN), and, for the second test, WHICH
//! document is in force at each probe (none, the grant, the grant deleted again).
//!
//! Four services and one engine, so this is a router suite: `iam` holds the role and the one
//! document each session carries, `cognito-identity` and `sts` mint and register the session
//! the invoke is signed as (and `sts:GetCallerIdentity` answers the principal a refusal must
//! blame), and the gate that reads them is API Gateway's own `execute-api` data plane. The
//! harness, and the readers of a method ARN and of the refusal sentence, are the sibling
//! suites' own ([`crate::apigateway_iam_authorized_invoke`] pins WHICH document decides,
//! [`crate::apigateway_invoke_grant_arn_matching`] how a grant's `Resource` pattern is matched
//! and [`crate::apigateway_invoke_denial_names_the_requests_verb`] which ARN the decision names)
//! so none of them can drift on how a session is vended, an api stood up or a refusal worded.
//! What only this table reaches is the REPETITION of one request and the rewriting of the
//! document under a credential already minted.
//!
//! What this suite deliberately does not drive, because a neighbour already does: WHICH
//! credentials authenticate at all, and WHICH grant shapes a `Resource` pattern covers. The
//! first two tests run on an emulator whose request authentication is off, so what they vary is
//! the DOCUMENT and the target and nothing else; the third asks the repeat question again on an
//! emulator that VERIFIES signatures, with the request RE-SIGNED for every ask by the credential
//! STS minted for an assumed-role session — the shape the recorded client probes in — so a
//! verifier that cached or consumed anything per credential is excluded too. It drives that wire
//! through [`crate::apigateway_session_signed_stage_target`]'s own session minting and signer,
//! which is where that half of the rule is pinned.
//!
//! Assembling the router costs stack, so it runs on an explicitly sized thread for the same
//! reason the sibling suites do.

use std::sync::Arc;

use aws_emulator_router::{build_router, InMemoryEngine};
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::apigateway_iam_authorized_invoke::{
    as_str, control_plane, credential_scope, dispatch, iam, policy_document, vended_role_name,
    vended_session, Answer, BOOT_STACK_SIZE, INLINE_POLICY_NAME, INVOKE_ACTION, REGION,
};
use crate::apigateway_invoke_denial_names_the_requests_verb::{
    caller_arn, implicit_deny_sentence, method_arn, mock_method, reported_resource,
    resource_under, COLLECTION, ITEM_TEMPLATE, SERVED_BODY, STAGE,
};
use crate::apigateway_session_signed_stage_target::{
    allow, dispatch as dispatch_signed, session, signed_request,
};

/// The value the method's path parameter is bound to by every target below.
const ITEM: &str = "dua-analytics-001";

/// The id of ANOTHER api, which the decoy grant names this same stage, verb and path under: an
/// api id is part of the resource a statement covers, so a grant naming another one covers
/// nothing of this api.
const DECOY_API: &str = "otherapi00";

/// The exception class an `execute-api` authorization refusal names in its error-type header.
const ACCESS_DENIED: &str = "AccessDeniedException";

/// How many times one identical request is asked in a row. Three, which is one more than the
/// two consecutive matching answers a client needs to call a verdict durable.
const REPEATS: usize = 3;

/// What the gate owes one probe.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Owed {
    /// The document in force covers the method ARN the request named: the `MOCK` integration
    /// answered it.
    Served,
    /// It does not: `403`, `AccessDeniedException`, and the IAM authorization sentence about
    /// that same ARN.
    NotAuthorized,
}

/// One repeated request: which session signs it, the target the client wrote, and what the gate
/// owes every one of its repeats.
struct Row {
    case: String,
    /// The index into the sessions vended in the test body.
    session: usize,
    /// What the client wrote after the stage segment, verbatim.
    within_stage: String,
    owed: Owed,
}

/// What to do to the signing role's documents before a phase's probes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Change {
    /// Leave the documents as they stand.
    Nothing,
    /// Write the inline grant covering this method's own ARN.
    Grant,
    /// Delete that inline grant again.
    Revoke,
}

/// One phase of the live-documents test: what it changes first, and what the gate owes the
/// probes that follow.
struct Phase {
    case: &'static str,
    change: Change,
    owed: Owed,
}

/// Stand up one api: a path parameter under a literal collection carrying one `AWS_IAM` `GET`
/// behind a `MOCK` integration, deployed to [`STAGE`]. Answers the api id.
///
/// The method is put on `GET` itself, which is what makes this estate the one a client deploys
/// and not the sibling suite's: that one puts the `ANY` catch-all on the same resource, because
/// what it varies is the verb the request carries. The pieces each call is made of — the
/// resource, the `AWS_IAM` method behind its `MOCK` integration — are that suite's own readers,
/// so the two cannot drift on how either is written.
async fn deployed(router: &MultiServiceRouter, name: &str) -> String {
    let api = control_plane(
        router,
        "CreateRestApi",
        "POST",
        "/restapis",
        Some(json!({ "name": name })),
        201,
    )
    .await;
    let api_id = as_str("CreateRestApi", &api, "id");
    let root = as_str("CreateRestApi", &api, "rootResourceId");

    let collection = resource_under(router, &api_id, &root, COLLECTION).await;
    let item = resource_under(router, &api_id, &collection, ITEM_TEMPLATE).await;
    mock_method(router, &api_id, &item, "GET").await;

    control_plane(
        router,
        "CreateDeployment",
        "POST",
        &format!("/restapis/{api_id}/deployments"),
        Some(json!({ "stageName": STAGE })),
        201,
    )
    .await;
    api_id
}

/// One `GET` of the deployed stage, signed as the session `access_key_id` was minted for, over
/// the target the client wrote.
async fn invoke(
    router: &MultiServiceRouter,
    invoke_host: &str,
    access_key_id: &str,
    within_stage: &str,
) -> Answer {
    let authorization = credential_scope(access_key_id, "execute-api");
    dispatch(
        router,
        invoke_host,
        "GET",
        &format!("/{STAGE}{within_stage}"),
        &[("authorization", authorization.as_str())],
        Vec::new(),
    )
    .await
}

/// The three spellings of one target: all of them select the same method and are judged about
/// the same method ARN, so what they change is only the text on the wire.
fn spellings() -> Vec<(&'static str, String)> {
    vec![
        ("written plainly", format!("/{COLLECTION}/{ITEM}")),
        (
            "with a doubled slash after the stage",
            format!("//{COLLECTION}/{ITEM}"),
        ),
        (
            "with a doubled slash inside the path",
            format!("/{COLLECTION}//{ITEM}"),
        ),
    ]
}

/// The rows: the sessions are indexed as they are vended in the test body — `0` carries no
/// document at all, `1` a grant on another verb of this stage, `2` a grant naming this stage,
/// verb and path under another api id, and `3` a grant on this method's own ARN.
fn rows() -> Vec<Row> {
    let mut rows: Vec<Row> = Vec::new();
    for (session, holding, owed) in [
        (0usize, "no document at all", Owed::NotAuthorized),
        (1, "a grant on another verb", Owed::NotAuthorized),
        (2, "a grant under another api id", Owed::NotAuthorized),
        (3, "a grant on this method", Owed::Served),
    ] {
        for (spelling, within_stage) in spellings() {
            rows.push(Row {
                case: format!("a session holding {holding}, the target {spelling}"),
                session,
                within_stage,
                owed,
            });
        }
    }
    rows
}

/// What every probe of one case must observe, asserted the one way for both tests.
fn assert_owed(case: &str, answer: &Answer, owed: Owed, principal: &str, reported: &str) {
    match owed {
        Owed::Served => {
            assert_eq!(
                answer.status,
                200,
                "case {case:?}: the document in force covers the method ARN the request named, \
                 so the integration owes it a 200, got {}",
                answer.summary()
            );
            assert_eq!(
                answer.json(),
                serde_json::from_str::<Value>(SERVED_BODY)
                    .expect("SERVED_BODY is the integration's JSON body"),
                "case {case:?}: expected the integration's own body, got {}",
                answer.summary()
            );
        }
        Owed::NotAuthorized => {
            assert_eq!(
                (answer.status, answer.error_type.as_deref()),
                (403, Some(ACCESS_DENIED)),
                "case {case:?}: no document in force covers the method ARN the request named, so \
                 a 403 {ACCESS_DENIED} is owed, got {} {:?}",
                answer.summary(),
                answer.error_type
            );
            let message = answer.message();
            assert_eq!(
                message,
                implicit_deny_sentence(principal, reported),
                "case {case:?}: expected the IAM authorization sentence about the method ARN the \
                 request named, got {message:?}"
            );
            assert!(
                !answer.text.contains(SERVED_BODY),
                "case {case:?}: a refused request must never reach the integration, got {}",
                answer.summary()
            );
        }
    }
}

/// RULE: one identical request asked again is answered identically — an `AWS_IAM` invoke
/// neither caches its verdict nor consumes anything that would decide the next one differently —
/// whichever document the signing session holds and however the client spelled the target.
#[test]
fn an_iam_invoke_decision_is_identical_for_every_repeat_of_one_request() {
    std::thread::Builder::new()
        .name("apigateway-iam-invoke-decision-repeats".to_string())
        .stack_size(BOOT_STACK_SIZE)
        .spawn(|| {
            let runtime = tokio::runtime::Builder::new_current_thread()
                // The IO and TIME drivers a service's background work needs, as the sibling
                // suites of this target build theirs.
                .enable_all()
                .build()
                .expect("build a current-thread runtime");
            runtime.block_on(async {
                let engine: Arc<InMemoryEngine> = Arc::new(InMemoryEngine::new());
                let mut router = build_router(engine);
                // Signature verification belongs to the emulator, not to this check.
                router.set_request_authentication(false);

                let api_id = deployed(&router, "iam-invoke-decision-repeats").await;
                let item = format!("{COLLECTION}/{ITEM}");
                let documents: [(&str, Option<String>); 4] = [
                    ("repeat-no-grant", None),
                    (
                        "repeat-other-verb",
                        Some(policy_document(
                            "Allow",
                            INVOKE_ACTION,
                            &method_arn(&api_id, "POST", &item),
                        )),
                    ),
                    (
                        "repeat-another-api",
                        Some(policy_document(
                            "Allow",
                            INVOKE_ACTION,
                            &method_arn(DECOY_API, "GET", &item),
                        )),
                    ),
                    (
                        "repeat-this-method",
                        Some(policy_document(
                            "Allow",
                            INVOKE_ACTION,
                            &method_arn(&api_id, "GET", &item),
                        )),
                    ),
                ];
                let mut sessions: Vec<(String, String)> = Vec::new();
                for (name, document) in documents {
                    let key_id = vended_session(&router, name, document).await;
                    let principal = caller_arn(&router, &key_id).await;
                    sessions.push((key_id, principal));
                }

                let invoke_host = format!("{api_id}.execute-api.{REGION}.amazonaws.com");
                let reported = reported_resource(&api_id, "GET", &item);
                for row in rows() {
                    let case = &row.case;
                    let (key_id, principal) = &sessions[row.session];
                    let mut first: Option<(u16, Option<String>, String)> = None;
                    for repeat in 1..=REPEATS {
                        let answer =
                            invoke(&router, &invoke_host, key_id, &row.within_stage).await;
                        let case = format!("{case}, asked {repeat} of {REPEATS} times");
                        assert_owed(&case, &answer, row.owed, principal, &reported);
                        let observed = (
                            answer.status,
                            answer.error_type.clone(),
                            answer.text.clone(),
                        );
                        match &first {
                            None => first = Some(observed),
                            Some(expected) => assert_eq!(
                                &observed, expected,
                                "case {case:?}: expected the answer the first ask got, \
                                 {expected:?}, got {observed:?}"
                            ),
                        }
                    }
                }
            });
        })
        .expect("spawn the sized thread")
        .join()
        .expect("the suite thread must not panic");
}

/// The phases the live-documents test walks, in order: the credential is minted once, and only
/// the documents under it change.
fn phases() -> Vec<Phase> {
    vec![
        Phase {
            case: "before any grant is written",
            change: Change::Nothing,
            owed: Owed::NotAuthorized,
        },
        Phase {
            case: "once the grant has been written",
            change: Change::Grant,
            owed: Owed::Served,
        },
        Phase {
            case: "once that grant has been deleted again",
            change: Change::Revoke,
            owed: Owed::NotAuthorized,
        },
        Phase {
            case: "once it has been written a second time",
            change: Change::Grant,
            owed: Owed::Served,
        },
    ]
}

/// RULE: the decision follows the documents in force at the request — a grant written after a
/// refusal admits the very next request by the SAME credential, and deleting it refuses the one
/// after that — and a role created only after the refusal is served on its first request.
#[test]
fn an_iam_invoke_decision_follows_the_documents_in_force_at_each_request() {
    std::thread::Builder::new()
        .name("apigateway-iam-invoke-decision-live".to_string())
        .stack_size(BOOT_STACK_SIZE)
        .spawn(|| {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("build a current-thread runtime");
            runtime.block_on(async {
                let engine: Arc<InMemoryEngine> = Arc::new(InMemoryEngine::new());
                let mut router = build_router(engine);
                router.set_request_authentication(false);

                let api_id = deployed(&router, "iam-invoke-decision-live").await;
                let item = format!("{COLLECTION}/{ITEM}");
                let grant = policy_document(
                    "Allow",
                    INVOKE_ACTION,
                    &method_arn(&api_id, "GET", &item),
                );

                // One session, minted BEFORE any grant exists: what changes between the phases
                // below is only the document the role it speaks for holds.
                let probed = "live-documents";
                let key_id = vended_session(&router, probed, None).await;
                let principal = caller_arn(&router, &key_id).await;
                let role = vended_role_name(probed);

                let invoke_host = format!("{api_id}.execute-api.{REGION}.amazonaws.com");
                let reported = reported_resource(&api_id, "GET", &item);
                let within_stage = format!("//{COLLECTION}/{ITEM}");
                for phase in phases() {
                    match phase.change {
                        Change::Nothing => {}
                        Change::Grant => {
                            iam(
                                &router,
                                "PutRolePolicy",
                                &[
                                    ("RoleName", &role),
                                    ("PolicyName", INLINE_POLICY_NAME),
                                    ("PolicyDocument", &grant),
                                ],
                            )
                            .await;
                        }
                        Change::Revoke => {
                            iam(
                                &router,
                                "DeleteRolePolicy",
                                &[("RoleName", &role), ("PolicyName", INLINE_POLICY_NAME)],
                            )
                            .await;
                        }
                    }
                    // Twice, because what a client reads off two consecutive answers is that the
                    // document now in force is what decides both.
                    for repeat in 1..=2 {
                        let answer = invoke(&router, &invoke_host, &key_id, &within_stage).await;
                        let case = format!("{}, asked {repeat} of 2 times", phase.case);
                        assert_owed(&case, &answer, phase.owed, &principal, &reported);
                    }
                }

                // The repair a client derives from live state is a role of its own: created after
                // the refusals above, holding nothing but this method's grant, and served the
                // integration on its FIRST request through the same target.
                let repaired = vended_session(&router, "live-documents-repair", Some(grant)).await;
                let repaired_principal = caller_arn(&router, &repaired).await;
                let answer = invoke(&router, &invoke_host, &repaired, &within_stage).await;
                assert_owed(
                    "a role created after the refusal, holding this method's grant",
                    &answer,
                    Owed::Served,
                    &repaired_principal,
                    &reported,
                );
            });
        })
        .expect("spawn the sized thread")
        .join()
        .expect("the suite thread must not panic");
}

/// RULE: the repeat half of (b) holds where the signature is VERIFIED too — the credential STS
/// minted for an assumed-role session, the request re-signed for every ask over the target the
/// client wrote, which is the shape a client probing for a durable verdict sends: nothing of the
/// authentication is consumed or cached per credential either, so every ask is answered
/// identically.
#[test]
fn a_re_signed_repeat_of_one_invoke_is_answered_identically_where_signatures_are_verified() {
    std::thread::Builder::new()
        .name("apigateway-iam-invoke-decision-signed-repeats".to_string())
        .stack_size(BOOT_STACK_SIZE)
        .spawn(|| {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("build a current-thread runtime");
            runtime.block_on(async {
                let engine: Arc<InMemoryEngine> = Arc::new(InMemoryEngine::new());
                let mut router = build_router(engine);

                // SETUP, with authentication still off so the estate and the sessions need no
                // real signature: what is under test is the repeat of the INVOKE.
                router.set_request_authentication(false);
                let api_id = deployed(&router, "iam-invoke-decision-signed").await;
                let item = format!("{COLLECTION}/{ITEM}");
                let granted = session(
                    &router,
                    "xsvc-signed-repeat-get",
                    Some(&allow(&method_arn(&api_id, "GET", &item))),
                )
                .await;
                let refused = session(
                    &router,
                    "xsvc-signed-repeat-post",
                    Some(&allow(&method_arn(&api_id, "POST", &item))),
                )
                .await;
                // The principal each session speaks for, read back from the registry that minted
                // it rather than composed here — and read while a setup call still needs no
                // signature.
                let granted_principal = caller_arn(&router, &granted.key_id).await;
                let refused_principal = caller_arn(&router, &refused.key_id).await;

                router.set_request_authentication(true);
                let host = format!("{api_id}.execute-api.{REGION}.amazonaws.com");
                // The spelling the recorded client sends: an empty segment after the stage, which
                // every SDK signer removes before signing while the wire carries it as written.
                let target = format!("/{STAGE}//{COLLECTION}/{ITEM}");
                let reported = reported_resource(&api_id, "GET", &item);
                for (case, signer, principal, owed) in [
                    (
                        "a verified session granted another verb only, re-signed per ask",
                        &refused,
                        &refused_principal,
                        Owed::NotAuthorized,
                    ),
                    (
                        "a verified session granted this method, re-signed per ask",
                        &granted,
                        &granted_principal,
                        Owed::Served,
                    ),
                ] {
                    let mut first: Option<(u16, Option<String>, String)> = None;
                    for ask in 1..=REPEATS {
                        // Signed again for this ask, so each one carries its own signature over
                        // the same request rather than replaying one.
                        let answered =
                            dispatch_signed(&router, signed_request(signer, &host, &target)).await;
                        let answer = Answer {
                            status: answered.status,
                            text: answered.text,
                            error_type: answered.error_type,
                        };
                        let case = format!("{case}, asked {ask} of {REPEATS} times");
                        assert_owed(&case, &answer, owed, principal, &reported);
                        let observed = (
                            answer.status,
                            answer.error_type.clone(),
                            answer.text.clone(),
                        );
                        match &first {
                            None => first = Some(observed),
                            Some(expected) => assert_eq!(
                                &observed, expected,
                                "case {case:?}: expected the answer the first ask got, \
                                 {expected:?}, got {observed:?}"
                            ),
                        }
                    }
                }
            });
        })
        .expect("spawn the sized thread")
        .join()
        .expect("the suite thread must not panic");
}
