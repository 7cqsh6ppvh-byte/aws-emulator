// SPDX-License-Identifier: CC0-1.0

//! A body that declares one member's wire name MORE THAN ONCE, read by this service's
//! request layers.
//!
//! RULE: a member of a request body states ONE value — the value the codec assigns it, which
//! is the LAST declaration of its wire name that carries a value, a declaration of JSON
//! `null` carrying none — so every layer that judges a request before the operation runs (the
//! envelope's refusals, and the resources the IAM decision is taken on) judges the value the
//! operation receives. A layer reading another declaration would refuse a call the operation
//! serves, or admit one the operation's own rule refuses and then act on a value no refusal
//! ever saw.
//!
//! Every row sends the body as RAW TEXT down the real wire path
//! (`MultiServiceRouter::dispatch` with a restJson1 request), because a key declared twice is
//! the fact under test: a body built through a general-purpose JSON value has already
//! collapsed the repeat.
//!
//! The wire harness, the caller-making harness and the refusal constants are this crate's own
//! (`envelope_refusal_authorization`), so this suite states only what is new to it.

use std::sync::Arc;

use serde_json::Value;
use service_com_amazonaws_sagemakermetrics_sagemakermetricsservice::state::ComAmazonawsSagemakermetricsSagemakermetricsserviceState as MetricsState;
use service_com_amazonaws_sagemakermetrics_sagemakermetricsservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

use crate::envelope_refusal_authorization::{
    assumed_role, call_as, component_arn, denial, emulator_with_identity_services, statement,
    Answer, Served, ACCESS_DENIED, ACCESS_DENIED_STATUS, ACCOUNT_KEY, ACTION_PREFIX,
    INVALID_RESOURCE, NO_DETAIL, UNHANDLED,
};

/// The `Period`/`XAxisType` pair that keys a query to the iteration axis.
const ITERATION_NUMBER: &str = "IterationNumber";

/// The `__type` a served answer carries: none at all.
const NO_ERROR_CODE: &str = "";

/// A call this service SERVES: HTTP 200, no error code and no sentence.
const SERVED: Served = Served {
    status: 200,
    code: NO_ERROR_CODE,
    detail: None,
};

/// One emulator with this service mounted on a single shared engine, with that engine handed
/// back so a test can read WHAT A CALL STORED — which is what the identity-service harness
/// (`envelope_refusal_authorization::emulator_with_identity_services`) does not expose, and
/// what the store assertion below needs.
fn emulator_with_store() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // Signatures are the framework's business and are not what this suite pins.
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(Arc::clone(&engine)));
    (router, engine)
}

/// One well-formed data point, as the body's own text.
fn point_text(step: i32) -> String {
    format!(
        r#"{{"MetricName":"loss","Timestamp":{},"Step":{step},"Value":2.5}}"#,
        1_700_000_000 + i64::from(step)
    )
}

/// One well-formed query over `component`'s series, as the body's own text.
fn query_text(component: &str) -> String {
    format!(
        r#"{{"MetricName":"loss","ResourceArn":"{}","MetricStat":"Last","Period":"{ITERATION_NUMBER}","XAxisType":"{ITERATION_NUMBER}"}}"#,
        component_arn(component)
    )
}

/// Assert one answer is what the row expects: its status, its error code (none for a served
/// call) and the body member its sentence travels in, or no sentence at all.
fn assert_answered(case: &str, expected: Served, answer: &Answer) {
    assert_eq!(
        answer.status, expected.status,
        "case {case:?}: expected HTTP {}, got {} ({:?})",
        expected.status, answer.status, answer.body
    );
    let expected_code = (expected.code != NO_ERROR_CODE).then_some(expected.code);
    assert_eq!(
        answer.error_type.as_deref(),
        expected_code,
        "case {case:?}: expected __type {expected_code:?}, got {:?}",
        answer.error_type
    );
    match expected.detail {
        Some((member, sentence)) => assert_eq!(
            answer.member(member),
            Some(sentence),
            "case {case:?}: expected {member} {sentence:?}, got {:?}",
            answer.body
        ),
        None => {
            for member in ["message", "Message"] {
                assert_eq!(
                    answer.member(member),
                    None,
                    "case {case:?}: this answer states no sentence, got {:?}",
                    answer.body
                );
            }
        }
    }
}

/// RULE (see the module header): a member declared more than once is judged by the value the
/// codec assigns it — the last declaration carrying a value, a `null` declaration carrying
/// none.
///
/// The rows span what the rule generalises over: which member repeats (the name a put
/// associates its metrics with, the batch a put ingests, the batch a get answers — every
/// member this service refuses an envelope for, so the rule is not keyed to one of them),
/// which declaration states a value and which states none (each order of the pair, so a layer
/// reading the FIRST declaration answers the other way round on at least one row of every
/// member), how many declarations there are, every spelling of a value stating nothing (the
/// empty string, blanks, an empty batch, `null`), and both operations.
#[tokio::test]
async fn a_repeated_body_key_is_judged_by_the_value_the_codec_assigns() {
    let (router, _engine) = emulator_with_store();
    let point = point_text(0);
    let query = query_text("tc-repeat-query");

    // (case, method, path, the body as sent, the answer it earns)
    let rows: Vec<(&str, &str, &str, String, Served)> = vec![
        (
            "put: a name declared after the one that names a component",
            "PUT",
            "/BatchPutMetrics",
            format!(
                r#"{{"TrialComponentName":"tc-repeat-1","MetricData":[{point}],"TrialComponentName":""}}"#
            ),
            INVALID_RESOURCE,
        ),
        (
            "put: a blank name declared last",
            "PUT",
            "/BatchPutMetrics",
            format!(
                r#"{{"TrialComponentName":"tc-repeat-2","MetricData":[{point}],"TrialComponentName":"   "}}"#
            ),
            INVALID_RESOURCE,
        ),
        (
            "put: a tab and a newline declared last",
            "PUT",
            "/BatchPutMetrics",
            format!(
                r#"{{"TrialComponentName":"tc-repeat-3","MetricData":[{point}],"TrialComponentName":"\t\n"}}"#
            ),
            INVALID_RESOURCE,
        ),
        (
            "put: a name declared after one that states nothing",
            "PUT",
            "/BatchPutMetrics",
            format!(
                r#"{{"TrialComponentName":"","MetricData":[{point}],"TrialComponentName":"tc-repeat-4"}}"#
            ),
            SERVED,
        ),
        (
            "put: three declarations, the last naming a component",
            "PUT",
            "/BatchPutMetrics",
            format!(
                r#"{{"TrialComponentName":"tc-repeat-5","TrialComponentName":"   ","TrialComponentName":"tc-repeat-6","MetricData":[{point}]}}"#
            ),
            SERVED,
        ),
        (
            "put: three declarations, the last naming none",
            "PUT",
            "/BatchPutMetrics",
            format!(
                r#"{{"TrialComponentName":"tc-repeat-7","TrialComponentName":"tc-repeat-8","TrialComponentName":" ","MetricData":[{point}]}}"#
            ),
            INVALID_RESOURCE,
        ),
        (
            "put: a null name declared last leaves the name a component",
            "PUT",
            "/BatchPutMetrics",
            format!(
                r#"{{"TrialComponentName":"tc-repeat-9","MetricData":[{point}],"TrialComponentName":null}}"#
            ),
            SERVED,
        ),
        (
            "put: a name declared after a null one",
            "PUT",
            "/BatchPutMetrics",
            format!(
                r#"{{"TrialComponentName":null,"MetricData":[{point}],"TrialComponentName":"tc-repeat-10"}}"#
            ),
            SERVED,
        ),
        (
            "put: every declaration of the name is null",
            "PUT",
            "/BatchPutMetrics",
            format!(
                r#"{{"TrialComponentName":null,"MetricData":[{point}],"TrialComponentName":null}}"#
            ),
            INVALID_RESOURCE,
        ),
        (
            "put: an empty batch declared after one carrying a point",
            "PUT",
            "/BatchPutMetrics",
            format!(
                r#"{{"TrialComponentName":"tc-repeat-11","MetricData":[{point}],"MetricData":[]}}"#
            ),
            UNHANDLED,
        ),
        (
            "put: a batch declared after an empty one",
            "PUT",
            "/BatchPutMetrics",
            format!(
                r#"{{"TrialComponentName":"tc-repeat-12","MetricData":[],"MetricData":[{point}]}}"#
            ),
            SERVED,
        ),
        (
            "put: a null batch declared last leaves the batch its points",
            "PUT",
            "/BatchPutMetrics",
            format!(
                r#"{{"TrialComponentName":"tc-repeat-13","MetricData":[{point}],"MetricData":null}}"#
            ),
            SERVED,
        ),
        (
            "get: an empty batch of queries declared after one carrying a query",
            "POST",
            "/BatchGetMetrics",
            format!(r#"{{"MetricQueries":[{query}],"MetricQueries":[]}}"#),
            NO_DETAIL,
        ),
        (
            "get: a batch of queries declared after an empty one",
            "POST",
            "/BatchGetMetrics",
            format!(r#"{{"MetricQueries":[],"MetricQueries":[{query}]}}"#),
            SERVED,
        ),
        (
            "get: a null batch declared last leaves the batch its queries",
            "POST",
            "/BatchGetMetrics",
            format!(r#"{{"MetricQueries":[{query}],"MetricQueries":null}}"#),
            SERVED,
        ),
        (
            "get: every declaration of the queries is null",
            "POST",
            "/BatchGetMetrics",
            r#"{"MetricQueries":null,"MetricQueries":null}"#.to_string(),
            NO_DETAIL,
        ),
    ];

    for (case, method, path, body, expected) in rows {
        let answer = call_as(&router, ACCOUNT_KEY, method, path, &body).await;
        assert_answered(case, expected, &answer);
    }
}

/// RULE: because the value judged is the value the operation receives, a served put ingests
/// under the name the codec assigned — and a refused one ingests nothing at all, so no series
/// is ever stored under a name no query can state.
#[tokio::test]
async fn the_point_is_stored_under_the_name_the_codec_assigned_and_nowhere_else() {
    let (router, engine) = emulator_with_store();
    let point = point_text(3);

    // A put declaring the name twice: the component the LAST declaration names is the one
    // the point belongs to.
    let answer = call_as(
        &router,
        ACCOUNT_KEY,
        "PUT",
        "/BatchPutMetrics",
        &format!(
            r#"{{"TrialComponentName":"tc-first","MetricData":[{point}],"TrialComponentName":"tc-last"}}"#
        ),
    )
    .await;
    assert_answered("a name declared last", SERVED, &answer);
    assert_eq!(
        answer
            .body
            .get("Errors")
            .and_then(Value::as_array)
            .map(Vec::len),
        Some(0),
        "no point was refused, so the answer carries no per-index error, got {:?}",
        answer.body
    );

    // The same body with a blank last declaration: the call is refused, and nothing of it is
    // ingested.
    let answer = call_as(
        &router,
        ACCOUNT_KEY,
        "PUT",
        "/BatchPutMetrics",
        &format!(
            r#"{{"TrialComponentName":"tc-refused","MetricData":[{point}],"TrialComponentName":"   "}}"#
        ),
    )
    .await;
    assert_answered("a blank name declared last", INVALID_RESOURCE, &answer);

    // What the store holds: exactly the one component the served put named, and nothing keyed
    // by a name no query could state.
    let held: Vec<String> = {
        let state = engine.state::<MetricsState>();
        let mut names: Vec<String> = state.lock().components.keys().cloned().collect();
        names.sort();
        names
    };
    assert_eq!(
        held,
        vec!["tc-last".to_string()],
        "the store holds only the component the served put named, got {held:?}"
    );

    // And the wire agrees: the last-declared component answers the point, the first-declared
    // one answers an empty series.
    // (case, the component queried, the x-axis values its series answers)
    let rows: [(&str, &str, Vec<i64>); 3] = [
        (
            "the component the last declaration named",
            "tc-last",
            vec![3],
        ),
        (
            "the component the first declaration named",
            "tc-first",
            Vec::new(),
        ),
        (
            "the component the refused put named",
            "tc-refused",
            Vec::new(),
        ),
    ];
    for (case, component, expected) in rows {
        let answer = call_as(
            &router,
            ACCOUNT_KEY,
            "POST",
            "/BatchGetMetrics",
            &format!(r#"{{"MetricQueries":[{}]}}"#, query_text(component)),
        )
        .await;
        assert_answered(case, SERVED, &answer);
        let results = answer
            .body
            .get("MetricQueryResults")
            .and_then(Value::as_array)
            .unwrap_or_else(|| {
                panic!(
                    "case {case:?}: the get answers one result per query, got {:?}",
                    answer.body
                )
            });
        let actual: Vec<i64> = results
            .first()
            .and_then(|result| result.get("XAxisValues"))
            .and_then(Value::as_array)
            .map(|values| values.iter().filter_map(Value::as_i64).collect())
            .unwrap_or_default();
        assert_eq!(
            actual, expected,
            "case {case:?}: expected the x-axis values {expected:?}, got {actual:?} ({:?})",
            answer.body
        );
    }
}

/// RULE: the IAM decision in front of an envelope refusal is taken on the resource the value
/// the codec assigns addresses — so a caller granted the action on the component the LAST
/// declaration names is permitted, and one granted it on the component an earlier declaration
/// names is refused, told about the resource the request actually addressed.
#[tokio::test]
async fn the_resource_judged_is_the_one_the_assigned_name_addresses() {
    let router = emulator_with_identity_services();
    let action = format!("{ACTION_PREFIX}:BatchPutMetrics");
    let assigned = component_arn("tc-authz-last");
    let earlier = component_arn("tc-authz-first");
    // This body's envelope is refused for its empty batch, so the decision below is the one
    // this service takes in front of that refusal — on the name the body states twice.
    let body = r#"{"TrialComponentName":"tc-authz-first","MetricData":[],"TrialComponentName":"tc-authz-last"}"#;

    let granted_assigned = assumed_role(
        &router,
        "smm-repeated-key-last",
        &[statement("Allow", &[action.as_str()], &assigned)],
    )
    .await;
    let answer = call_as(
        &router,
        &granted_assigned.access_key_id,
        "PUT",
        "/BatchPutMetrics",
        body,
    )
    .await;
    assert_answered(
        "a caller granted the component the last declaration names",
        UNHANDLED,
        &answer,
    );

    let granted_earlier = assumed_role(
        &router,
        "smm-repeated-key-first",
        &[statement("Allow", &[action.as_str()], &earlier)],
    )
    .await;
    let answer = call_as(
        &router,
        &granted_earlier.access_key_id,
        "PUT",
        "/BatchPutMetrics",
        body,
    )
    .await;
    let case = "a caller granted the component an earlier declaration names";
    assert_eq!(
        answer.status, ACCESS_DENIED_STATUS,
        "case {case:?}: expected HTTP {ACCESS_DENIED_STATUS}, got {} ({:?})",
        answer.status, answer.body
    );
    assert_eq!(
        answer.error_type.as_deref(),
        Some(ACCESS_DENIED),
        "case {case:?}: expected __type {ACCESS_DENIED}, got {:?}",
        answer.error_type
    );
    assert_eq!(
        answer.header_error_type.as_deref(),
        Some(ACCESS_DENIED),
        "case {case:?}: expected x-amzn-errortype {ACCESS_DENIED}, got {:?}",
        answer.header_error_type
    );
    assert_eq!(
        answer.message(),
        denial(
            &granted_earlier.arn,
            "BatchPutMetrics",
            Some(assigned.as_str()),
            false
        ),
        "case {case:?}: expected IAM's sentence naming the resource the assigned name \
         addresses, got {:?}",
        answer.message()
    );
    assert!(
        !answer.message().contains(earlier.as_str()),
        "case {case:?}: the resource judged is not the one an earlier declaration named, got \
         {:?}",
        answer.message()
    );
}
