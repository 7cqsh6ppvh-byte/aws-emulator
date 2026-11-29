// SPDX-License-Identifier: CC0-1.0

//! What `DescribeLoadBalancers` NAMES when the load balancer a stack deployed is gone with it,
//! end to end over the wire.
//!
//! RULE: **a `DescribeLoadBalancers` call that SELECTS load balancers by `LoadBalancerArns` and
//! resolves none of them is refused with one collection-level sentence that carries no value of
//! the request** — the same text however the load balancer came to be missing (never created, or
//! taken away with the stack that declared it), however many ARNs the selection carries, whichever
//! load-balancer family they name, and whether some of the others resolved. The refusal itself is
//! that read's modelled `LoadBalancerNotFoundException`, "the specified load balancer does not
//! exist", carried on the awsQuery wire as `LoadBalancerNotFound` under HTTP 400
//! (`smithy_query(query="operation",operation="DescribeLoadBalancers")` on the ELBv2 model). Only
//! the OTHER selector of that read, `Names`, quotes the identifiers it could not resolve, so the
//! last test here is the counter-row that keeps the two apart.
//!
//! Why the sentence may not be built from the request: a client verifying a teardown matches the
//! refusal text of the service that owns the resource, so a message interpolating the ARN it was
//! asked about matches nothing even though the resource really is gone.
//!
//! Only this test crate can assert it the way a client meets it: CloudFormation deploys the
//! declaration, API Gateway mints the VPC link that runs over the load balancer, and Elastic Load
//! Balancing owns the load balancer itself — three service crates, which exist together only where
//! one engine carries all of them, as `core/router/src/lib.rs` mounts them. Every identifier below
//! is read back out of the service that minted it; the only values written by hand are ARNs of load
//! balancers NOBODY created, in the form Elastic Load Balancing itself writes.
//!
//! The rows differ along what the rule generalises over: HOW the load balancer came to be missing,
//! HOW MANY ARNs the selection carries (one, two, and the twenty one call may ask about), WHICH
//! family each names (`app`, `net`, `gwy` — the type codes an ELBv2 load-balancer ARN carries),
//! whether the same ARN is repeated, and whether an ARN that DOES resolve sits beside one that does
//! not.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{element, elements, form_encode, opt_element, outputs_of};

/// The Region every request below is signed for, and so the Region the stack, the link and the
/// load balancers belong to.
const REGION: &str = "us-west-2";

/// The API versions the awsQuery requests below carry: CloudFormation's own, and the one only the
/// ELBv2 model declares, which is what the shared `elasticloadbalancing` endpoint serves that model
/// for.
const CFN_VERSION: &str = "2010-05-15";
const ELBV2_VERSION: &str = "2015-12-01";

/// The stack this suite deploys and then deletes, and the names it declares its two resources
/// under. The load balancer's name is DECLARED rather than left to CloudFormation, so the counter-row
/// that selects by `Names` names a value this suite knows without reading it back.
const STACK: &str = "elbv2-teardown-lookup";
const NLB_LOGICAL_ID: &str = "Nlb";
const LINK_LOGICAL_ID: &str = "Link";
const NLB_NAME: &str = "teardown-nlb";
const LINK_NAME: &str = "teardown-vpc-link";

/// The output keys the stack publishes its two identifiers under.
const NLB_ARN_OUTPUT: &str = "NlbArn";
const LINK_ID_OUTPUT: &str = "LinkId";

/// The subnet the declared network load balancer is placed in. Where it sits is not what these rows
/// are about: whether it EXISTS is.
const SUBNET: &str = "subnet-0123456789abcdef0";

/// The stack statuses the legs below wait for, and the suffix one still running carries.
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";
const DELETE_COMPLETE: &str = "DELETE_COMPLETE";
const IN_PROGRESS_SUFFIX: &str = "_IN_PROGRESS";

/// The status and description API Gateway settles a link whose targets it resolved with — the leg
/// that shows the load balancer really was behind a VPC link before the teardown.
const AVAILABLE: &str = "AVAILABLE";
const READY_TO_ROUTE: &str = "VPC link is ready to route traffic";

/// The HTTP status and the `awsQueryError` code a read that resolves no load balancer is refused
/// under.
const REFUSED_STATUS: u16 = 400;
const LOAD_BALANCER_NOT_FOUND: &str = "LoadBalancerNotFound";

/// The sentence a selection by `LoadBalancerArns` is refused with, whatever it selected.
///
/// Spelled out here rather than imported from the service crate, because it is the text a client's
/// teardown check matches: a wrong constant in the handler must not be able to make this suite
/// pass.
const SELECTION_NOT_FOUND: &str = "One or more load balancers not found";

/// The sentence the OTHER selector is refused with: the same plural noun, carrying the names that
/// did not resolve as the list the request sent them as.
fn names_not_found(names: &[&str]) -> String {
    format!("Load balancers '[{}]' not found", names.join(", "))
}

/// How many load balancers one `DescribeLoadBalancers` call may ask about, from
/// `LoadBalancerArns`' own documentation: "You can specify up to 20 load balancers in a single
/// call". The widest selection a row can carry, which is why one row carries exactly that many.
const LOAD_BALANCERS_PER_CALL: usize = 20;

/// How long a wait for something the clock owes runs before the case fails, and how often it looks
/// again. Generous: a stack's deployment makes further requests of this emulator, each with the
/// span the clock owes it, and nothing here is waited OUT — every wait looks again until the
/// condition holds.
const BUDGET: Duration = Duration::from_secs(120);
const LOOK: Duration = Duration::from_millis(25);

/// The emulator with the services this suite needs, mounted on ONE engine exactly as
/// `core/router/src/lib.rs` mounts them: CloudFormation, which deploys and deletes the stack; API
/// Gateway's control plane, which mints the VPC link; and both Elastic Load Balancing models — the
/// Classic one, which owns the `elasticloadbalancing` signing name the two APIs share, and the v2
/// one, which owns the load balancers.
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
        service_com_amazonaws_elasticloadbalancing_elasticloadbalancing_v7::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(
        service_com_amazonaws_elasticloadbalancingv2_elasticloadbalancing_v10::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(
        service_com_amazonaws_apigateway_backplanecontrolservice::EmulatedService::new(engine),
    );
    router
}

/// A SigV4 `Authorization` header whose credential scope names `signing_name`, which is what routes
/// the request; the signature is never checked, since this router runs with request authentication
/// off.
fn authorization(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}/aws4_request, \
         SignedHeaders=host, Signature=0000"
    )
}

/// Call one awsQuery action at `host`, signed for `signing_name`, and answer its status and body.
async fn query(
    router: &MultiServiceRouter,
    signing_name: &str,
    version: &str,
    action: &str,
    members: &[(String, String)],
) -> (u16, String) {
    let mut body = format!("Action={action}&Version={version}");
    for (name, value) in members {
        body.push('&');
        body.push_str(&form_encode(name));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let host = format!("{signing_name}.{REGION}.amazonaws.com");
    let request = http::Request::builder()
        .method("POST")
        .uri(format!("https://{host}/"))
        .header("host", &host)
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization(signing_name))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (status, String::from_utf8_lossy(response.body()).to_string())
}

/// Call one CloudFormation operation over its awsQuery wire.
async fn cloudformation(
    router: &MultiServiceRouter,
    action: &str,
    members: &[(&str, &str)],
) -> (u16, String) {
    let owned: Vec<(String, String)> = members
        .iter()
        .map(|(name, value)| ((*name).to_string(), (*value).to_string()))
        .collect();
    query(router, "cloudformation", CFN_VERSION, action, &owned).await
}

/// Call one Elastic Load Balancing action at the endpoint the two models SHARE, with the ELBv2 API
/// version in the envelope — exactly how an ELBv2 SDK client addresses it.
async fn elbv2(
    router: &MultiServiceRouter,
    action: &str,
    members: &[(String, String)],
) -> (u16, String) {
    query(
        router,
        "elasticloadbalancing",
        ELBV2_VERSION,
        action,
        members,
    )
    .await
}

/// One Elastic Load Balancing action that must be served, answered with its XML body.
async fn elbv2_ok(
    router: &MultiServiceRouter,
    case: &str,
    action: &str,
    members: &[(&str, &str)],
) -> String {
    let owned: Vec<(String, String)> = members
        .iter()
        .map(|(name, value)| ((*name).to_string(), (*value).to_string()))
        .collect();
    let (status, body) = elbv2(router, action, &owned).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected Elastic Load Balancing {action} to be served, got {status} with \
         {body}"
    );
    body
}

/// Call one API Gateway control-plane operation over its restJson1 wire.
async fn apigateway(router: &MultiServiceRouter, method: &str, path: &str) -> (u16, Value) {
    let host = format!("apigateway.{REGION}.amazonaws.com");
    let request = http::Request::builder()
        .method(method)
        .uri(format!("https://{host}{path}"))
        .header("host", &host)
        .header("content-type", "application/json")
        .header("authorization", authorization("apigateway"))
        .body(Bytes::new())
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let answered: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, answered)
}

/// The template this suite deploys: a network load balancer, and the `AWS::ApiGateway::VpcLink`
/// that runs over it, with both identifiers published as outputs — the estate a client tears down
/// and then checks.
fn template() -> String {
    json!({
        "Resources": {
            NLB_LOGICAL_ID: {
                "Type": "AWS::ElasticLoadBalancingV2::LoadBalancer",
                "Properties": {
                    "Name": NLB_NAME,
                    "Type": "network",
                    "Scheme": "internal",
                    "Subnets": [SUBNET],
                },
            },
            LINK_LOGICAL_ID: {
                "Type": "AWS::ApiGateway::VpcLink",
                "Properties": {
                    "Name": LINK_NAME,
                    "TargetArns": [{ "Ref": NLB_LOGICAL_ID }],
                },
            },
        },
        "Outputs": {
            NLB_ARN_OUTPUT: { "Value": { "Ref": NLB_LOGICAL_ID } },
            LINK_ID_OUTPUT: { "Value": { "Ref": LINK_LOGICAL_ID } },
        },
    })
    .to_string()
}

/// Create the stack and look again until it reports a status that is no longer in progress,
/// answering that status and the whole answer.
async fn deployed(router: &MultiServiceRouter, case: &str) -> (String, String) {
    let (status, body) = cloudformation(
        router,
        "CreateStack",
        &[("StackName", STACK), ("TemplateBody", &template())],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from CreateStack({STACK}), got {status} with {body}"
    );
    let deadline = Instant::now() + BUDGET;
    loop {
        let (status, described) =
            cloudformation(router, "DescribeStacks", &[("StackName", STACK)]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from DescribeStacks({STACK}), got {status} with \
             {described}"
        );
        let reported = opt_element(&described, "StackStatus").unwrap_or_default();
        if !reported.ends_with(IN_PROGRESS_SUFFIX) {
            return (reported, described);
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the deployment of {STACK} to settle, last status \
             {reported:?}"
        );
        tokio::time::sleep(LOOK).await;
    }
}

/// Delete the stack and look again until it is GONE: CloudFormation reports it `DELETE_COMPLETE`,
/// or no longer resolves the name at all — a deleted stack is readable by name only for as long as
/// that service keeps it, so either answer means the delete is done.
async fn torn_down(router: &MultiServiceRouter, case: &str) {
    let (status, body) = cloudformation(router, "DeleteStack", &[("StackName", STACK)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from DeleteStack({STACK}), got {status} with {body}"
    );
    let deadline = Instant::now() + BUDGET;
    loop {
        let (status, described) =
            cloudformation(router, "DescribeStacks", &[("StackName", STACK)]).await;
        let gone = status != 200
            || opt_element(&described, "StackStatus").as_deref() == Some(DELETE_COMPLETE);
        if gone {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the delete of {STACK} to finish, last seen {described}"
        );
        tokio::time::sleep(LOOK).await;
    }
}

/// `DescribeLoadBalancers` with the `(member, value)` selectors `selectors` names.
async fn describe(
    router: &MultiServiceRouter,
    selectors: &[(String, String)],
) -> (u16, String) {
    elbv2(router, "DescribeLoadBalancers", selectors).await
}

/// The `LoadBalancerArns.member.N` selectors naming `arns`, in the order given.
fn by_arn(arns: &[String]) -> Vec<(String, String)> {
    arns.iter()
        .enumerate()
        .map(|(index, arn)| (format!("LoadBalancerArns.member.{}", index + 1), arn.clone()))
        .collect()
}

/// The `Names.member.N` selectors naming `names`, in the order given.
fn by_name(names: &[&str]) -> Vec<(String, String)> {
    names
        .iter()
        .enumerate()
        .map(|(index, name)| (format!("Names.member.{}", index + 1), (*name).to_string()))
        .collect()
}

/// A well-formed ARN of a load balancer of `family` that NOBODY created: the form Elastic Load
/// Balancing writes (`loadbalancer/<type code>/<name>/<16 hex id>`) over this emulator's own
/// account and the Region the request addresses, so the only thing missing is the resource it
/// names.
fn absent_arn(family: &str, name: &str) -> String {
    format!(
        "arn:aws:elasticloadbalancing:{REGION}:{}:loadbalancer/{family}/{name}/0123456789abcdef",
        engine::emulator_account_id()
    )
}

/// Read `DescribeLoadBalancers` by `selectors` until it is no longer served, assert it is refused
/// with exactly `expected` — the status, the code and the whole sentence — and answer the sentence
/// the service actually stated.
///
/// The removal a stack's delete performs is work the emulator does through the owning service, so
/// the first row LOOKS AGAIN until the read stops resolving rather than assuming an instant.
async fn assert_refused(
    router: &MultiServiceRouter,
    case: &str,
    selectors: &[(String, String)],
    expected: &str,
) -> String {
    let deadline = Instant::now() + BUDGET;
    let (status, body) = loop {
        let answered = describe(router, selectors).await;
        if answered.0 != 200 || Instant::now() >= deadline {
            break answered;
        }
        tokio::time::sleep(LOOK).await;
    };
    assert_eq!(
        (status, opt_element(&body, "Code").unwrap_or_default()),
        (REFUSED_STATUS, LOAD_BALANCER_NOT_FOUND.to_string()),
        "case {case:?}: expected {REFUSED_STATUS} {LOAD_BALANCER_NOT_FOUND}, got {status} with \
         {body}"
    );
    let stated = elements(&body, "Message").into_iter().next();
    assert_eq!(
        stated.as_deref(),
        Some(expected),
        "case {case:?}: expected {expected:?}, got {stated:?}"
    );
    stated.unwrap_or_default()
}

/// Assert that `message` carries NOTHING of what the request named — the point of a
/// collection-level sentence.
fn assert_names_nothing_of(case: &str, message: &str, values: &[String]) {
    for value in values {
        assert!(
            !message.contains(value.as_str()),
            "case {case:?}: expected a fixed sentence, but {message:?} carries {value:?}"
        );
    }
}

/// RULE: the ARN selector of `DescribeLoadBalancers` is refused ABOUT THE SELECTION — one fixed
/// sentence naming no value of the request — once the stack that declared the load balancer has
/// taken it away, whatever else the selection carries.
#[tokio::test]
async fn an_arn_selection_of_a_torn_down_load_balancer_names_no_identifier() {
    let router = build_router();
    let case = "a network load balancer behind a VPC link, deployed and then torn down";

    // 1. The estate the issue's client deploys: the load balancer, and the VPC link that runs over
    //    the ARN the stack published for it.
    let (settled, described) = deployed(&router, case).await;
    assert_eq!(
        settled, CREATE_COMPLETE,
        "case {case:?}: expected the stack to complete, got {described}"
    );
    let outputs = outputs_of(&described);
    let nlb_arn = outputs
        .get(NLB_ARN_OUTPUT)
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: expected {NLB_ARN_OUTPUT}, got {described}"));
    let link_id = outputs
        .get(LINK_ID_OUTPUT)
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: expected {LINK_ID_OUTPUT}, got {described}"));

    // The load balancer the stack published really is one Elastic Load Balancing holds, under that
    // ARN and the declared name...
    let reported = elbv2_ok(
        &router,
        case,
        "DescribeLoadBalancers",
        &[("LoadBalancerArns.member.1", &nlb_arn)],
    )
    .await;
    assert_eq!(
        (
            element(&reported, "LoadBalancerArn"),
            element(&reported, "LoadBalancerName")
        ),
        (nlb_arn.clone(), NLB_NAME.to_string()),
        "case {case:?}: expected the published ARN to resolve, got {reported}"
    );
    // ...and the link really is running over it, which is what a client is checking the teardown of.
    let (status, link) = apigateway(&router, "GET", &format!("/vpclinks/{link_id}")).await;
    assert_eq!(
        (
            status,
            link.get("status").and_then(Value::as_str),
            link.get("statusMessage").and_then(Value::as_str),
        ),
        (200, Some(AVAILABLE), Some(READY_TO_ROUTE)),
        "case {case:?}: expected the link over the declared load balancer to have come up, got \
         {status} with {link}"
    );

    // 2. A load balancer of this account that is NOT part of the stack, created through Elastic
    //    Load Balancing's own API: it survives the teardown, so a row can put an ARN that resolves
    //    beside one that does not, and the final control shows the read itself still works.
    let held_name = "teardown-held-alb";
    let created = elbv2_ok(
        &router,
        case,
        "CreateLoadBalancer",
        &[
            ("Name", held_name),
            ("Type", "application"),
            ("Scheme", "internal"),
            ("Subnets.member.1", SUBNET),
            ("Subnets.member.2", "subnet-00112233445566778"),
        ],
    )
    .await;
    let held_arn = element(&created, "LoadBalancerArn");

    // 3. The teardown: the stack goes, and with it the load balancer it declared.
    torn_down(&router, case).await;

    // 4. Every selection by ARN that resolves no load balancer is refused with the one sentence,
    //    and the sentence carries nothing of the request. The rows span how the ARN came to resolve
    //    nothing, how many ARNs the selection carries, which family each names, a repeated ARN, and
    //    an ARN that DOES resolve sitting beside one that does not.
    let mut wide: Vec<String> = (0..LOAD_BALANCERS_PER_CALL)
        .map(|index| absent_arn("net", &format!("teardown-absent-{index:02}")))
        .collect();
    wide[0] = nlb_arn.clone();
    let rows: Vec<(&str, Vec<String>)> = vec![
        (
            "the ARN the deleted stack published, on its own",
            vec![nlb_arn.clone()],
        ),
        (
            "that ARN twice over",
            vec![nlb_arn.clone(), nlb_arn.clone()],
        ),
        (
            "that ARN behind one the account still holds",
            vec![held_arn.clone(), nlb_arn.clone()],
        ),
        (
            "that ARN ahead of one nothing ever held",
            vec![nlb_arn.clone(), absent_arn("net", "teardown-never-made")],
        ),
        (
            "an application-family ARN nothing ever held",
            vec![absent_arn("app", "teardown-absent-app")],
        ),
        (
            "a gateway-family ARN nothing ever held",
            vec![absent_arn("gwy", "teardown-absent-gwy")],
        ),
        (
            "the deleted ARN among the twenty one call may ask about",
            wide,
        ),
    ];
    for (row, arns) in rows {
        let stated = assert_refused(&router, row, &by_arn(&arns), SELECTION_NOT_FOUND).await;
        let mut named = arns.clone();
        named.push(NLB_NAME.to_string());
        named.push(held_name.to_string());
        named.push(STACK.to_string());
        named.push(REGION.to_string());
        named.push(engine::emulator_account_id().to_string());
        assert_names_nothing_of(row, &stated, &named);
    }

    // 5. The control: the read is still served for the load balancer the account does hold, so what
    //    the rows pin is a missing resource rather than a read that refuses everything.
    let survived = elbv2_ok(
        &router,
        case,
        "DescribeLoadBalancers",
        &[("LoadBalancerArns.member.1", &held_arn)],
    )
    .await;
    assert_eq!(
        element(&survived, "LoadBalancerArn"),
        held_arn,
        "case {case:?}: expected the load balancer outside the stack to survive, got {survived}"
    );
    // ...and the unfiltered read reports that one and not the one the stack took away, so the
    // teardown really removed the resource.
    let all = elbv2_ok(&router, case, "DescribeLoadBalancers", &[]).await;
    let listed = elements(&all, "LoadBalancerArn");
    assert!(
        listed.contains(&held_arn) && !listed.contains(&nlb_arn),
        "case {case:?}: expected the listing to hold {held_arn} and not {nlb_arn}, got {listed:?}"
    );
}

/// The counter-row that keeps the two selectors of this one read apart: a selection by `Names` of
/// the SAME torn-down load balancer quotes the names it could not resolve, so the fixed sentence
/// above is the ARN selector's own wording and not this read's only answer.
#[tokio::test]
async fn a_name_selection_of_the_same_torn_down_load_balancer_quotes_the_names() {
    let router = build_router();
    let case = "the declared name of a load balancer its stack took away";

    let (settled, described) = deployed(&router, case).await;
    assert_eq!(
        settled, CREATE_COMPLETE,
        "case {case:?}: expected the stack to complete, got {described}"
    );
    let nlb_arn = outputs_of(&described)
        .get(NLB_ARN_OUTPUT)
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: expected {NLB_ARN_OUTPUT}, got {described}"));

    // The name resolves while the stack holds the load balancer.
    let reported = elbv2_ok(
        &router,
        case,
        "DescribeLoadBalancers",
        &[("Names.member.1", NLB_NAME)],
    )
    .await;
    assert_eq!(
        element(&reported, "LoadBalancerArn"),
        nlb_arn,
        "case {case:?}: expected the declared name to resolve, got {reported}"
    );

    torn_down(&router, case).await;

    // Once it is gone the NAME selector names what it could not resolve — one name, and two in the
    // order the request carried them...
    let absent = "teardown-no-such-lb";
    assert_refused(
        &router,
        "one name, the declared one",
        &by_name(&[NLB_NAME]),
        &names_not_found(&[NLB_NAME]),
    )
    .await;
    assert_refused(
        &router,
        "the declared name ahead of a name nothing ever held",
        &by_name(&[NLB_NAME, absent]),
        &names_not_found(&[NLB_NAME, absent]),
    )
    .await;

    // ...while the ARN of that very same load balancer is refused about the SELECTION instead.
    assert_refused(
        &router,
        "the ARN of the same torn-down load balancer",
        &by_arn(std::slice::from_ref(&nlb_arn)),
        SELECTION_NOT_FOUND,
    )
    .await;
}
