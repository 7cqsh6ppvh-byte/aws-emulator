// SPDX-License-Identifier: CC0-1.0

//! What a stack's progress does when two clients look at it AT THE SAME TIME while one of its
//! resources is still coming up.
//!
//! The rule under test: **a stack's progress is advanced by whoever asks about it, so two
//! overlapping looks drive the same resource's wait; a call one of them makes on the resource
//! that the owning service refuses as CONFLICTING — its answer while another call on that
//! resource is in flight — is not the resource's failure, so the stack still completes and the
//! resource is left in the state that service reports.**
//!
//! `AWS::Synthetics::Canary` is where that shows: the canary is created `CREATING`, the
//! provider holds the resource open until Amazon CloudWatch Synthetics reports it out of that
//! state, and a declaration carrying `StartCanaryAfterCreation` makes a `StartCanary` call once
//! it is `READY` — a call that service answers `ConflictException` ("A conflicting operation is
//! already in progress") for a canary another call is already starting
//! (`smithy_query(query="operation", operation="StartCanary")`). Two overlapping progress passes
//! therefore both see `READY` and both call it, and one of them is refused; a stack that failed
//! on that would be a stack that failed because its own client polled twice.
//!
//! Two crates have to agree for the rule to hold (CloudFormation deploys the template and makes
//! the calls; Synthetics holds the canary and decides the refusal), so the suite lives here.
//!
//! Nothing here is asserted about elapsed time: every wait is for a CONDITION — the canary out
//! of `CREATING`, the stack out of its `_IN_PROGRESS` statuses — looked at again until it holds
//! under a deadline generous enough that a loaded host cannot decide the outcome.
//!
//! The awsQuery form encoder and the XML readers are the test crate's own
//! ([`crate::query_wire`]), not another copy.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{form_encode, opt_element, path_encode};

/// How long a wait for a condition may run before the suite calls it a failure: a safety net
/// only, far above every clock-owed span involved.
const CONDITION_DEADLINE: Duration = Duration::from_secs(120);

/// How long to wait between two looks at a condition that is not satisfied yet.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// Amazon CloudWatch Synthetics' signing name, which is also its ARN namespace.
const SYNTHETICS: &str = "synthetics";

/// A runtime version Synthetics publishes, from its own `DescribeRuntimeVersions` catalogue: a
/// canary can only be created on one it publishes.
const RUNTIME_VERSION: &str = "syn-nodejs-puppeteer-9.0";

/// The `CanaryState` members this suite names, as that enum spells them
/// (`smithy_query(query="shape", shape="CanaryState")`).
const CANARY_READY: &str = "READY";
const CANARY_RUNNING: &str = "RUNNING";
const CANARY_STOPPED: &str = "STOPPED";

/// The emulator with the four services this suite exercises, mounted on ONE engine exactly as
/// `core/router/src/lib.rs` mounts them. Request authentication is off, as in every other suite
/// here; the in-process calls CloudFormation makes sign their own requests either way.
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_cloudformation_cloudformation::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_synthetics_synthetics::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
        engine,
    ));
    router
}

/// A SigV4 `Authorization` header whose credential scope names `service` in `region`, which is
/// what routes the request and what each handler reads its Region from.
fn authorization(service: &str, region: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{region}/{service}/aws4_request, \
         SignedHeaders=host, Signature=0000000000000000000000000000000000000000000000000000000000000000"
    )
}

/// Call one CloudFormation operation over its awsQuery wire, signed for `region`.
async fn cloudformation(
    router: &MultiServiceRouter,
    region: &str,
    action: &str,
    members: &[(String, String)],
) -> (u16, String) {
    let mut body = format!("Action={action}&Version=2010-05-15");
    for (key, value) in members {
        body.push('&');
        body.push_str(&form_encode(key));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("cloudformation.{region}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization("cloudformation", region))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (status, String::from_utf8_lossy(response.body()).to_string())
}

/// `DescribeStacks` for one stack, which is also the call that ADVANCES that stack's progress.
async fn describe_stack(
    router: &MultiServiceRouter,
    region: &str,
    stack_name: &str,
) -> (u16, String) {
    cloudformation(
        router,
        region,
        "DescribeStacks",
        &[("StackName".to_string(), stack_name.to_string())],
    )
    .await
}

/// Synthetics' own read of ONE canary (`GET /canary/{Name}`), as `(status, Canary)`.
async fn get_canary(router: &MultiServiceRouter, region: &str, name: &str) -> (u16, Value) {
    let request = http::Request::builder()
        .method("GET")
        .uri(format!("/canary/{}", path_encode(name)))
        .header("host", format!("{SYNTHETICS}.{region}.amazonaws.com"))
        .header("content-type", "application/json")
        .header("authorization", authorization(SYNTHETICS, region))
        .body(Bytes::new())
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, parsed.get("Canary").cloned().unwrap_or(Value::Null))
}

/// The lifecycle state Synthetics reports for the canary, or the empty text for one it does not
/// hold yet.
fn canary_state(canary: &Value) -> String {
    canary
        .get("Status")
        .and_then(|status| status.get("State"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// The template this suite deploys: the canary's artifact bucket, the role it runs as, and the
/// canary itself — named, so the suite addresses it in Synthetics without reading the stack,
/// and asked to START once it is up, which is the `StartCanary` call the provider makes.
fn template(canary_name: &str) -> String {
    json!({
        "Resources": {
            "Bucket": { "Type": "AWS::S3::Bucket" },
            "Role": {
                "Type": "AWS::IAM::Role",
                "Properties": {
                    "AssumeRolePolicyDocument": {
                        "Version": "2012-10-17",
                        "Statement": [{
                            "Action": "sts:AssumeRole",
                            "Effect": "Allow",
                            // The principal `CreateCanary`'s own `ExecutionRoleArn` documents.
                            "Principal": { "Service": "lambda.amazonaws.com" },
                        }],
                    },
                },
            },
            "Watcher": {
                "Type": "AWS::Synthetics::Canary",
                "Properties": {
                    "Name": canary_name,
                    "Code": {
                        "Handler": "pageLoadBlueprint.handler",
                        "Script": "exports.handler = async () => {};",
                    },
                    "ArtifactS3Location": { "Fn::Sub": "s3://${Bucket}" },
                    "ExecutionRoleArn": { "Fn::GetAtt": ["Role", "Arn"] },
                    "Schedule": { "Expression": "rate(0 minute)" },
                    "RuntimeVersion": RUNTIME_VERSION,
                    "StartCanaryAfterCreation": true,
                    "ProvisionedResourceCleanup": "AUTOMATIC",
                },
            },
        },
        "Outputs": { "CanaryName": { "Value": { "Ref": "Watcher" } } },
    })
    .to_string()
}

/// Deploy the stack, asserting the deployment was accepted.
async fn deployed(
    router: &MultiServiceRouter,
    region: &str,
    stack_name: &str,
    canary_name: &str,
) {
    let (status, body) = cloudformation(
        router,
        region,
        "CreateStack",
        &[
            ("StackName".to_string(), stack_name.to_string()),
            ("TemplateBody".to_string(), template(canary_name)),
            // A body that declares an `AWS::IAM::Role` is only deployed by a caller who
            // acknowledged it, which is what this capability is.
            (
                "Capabilities.member.1".to_string(),
                "CAPABILITY_IAM".to_string(),
            ),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {stack_name:?}: expected HTTP 200 from CreateStack, got {status} with body {body}"
    );
}

/// `lookers` clients asking about the stack AT ONCE, answered as each look answered.
///
/// Each look advances the stack's progress, so overlapping looks reach the same resource's open
/// wait together — and, while the canary sits at `READY`, each of them makes the `StartCanary`
/// call its declaration asks for, which is the collision this suite is about. Each look is its
/// own TASK, so the looks really run at the same time rather than one at a time inside one.
async fn looks_at_once(
    router: &Arc<MultiServiceRouter>,
    region: &str,
    stack_name: &str,
    lookers: usize,
) -> Vec<(u16, String)> {
    let mut looking = Vec::new();
    for _ in 0..lookers {
        let router = Arc::clone(router);
        let region = region.to_string();
        let stack_name = stack_name.to_string();
        looking.push(tokio::spawn(async move {
            describe_stack(&router, &region, &stack_name).await
        }));
    }
    let mut answered = Vec::new();
    for look in looking {
        answered.push(look.await.expect("a look that ran to its answer"));
    }
    answered
}

/// The stack's status once it is no longer `*_IN_PROGRESS`, with the answer it was read from —
/// looked at by `lookers` clients at once on every pass, from the deployment onwards, so the
/// overlap covers the whole of the canary's coming up rather than one guessed instant.
async fn settled_under_overlapping_looks(
    router: &Arc<MultiServiceRouter>,
    region: &str,
    stack_name: &str,
    lookers: usize,
) -> (String, String) {
    let deadline = Instant::now() + CONDITION_DEADLINE;
    loop {
        let answered = looks_at_once(router, region, stack_name, lookers).await;
        let mut reached = String::new();
        let mut body = String::new();
        for (index, (status, described)) in answered.into_iter().enumerate() {
            assert_eq!(
                status, 200,
                "DescribeStacks({stack_name}) look {index} must answer 200, got {status} with \
                 body {described}"
            );
            reached = opt_element(&described, "StackStatus").unwrap_or_default();
            body = described;
        }
        if !reached.ends_with("_IN_PROGRESS") || Instant::now() >= deadline {
            return (reached, body);
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Overlapping looks at a stack whose canary is waiting to be started do not fail it, over a
/// TABLE spanning what the rule generalises over: the Region deployed in and HOW MANY clients
/// look at once — one (the sequential case the rule must not change) and several, which is what
/// makes two progress passes reach the same resource's wait while the first one's call on it is
/// still in flight.
///
/// The looks run on a runtime with threads of its own, so "at once" is really at once: the
/// second pass is inside the canary's wait while the first is inside the call it made on the
/// canary.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn overlapping_looks_at_a_starting_canary_do_not_fail_its_stack() {
    // (case, region, how many DescribeStacks calls are made at once)
    let rows: &[(&str, &str, usize)] = &[
        ("one client looking", "us-west-2", 1),
        ("two clients looking at once", "ap-northeast-1", 2),
        ("four clients looking at once", "eu-central-1", 4),
    ];

    for (case, region, lookers) in rows {
        let router = Arc::new(build_router());
        let stack_name = format!("cfn-syn-race-{lookers}");
        let canary_name = format!("cfn-syn-race-canary-{lookers}");
        deployed(&router, region, &stack_name, &canary_name).await;

        let (stack_status, described) =
            settled_under_overlapping_looks(&router, region, &stack_name, *lookers).await;
        assert_eq!(
            stack_status, "CREATE_COMPLETE",
            "case {case:?}: expected the stack to reach CREATE_COMPLETE however many clients \
             looked at it at once, got {described}"
        );

        // And the canary really was started: Synthetics reports it RUNNING, or STOPPED once the
        // single run its schedule asks for has finished — never still waiting at READY.
        let (status, canary) = get_canary(&router, region, &canary_name).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected GetCanary({canary_name}) to answer 200 for a canary a \
             CREATE_COMPLETE stack created, got {status} with {canary}"
        );
        let state = canary_state(&canary);
        assert!(
            state == CANARY_RUNNING || state == CANARY_STOPPED,
            "case {case:?}: expected the canary to have been started \
             ({CANARY_RUNNING} or {CANARY_STOPPED}) rather than left at {CANARY_READY}, got \
             {state:?} in {canary}"
        );
    }
}

/// `StartCanary` for one canary, as a client of Synthetics makes it: the status alone, since a
/// start the service refuses as conflicting is one of the answers this suite is about.
async fn start_canary(router: &MultiServiceRouter, region: &str, name: &str) -> u16 {
    let request = http::Request::builder()
        .method("POST")
        .uri(format!("/canary/{}/start", path_encode(name)))
        .header("host", format!("{SYNTHETICS}.{region}.amazonaws.com"))
        .header("content-type", "application/json")
        .header("authorization", authorization(SYNTHETICS, region))
        .body(Bytes::new())
        .expect("a well-formed request");
    router.dispatch(request).await.status().as_u16()
}

/// A CLIENT of Synthetics calling `StartCanary` itself, while the stack that declared the canary
/// is still bringing it up, is answered by the SERVICE for the state the canary is in — and the
/// stack completes either way.
///
/// The same rule from the other side: a start of a canary another call is already acting on is
/// refused as a conflict, which is exactly the answer the deployment's own start can get, and
/// which is the canary's state rather than the stack's failure. The client's calls run in a task
/// of their own, so the call CloudFormation is making on the canary and the client's are really
/// made against one running deployment.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_client_starting_the_canary_itself_does_not_fail_the_stack() {
    let region = "us-east-1";
    let router = Arc::new(build_router());
    let stack_name = "cfn-syn-client-start";
    let canary_name = "cfn-syn-client-start-canary";
    deployed(&router, region, stack_name, canary_name).await;

    // The client's own starts, made at the same interval the looks are made at — until the
    // service refuses one for the state the canary is in, which is the answer under test, or
    // until the deployment has settled, so a run that never sees that answer ends with the
    // states it did see rather than waiting the deadline out.
    let settled = Arc::new(::std::sync::atomic::AtomicBool::new(false));
    let client = {
        let router = Arc::clone(&router);
        let settled = Arc::clone(&settled);
        let region = region.to_string();
        let canary_name = canary_name.to_string();
        tokio::spawn(async move {
            let deadline = Instant::now() + CONDITION_DEADLINE;
            let mut refused = 0_usize;
            while refused == 0
                && !settled.load(::std::sync::atomic::Ordering::Relaxed)
                && Instant::now() < deadline
            {
                match start_canary(&router, &region, &canary_name).await {
                    // The service refused the start for the state the canary is in: it is being
                    // created, or it is already running what another start started.
                    409 => refused += 1,
                    // Taken: this client started the canary before the deployment did.
                    200 => {}
                    // The canary is not in Synthetics yet: the deployment's walk has not reached
                    // it, so there is nothing to start.
                    404 => {}
                    other => panic!(
                        "StartCanary({canary_name}) answered {other}, which is neither the start \
                         being taken nor the conflict this suite is about"
                    ),
                }
                tokio::time::sleep(POLL_INTERVAL).await;
            }
            refused
        })
    };

    let (stack_status, described) =
        settled_under_overlapping_looks(&router, region, stack_name, 2).await;
    settled.store(true, ::std::sync::atomic::Ordering::Relaxed);
    let refused = client.await.expect("the client's starts ran to their end");

    assert_eq!(
        stack_status, "CREATE_COMPLETE",
        "expected the stack to reach CREATE_COMPLETE while a client was starting its canary \
         itself, got {described}"
    );
    assert!(
        refused > 0,
        "expected Synthetics to refuse a client's start of a canary it is already creating or \
         running, which is the answer the deployment's own start can get, got {refused}"
    );

    let (status, canary) = get_canary(&router, region, canary_name).await;
    assert_eq!(
        status, 200,
        "expected GetCanary({canary_name}) to answer 200 for a canary a CREATE_COMPLETE stack \
         created, got {status} with {canary}"
    );
    let state = canary_state(&canary);
    assert!(
        state == CANARY_RUNNING || state == CANARY_STOPPED,
        "expected the canary to have been started ({CANARY_RUNNING} or {CANARY_STOPPED}) rather \
         than left at {CANARY_READY}, got {state:?} in {canary}"
    );
}
