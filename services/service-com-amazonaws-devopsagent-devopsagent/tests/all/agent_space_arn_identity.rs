// SPDX-License-Identifier: CC0-1.0

//! The ONE form an agent-space ARN has, end to end over the router the emulator
//! serves.
//!
//! The rule these suites pin: every agent-space ARN this service reports is written
//! `arn:<partition>:<namespace>:<region>:<account>:<resource-type>/<agentSpaceId>`,
//! where the partition, the ARN namespace and the resource-type segment are FIXED
//! text — the one spelling the model admits — and only the region, the account and
//! the identifier vary; the region is the one the request was SIGNED for, the account
//! is the caller's, and the identifier is the one the create returned. Because the
//! spelling is fixed, every operation that reports such an ARN reports the same
//! string for the same space, and the string it reports is one the service's own
//! ARN-addressed surface accepts back as input.
//!
//! The fixed segments are the model's, not this suite's invention: `AgentSpaceArn`
//! is patterned
//! `^arn:(aws|aws-cn|aws-us-gov):aidevops:[a-z0-9-]+:\d{12}:agentspace/[a-z0-9-]+$`
//! (`smithy_query(query="shape", shape="AgentSpaceArn")`), and the tagging surface's
//! `resourceArn` admits exactly three resource types of this service,
//! `^arn:aws:aidevops:[a-z0-9-]+:\d{12}:(agentspace|service|private-connection)/[a-zA-Z0-9_-]+$`
//! (`smithy_query(query="operation", operation="TagResource")`). An ARN whose
//! resource-type segment is respelled therefore names no resource of this service at
//! all: the boundary refuses it against that pattern.
//!
//! The rows span what the rule generalises over rather than one recorded request: the
//! region the request is signed for (two-part and three-part codes, of differing
//! length), the space the ARN names (a fresh identifier per row), the operation that
//! reports the ARN (`ListGoals`, `UpdateGoal` and `GetRecommendation` — every
//! implemented operation whose output carries one), and, for the refusal table, the
//! respelling of the resource-type segment.
//!
//! The `host` header is held fixed across the region rows while the SigV4 credential
//! scope varies, so what the ARN's region field follows is the region the request was
//! signed for and nothing else.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use bytes::Bytes;
use percent_encoding::{utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_devopsagent_devopsagent::state::{
    service_state, RecommendationRecord, RecommendationRevision,
};

/// The partition every ARN this emulator mints names: it presents one
/// commercial-partition account, and `aws` is one of the three partitions
/// `AgentSpaceArn` admits.
const ARN_PARTITION: &str = "aws";

/// This service's ARN namespace, which is also its SigV4 signing name — the literal
/// third field of `AgentSpaceArn`'s pattern.
const ARN_NAMESPACE: &str = "aidevops";

/// The resource-type segment an agent space's ARN carries: the one spelling the
/// model's `AgentSpaceArn` pattern and the tagging surface's `resourceArn` pattern
/// both admit.
const AGENT_SPACE_RESOURCE_TYPE: &str = "agentspace";

/// The regions a row signs its requests for: commercial region codes differing in
/// length and in how many parts they have, so nothing about the ARN's region field
/// can be a constant.
const SIGNED_REGIONS: [&str; 4] = ["us-west-2", "eu-central-1", "ap-southeast-4", "il-central-1"];

/// The error code and the whole sentence the boundary answers a `resourceArn` outside
/// the modelled pattern with.
const VALIDATION_CODE: &str = "ValidationException";

/// One emulator: a single shared engine behind the production router, handed back so a
/// row can seed the SAME store the handlers read through.
fn new_router() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_devopsagent_devopsagent::EmulatedService::new(engine.clone()),
    );
    (router, engine)
}

/// A SigV4 credential scope naming this service's signing name and `region`, which is
/// how the router resolves which service claims a request and how a handler learns the
/// region it was signed for. Signature verification is switched off for these tests,
/// so the signature is a placeholder.
fn authorization(region: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{region}/{ARN_NAMESPACE}/aws4_request, \
         SignedHeaders=host, Signature=0123456789abcdef"
    )
}

/// Send one request signed for `region` and return its status and parsed body
/// (`Value::Null` for an empty body).
async fn call(
    router: &MultiServiceRouter,
    region: &str,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let payload = body
        .as_ref()
        .map(|b| Bytes::from(serde_json::to_vec(b).expect("serialize request body")))
        .unwrap_or_default();
    let mut request = http::Request::builder()
        .method(method)
        .uri(uri)
        // Held fixed across the region rows on purpose: the ARN's region field must
        // follow the credential scope, not the host the request was addressed to.
        .header("host", "aidevops.us-west-2.amazonaws.com")
        .header("authorization", authorization(region));
    if body.is_some() {
        request = request.header("content-type", "application/json");
    }
    let request = request.body(payload).expect("build request");

    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let bytes = response.into_body();
    let parsed = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or_else(|e| {
            panic!(
                "response body is not JSON ({e}): {}",
                String::from_utf8_lossy(&bytes)
            )
        })
    };
    (status, parsed)
}

/// The wire error code (`__type`) of an error response.
fn error_code(body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or("<no __type>")
        .rsplit(['#', ':'])
        .next()
        .unwrap_or_default()
        .to_string()
}

/// The unreserved characters of RFC 3986: every other byte of a URI component travels
/// percent-encoded, which is what an ARN's `:` and `/` need in order to reach the
/// server as one label.
const UNRESERVED: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'~');

/// A value as a URI component.
fn percent_encoded(value: &str) -> String {
    utf8_percent_encode(value, UNRESERVED).to_string()
}

/// The tag-plane route for one resource ARN.
fn tags_uri(resource_arn: &str) -> String {
    format!("/tags/{}", percent_encoded(resource_arn))
}

/// The `UntagResource` route for one resource ARN and the keys to remove, which travel
/// as repeated `tagKeys` query parameters.
fn untag_uri(resource_arn: &str, keys: &[&str]) -> String {
    let query: Vec<String> = keys
        .iter()
        .map(|key| format!("tagKeys={}", percent_encoded(key)))
        .collect();
    format!("{}?{}", tags_uri(resource_arn), query.join("&"))
}

/// The account every request this emulator serves is signed for, which is the account
/// field of every ARN it mints.
fn caller_account() -> &'static str {
    engine::emulator_account_id()
}

/// The ARN an agent space has, built here from the rule's parts rather than taken from
/// a response: fixed partition, namespace and resource type, and the three variable
/// parts.
fn expected_arn(region: &str, agent_space_id: &str) -> String {
    format!(
        "arn:{ARN_PARTITION}:{ARN_NAMESPACE}:{region}:{}:{AGENT_SPACE_RESOURCE_TYPE}/{agent_space_id}",
        caller_account()
    )
}

/// Create an agent space, signed for `region`, and return its minted id.
async fn create_space(router: &MultiServiceRouter, region: &str, name: &str) -> String {
    let (status, body) = call(
        router,
        region,
        "POST",
        "/v1/agentspaces",
        Some(json!({"name": name})),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {name:?}: expected 201 from CreateAgentSpace, got {status} ({body})"
    );
    body["agentSpace"]["agentSpaceId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {name:?}: no agentSpaceId in {body}"))
        .to_string()
}

/// The identifier of the goal an agent space is created holding, which is the goal the
/// reporting operations below are driven through.
async fn seeded_goal_id(router: &MultiServiceRouter, region: &str, space: &str) -> String {
    let (status, body) = call(
        router,
        region,
        "POST",
        &format!("/backlog/agent-space/{space}/goals/list"),
        Some(json!({})),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {space:?}: expected 200 from ListGoals, got {status} ({body})"
    );
    body["goals"][0]["goalId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {space:?}: no seeded goal in {body}"))
        .to_string()
}

/// A fixed instant, so a seeded record carries no value that varies between runs.
fn instant(seconds: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(seconds)
}

/// The recommendation identifier a row seeds: the form `rec-<uuid>` the service
/// validates a recommendation identifier against.
const SEEDED_RECOMMENDATION_ID: &str = "rec-0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0";

/// Persist one recommendation in `space`, through the same store the handlers read, so
/// `GetRecommendation` has something to report an agent-space ARN on.
fn seed_recommendation(engine: &Arc<engine::InMemoryEngine>, space: &str) {
    let state = service_state(&**engine).expect("the service store is reachable");
    let mut store = state.lock();
    let record = {
        let mut record = RecommendationRecord {
            recommendation_id: SEEDED_RECOMMENDATION_ID.to_string(),
            agent_space_id: space.to_string(),
            task_id: "task-arn-identity".to_string(),
            goal_id: None,
            goal_version: None,
            created_at: instant(500),
            revisions: BTreeMap::new(),
        };
        record.record_revision(
            1,
            RecommendationRevision {
                title: "a recommendation that reports its agent space".to_string(),
                summary: "seeded so this suite can read the ARN this operation renders".to_string(),
                spec: None,
                status: "PENDING".to_string(),
                priority: "MEDIUM".to_string(),
                additional_context: None,
                rank_position: None,
                ranked_at: None,
                updated_at: instant(1_000),
            },
        );
        record
    };
    store
        .agent_spaces
        .get_mut(space)
        .unwrap_or_else(|| panic!("agent space {space} was created"))
        .recommendations
        .insert(SEEDED_RECOMMENDATION_ID.to_string(), record);
}

/// The `agentSpaceArn` of one reported document.
fn reported_arn(case: &str, reported: &Value) -> String {
    reported["agentSpaceArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no agentSpaceArn in {reported}"))
        .to_string()
}

/// Every agent-space ARN the implemented operations report for `space`, each labelled
/// by the operation that reported it.
async fn reported_arns(
    router: &MultiServiceRouter,
    region: &str,
    space: &str,
    goal_id: &str,
) -> Vec<(&'static str, String)> {
    let mut reports = Vec::new();

    let (status, body) = call(
        router,
        region,
        "POST",
        &format!("/backlog/agent-space/{space}/goals/list"),
        Some(json!({})),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {region:?}: expected 200 from ListGoals, got {status} ({body})"
    );
    reports.push(("ListGoals", reported_arn(region, &body["goals"][0])));

    // No `evaluationSchedule`: this update changes nothing and reports the goal as it
    // already stands, which is all this suite needs from it.
    let (status, body) = call(
        router,
        region,
        "PATCH",
        &format!("/backlog/agent-space/{space}/goals/{goal_id}"),
        Some(json!({})),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {region:?}: expected 200 from UpdateGoal, got {status} ({body})"
    );
    reports.push(("UpdateGoal", reported_arn(region, &body["goal"])));

    let (status, body) = call(
        router,
        region,
        "GET",
        &format!("/backlog/agent-space/{space}/recommendations/{SEEDED_RECOMMENDATION_ID}"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {region:?}: expected 200 from GetRecommendation, got {status} ({body})"
    );
    reports.push((
        "GetRecommendation",
        reported_arn(region, &body["recommendation"]),
    ));

    reports
}

/// RULE: a reported agent-space ARN is the fixed partition, ARN namespace and
/// resource-type segment the model states, with the region the request was signed for,
/// the caller's account and the created space's identifier as its only variable parts.
///
/// The rows differ in the region the request is signed for and in the space the ARN
/// names.
#[tokio::test]
async fn a_reported_agent_space_arn_is_the_modelled_form() {
    let (router, _engine) = new_router();

    for region in SIGNED_REGIONS {
        let space = create_space(&router, region, &format!("arn-form-{region}")).await;
        let goal_id = seeded_goal_id(&router, region, &space).await;
        let case = format!("signed for {region}");

        let (status, body) = call(
            &router,
            region,
            "PATCH",
            &format!("/backlog/agent-space/{space}/goals/{goal_id}"),
            Some(json!({})),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from UpdateGoal, got {status} ({body})"
        );
        let arn = reported_arn(&case, &body["goal"]);

        // Field by field, as the template states it: the ARN is `:`-separated, its
        // first five fields are fixed text or a variable part taken from the request,
        // and its resource field is the fixed resource type and the created id.
        let fields: Vec<&str> = arn.splitn(6, ':').collect();
        assert_eq!(
            fields.len(),
            6,
            "case {case:?}: expected six colon-separated fields, got {arn:?}"
        );
        assert_eq!(
            fields[0], "arn",
            "case {case:?}: expected the literal \"arn\", got {:?} in {arn:?}",
            fields[0]
        );
        assert_eq!(
            fields[1], ARN_PARTITION,
            "case {case:?}: expected partition {ARN_PARTITION:?}, got {:?} in {arn:?}",
            fields[1]
        );
        assert_eq!(
            fields[2], ARN_NAMESPACE,
            "case {case:?}: expected namespace {ARN_NAMESPACE:?}, got {:?} in {arn:?}",
            fields[2]
        );
        assert_eq!(
            fields[3], region,
            "case {case:?}: expected the signed region {region:?}, got {:?} in {arn:?}",
            fields[3]
        );
        assert_eq!(
            fields[4],
            caller_account(),
            "case {case:?}: expected the caller's account {:?}, got {:?} in {arn:?}",
            caller_account(),
            fields[4]
        );
        assert_eq!(
            fields[5],
            format!("{AGENT_SPACE_RESOURCE_TYPE}/{space}"),
            "case {case:?}: expected resource {:?}, got {:?} in {arn:?}",
            format!("{AGENT_SPACE_RESOURCE_TYPE}/{space}"),
            fields[5]
        );

        // And the whole value is what the template builds, so no segment drifted.
        assert_eq!(
            arn,
            expected_arn(region, &space),
            "case {case:?}: expected {:?}, got {arn:?}",
            expected_arn(region, &space)
        );
    }
}

/// RULE: the form being fixed, every operation that reports an agent-space ARN reports
/// the same string for the same space in the same signed region.
///
/// The rows differ in the region the request is signed for, in the space, and in which
/// operation rendered the ARN.
#[tokio::test]
async fn every_operation_reporting_an_agent_space_arn_agrees() {
    let (router, engine) = new_router();

    for region in SIGNED_REGIONS {
        let space = create_space(&router, region, &format!("arn-agreement-{region}")).await;
        let goal_id = seeded_goal_id(&router, region, &space).await;
        seed_recommendation(&engine, &space);

        let expected = expected_arn(region, &space);
        let reports = reported_arns(&router, region, &space, &goal_id).await;
        assert!(
            reports.len() >= 3,
            "case {region:?}: expected every reporting operation to answer, got {reports:?}"
        );
        for (operation, arn) in &reports {
            assert_eq!(
                arn, &expected,
                "case \"{operation} signed for {region}\": expected {expected:?}, got {arn:?}"
            );
        }
    }
}

/// RULE: an ARN this service reports is an ARN its own ARN-addressed surface accepts
/// back as naming that same resource — report an ARN, pass it back in, and it round
/// trips.
///
/// The rows differ in the region the reported ARN was minted in (the tag plane resolves
/// a resource by account and identifier, so an ARN minted in any signed region names
/// the space it was reported for) and in the space it names.
#[tokio::test]
async fn a_reported_agent_space_arn_is_accepted_back_as_input() {
    let (router, _engine) = new_router();

    for region in SIGNED_REGIONS {
        let space = create_space(&router, region, &format!("arn-round-trip-{region}")).await;
        let goal_id = seeded_goal_id(&router, region, &space).await;
        let case = format!("signed for {region}");

        let (status, body) = call(
            &router,
            region,
            "PATCH",
            &format!("/backlog/agent-space/{space}/goals/{goal_id}"),
            Some(json!({})),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from UpdateGoal, got {status} ({body})"
        );
        let arn = reported_arn(&case, &body["goal"]);

        // Passed straight back in as a `resourceArn`: accepted by the modelled pattern
        // and resolved to the space it was reported for.
        let (status, body) = call(
            &router,
            region,
            "POST",
            &tags_uri(&arn),
            Some(json!({"tags": {"round-trip": region}})),
        )
        .await;
        assert_eq!(
            status, 204,
            "case {case:?}: expected 204 from TagResource on {arn:?}, got {status} ({body})"
        );

        let (status, body) = call(&router, region, "GET", &tags_uri(&arn), None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from ListTagsForResource on {arn:?}, got {status} ({body})"
        );
        assert_eq!(
            body["tags"]["round-trip"].as_str(),
            Some(region),
            "case {case:?}: expected the tag written through {arn:?} to be reported, got {body}"
        );

        // The same ARN addresses the same space the identifier does: the space's own
        // reader reports the tag that was written through the ARN.
        let (status, body) = call(
            &router,
            region,
            "GET",
            &format!("/v1/agentspaces/{space}"),
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from GetAgentSpace, got {status} ({body})"
        );
        assert_eq!(
            body["tags"]["round-trip"].as_str(),
            Some(region),
            "case {case:?}: expected the space's own read to report the tag written through {arn:?}, got {body}"
        );

        let (status, body) = call(
            &router,
            region,
            "DELETE",
            &untag_uri(&arn, &["round-trip"]),
            None,
        )
        .await;
        assert_eq!(
            status, 204,
            "case {case:?}: expected 204 from UntagResource on {arn:?}, got {status} ({body})"
        );
        let (status, body) = call(&router, region, "GET", &tags_uri(&arn), None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from ListTagsForResource on {arn:?}, got {status} ({body})"
        );
        assert_eq!(
            body["tags"]["round-trip"],
            Value::Null,
            "case {case:?}: expected the removed key to be gone, got {body}"
        );
    }
}

/// RULE: the resource-type segment is FIXED text, so an ARN that differs from a
/// reported one only in how that segment is spelled names no resource of this service
/// and is refused against the modelled `resourceArn` pattern.
///
/// The rows differ in the respelling: a hyphenated form, an underscored form, a
/// pluralised form, and two differing only in case. Each is tested on a spelling the
/// issue did not cite as well as on the one it did.
#[tokio::test]
async fn an_arn_whose_resource_type_is_respelled_names_no_resource() {
    let (router, _engine) = new_router();
    let region = SIGNED_REGIONS[0];
    let space = create_space(&router, region, "arn-respelling").await;

    // Every one of these is a value the modelled pattern does not admit — it names the
    // three resource types of this service literally — so none of them can address a
    // resource however it is spelled elsewhere.
    let respellings = [
        "agent-space",
        "agent_space",
        "agentspaces",
        "AgentSpace",
        "Agentspace",
    ];

    for respelling in respellings {
        let arn = format!(
            "arn:{ARN_PARTITION}:{ARN_NAMESPACE}:{region}:{}:{respelling}/{space}",
            caller_account()
        );
        let case = format!("resource type {respelling:?}");

        let (status, body) = call(
            &router,
            region,
            "POST",
            &tags_uri(&arn),
            Some(json!({"tags": {"respelled": "yes"}})),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400 from TagResource on {arn:?}, got {status} ({body})"
        );
        assert_eq!(
            error_code(&body),
            VALIDATION_CODE,
            "case {case:?}: expected {VALIDATION_CODE}, got {body}"
        );

        let (status, body) = call(&router, region, "GET", &tags_uri(&arn), None).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400 from ListTagsForResource on {arn:?}, got {status} ({body})"
        );
        assert_eq!(
            error_code(&body),
            VALIDATION_CODE,
            "case {case:?}: expected {VALIDATION_CODE}, got {body}"
        );
    }

    // Nothing the refused requests carried reached the space's tag set.
    let (status, body) = call(
        &router,
        region,
        "GET",
        &tags_uri(&expected_arn(region, &space)),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"after the respellings\": expected 200 from ListTagsForResource, got {status} ({body})"
    );
    assert_eq!(
        body["tags"],
        json!({}),
        "case \"after the respellings\": expected no stored tag, got {body}"
    );
}
