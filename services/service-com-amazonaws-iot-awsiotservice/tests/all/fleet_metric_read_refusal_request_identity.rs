// SPDX-License-Identifier: CC0-1.0

//! WHERE the variable parts of `DescribeFleetMetric`'s not-found refusal come from, and
//! what that refusal leaves behind, end to end over HTTP.
//!
//! Every case drives the real wire path — `MultiServiceRouter::dispatch` over a restJson1
//! request signed for the `iot` signing name — so what is asserted is the status, the
//! `x-amzn-errortype` a client resolves the error shape from, and the serialized `message`
//! member itself.
//!
//! The rules under test:
//!
//! * the operation that REPORTS one fleet metric refuses a `metricName` the account holds
//!   no metric under with `ResourceNotFoundException` (HTTP 404) whose `message` is the
//!   opening that names the refused call — its error code and the operation's name — ahead
//!   of the fleet-metric family's account-qualified sentence, and the two variable parts of
//!   that text are the account the record would belong to and the name the `{metricName}`
//!   URI label carried: the name is taken from the REQUEST, never from a record the account
//!   does hold, so a name that merely resembles a held metric is refused under its own
//!   spelling while the held metric keeps being served;
//! * the refusal is a pure READ: asking repeatedly answers the same text every time and
//!   leaves the account's fleet-metric registry exactly as it was, so the name a caller
//!   asked about is not minted by asking;
//! * neither variable part is regional: the same absent name signed for different regions
//!   is refused with the same sentence.
//!
//! The table spans what the rule generalises over — HOW the requested name differs from a
//! name the account DOES hold (letter case, the separator the modelled pattern admits, a
//! dotted suffix, a shared prefix, and a single character at the modelled maximum length of
//! `FleetMetricName`, `@length` 1..128 pattern `^[a-zA-Z0-9_\-\.]+$` per
//! `smithy_query(query="operation",operation="DescribeFleetMetric")`) — rather than one
//! recorded request.

use std::sync::Arc;
use std::time::SystemTime;

use serde_json::{json, Value};
use service_com_amazonaws_iot_awsiotservice::state::{
    ComAmazonawsIotAwsiotserviceState, INDEX_BUILD_SPAN, THING_INDEX_NAME,
};
use service_com_amazonaws_iot_awsiotservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The account id this emulator serves (`engine::emulator_account_id`), which the
/// fleet-metric family qualifies a missing name with.
const ACCOUNT_ID: &str = "000000000000";

/// The wire error shape of a fleet metric this service does not hold.
const NOT_FOUND: &str = "ResourceNotFoundException";

/// A custom field of type `Number` the account declares, so a create has a numeric field to
/// aggregate.
const NUMBER_CUSTOM_FIELD: &str = "attributes.temperature";

/// The region a request is signed for when the case is not about the region.
const DEFAULT_REGION: &str = "us-west-2";

/// The whole text `DescribeFleetMetric` refuses an absent `metricName` with: the opening
/// that names the refused call, then this family's account-qualified sentence over the name
/// the request carried.
fn expected_read_message(metric_name: &str) -> String {
    format!(
        "An error occurred ({NOT_FOUND}) when calling the DescribeFleetMetric operation: \
         FleetMetric {ACCOUNT_ID}:{metric_name} not found."
    )
}

/// A metric the account HOLDS, and a name that is not it but resembles it.
struct Resembling {
    case: &'static str,
    held: String,
    asked: String,
}

/// Every row the rule must hold for: the asked name differs from a held one in letter case,
/// in the separator, by a dotted suffix, by being a shared prefix, and by a single character
/// at the modelled maximum length.
fn resembling_names() -> Vec<Resembling> {
    let mut at_maximum = "e".repeat(127);
    at_maximum.push('a');
    let mut asked_at_maximum = "e".repeat(127);
    asked_at_maximum.push('b');
    vec![
        Resembling {
            case: "a name differing from a held metric only in letter case",
            held: "FleetAlpha".to_string(),
            asked: "fleetalpha".to_string(),
        },
        Resembling {
            case: "a name differing from a held metric only in its separator",
            held: "fleet-beta".to_string(),
            asked: "fleet_beta".to_string(),
        },
        Resembling {
            case: "a held name extended by a dotted suffix",
            held: "gamma".to_string(),
            asked: "gamma.p99".to_string(),
        },
        Resembling {
            case: "a name that is only a prefix of a held one",
            held: "delta-metric-01".to_string(),
            asked: "delta".to_string(),
        },
        Resembling {
            case: "a name at the modelled maximum differing in its last character",
            held: at_maximum,
            asked: asked_at_maximum,
        },
    ]
}

/// One emulator: the shared engine plus a router with this service mounted, reached the way
/// the production router reaches it.
struct Emulator {
    engine: Arc<engine::InMemoryEngine>,
    router: MultiServiceRouter,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(Arc::clone(&engine)));
        Self { engine, router }
    }

    /// An emulator whose thing index exists and has finished building, which is the state a
    /// fleet metric can be created under.
    async fn with_active_index() -> Self {
        let emulator = Self::new();
        let configured = emulator
            .call(
                DEFAULT_REGION,
                "POST",
                "/indexing/config",
                Some(&json!({
                    "thingIndexingConfiguration": {
                        "thingIndexingMode": "REGISTRY",
                        "customFields": [{ "name": NUMBER_CUSTOM_FIELD, "type": "Number" }],
                    }
                })),
            )
            .await;
        assert_eq!(
            configured.status, 200,
            "the indexing configuration must be updatable, got {configured:?}"
        );
        // Finish the build the clock owes the index by moving its recorded due instant into
        // the past — the state a caller that waited out the span would find, with no test
        // waiting on the clock.
        {
            let state = emulator
                .engine
                .state::<ComAmazonawsIotAwsiotserviceState>();
            let mut store = state.lock();
            let build = store
                .index_builds
                .get_mut(THING_INDEX_NAME)
                .expect("enabling the index records a build");
            build.active_at = SystemTime::now() - INDEX_BUILD_SPAN;
        }
        emulator
    }

    async fn call(&self, region: &str, method: &str, path: &str, body: Option<&Value>) -> Reply {
        let host = format!("iot.{region}.amazonaws.com");
        let payload = body.map_or_else(Vec::new, |value| {
            serde_json::to_vec(value).expect("a request body serializes")
        });
        let request = http::Request::builder()
            .method(method)
            .uri(format!("https://{host}{path}"))
            .header("host", host)
            .header("content-type", "application/json")
            .header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 Credential=AKIDTESTIOT/20260101/{region}/iot/aws4_request, \
                     SignedHeaders=host, Signature=0000"
                ),
            )
            .body(bytes::Bytes::from(payload))
            .expect("a well-formed request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let error_type = response
            .headers()
            .get("x-amzn-errortype")
            .and_then(|value| value.to_str().ok())
            .map(|code| code.split(':').next().unwrap_or(code).to_string());
        let bytes = response.into_body();
        let body = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap_or(Value::Null)
        };
        Reply {
            status,
            error_type,
            body,
        }
    }

    /// `CreateFleetMetric` — `PUT /fleet-metric/{metricName}`.
    async fn create_metric(&self, metric_name: &str) -> Reply {
        self.call(
            DEFAULT_REGION,
            "PUT",
            &format!("/fleet-metric/{metric_name}"),
            Some(&json!({
                "queryString": "thingName:*",
                "aggregationType": { "name": "Statistics", "values": ["count"] },
                "aggregationField": NUMBER_CUSTOM_FIELD,
                "period": 60,
                "indexName": THING_INDEX_NAME,
            })),
        )
        .await
    }

    /// `DescribeFleetMetric` — `GET /fleet-metric/{metricName}`.
    async fn describe_metric(&self, region: &str, metric_name: &str) -> Reply {
        self.call(
            region,
            "GET",
            &format!("/fleet-metric/{metric_name}"),
            None,
        )
        .await
    }

    /// The metric names `ListFleetMetrics` — `GET /fleet-metrics` — reports, which is what
    /// the account holds.
    async fn held_metric_names(&self) -> Vec<String> {
        let listed = self.call(DEFAULT_REGION, "GET", "/fleet-metrics", None).await;
        assert_eq!(
            listed.status, 200,
            "the fleet-metric registry must be listable, got {listed:?}"
        );
        let mut names: Vec<String> = listed
            .body
            .get("fleetMetrics")
            .and_then(Value::as_array)
            .map(|entries| {
                entries
                    .iter()
                    .filter_map(|entry| entry.get("metricName").and_then(Value::as_str))
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        names
    }
}

/// One response, reduced to what a client branches on.
#[derive(Debug)]
struct Reply {
    status: u16,
    error_type: Option<String>,
    body: Value,
}

impl Reply {
    /// The `message` member a modelled error carries, verbatim.
    fn message(&self) -> Option<String> {
        self.body
            .get("message")
            .and_then(Value::as_str)
            .map(str::to_string)
    }

    /// The `metricName` member a served read reports.
    fn metric_name(&self) -> Option<String> {
        self.body
            .get("metricName")
            .and_then(Value::as_str)
            .map(str::to_string)
    }
}

/// RULE: the name in the refusal is the one the request carried — a near-miss of a held
/// metric is refused under its own spelling, with the opening that names the refused call,
/// while the held metric itself keeps being served.
#[tokio::test]
async fn a_refusal_states_the_requested_name_and_not_a_held_one() {
    let emulator = Emulator::with_active_index().await;

    for row in resembling_names() {
        let created = emulator.create_metric(&row.held).await;
        assert_eq!(
            created.status, 200,
            "case {:?}: the held metric must be creatable, got {created:?}",
            row.case
        );

        let refused = emulator
            .describe_metric(DEFAULT_REGION, &row.asked)
            .await;
        assert_eq!(
            refused.status, 404,
            "case {:?}: a read of an absent fleet metric is refused 404, got {refused:?}",
            row.case
        );
        assert_eq!(
            refused.error_type.as_deref(),
            Some(NOT_FOUND),
            "case {:?}: expected {NOT_FOUND}, got {refused:?}",
            row.case
        );
        let expected = expected_read_message(&row.asked);
        assert_eq!(
            refused.message(),
            Some(expected.clone()),
            "case {:?}: expected {expected:?}, got {refused:?}",
            row.case
        );

        // The metric the account DOES hold is unaffected by the refusal of its near-miss.
        let served = emulator.describe_metric(DEFAULT_REGION, &row.held).await;
        assert_eq!(
            served.status, 200,
            "case {:?}: the held metric must still be served, got {served:?}",
            row.case
        );
        assert_eq!(
            served.metric_name(),
            Some(row.held.clone()),
            "case {:?}: expected the held name {:?}, got {served:?}",
            row.case,
            row.held
        );
    }
}

/// RULE: the refusal is a pure read — the same absent name answers the same text however
/// often it is asked, and the account's fleet-metric registry is unchanged by asking.
#[tokio::test]
async fn repeated_refused_reads_answer_identically_and_hold_nothing_new() {
    let emulator = Emulator::with_active_index().await;

    let held = "held.metric_1";
    let created = emulator.create_metric(held).await;
    assert_eq!(
        created.status, 200,
        "the held metric must be creatable, got {created:?}"
    );
    let before = emulator.held_metric_names().await;

    // Asked for repeatedly, in the two forms a near-miss takes: a prefix of the held name
    // and a name of its own.
    for asked in ["held", "never-created.metric"] {
        let expected = expected_read_message(asked);
        for attempt in 1..=3 {
            let refused = emulator.describe_metric(DEFAULT_REGION, asked).await;
            assert_eq!(
                refused.status, 404,
                "case {asked:?} attempt {attempt}: expected 404, got {refused:?}"
            );
            assert_eq!(
                refused.message(),
                Some(expected.clone()),
                "case {asked:?} attempt {attempt}: expected {expected:?}, got {refused:?}"
            );
        }
    }

    let after = emulator.held_metric_names().await;
    assert_eq!(
        after, before,
        "a refused read must hold nothing new: expected {before:?}, got {after:?}"
    );
    assert_eq!(
        after,
        vec![held.to_string()],
        "only the created metric is held, got {after:?}"
    );
}

/// RULE: neither variable part of the sentence is regional — the same absent name is refused
/// with the same text whichever region the request is signed for.
#[tokio::test]
async fn the_refusal_sentence_is_the_same_in_every_region() {
    let emulator = Emulator::with_active_index().await;

    let asked = "regionless-metric.01";
    let expected = expected_read_message(asked);
    for region in ["us-east-1", "eu-west-3", "ap-northeast-2"] {
        let refused = emulator.describe_metric(region, asked).await;
        assert_eq!(
            refused.status, 404,
            "case {region:?}: expected 404, got {refused:?}"
        );
        assert_eq!(
            refused.error_type.as_deref(),
            Some(NOT_FOUND),
            "case {region:?}: expected {NOT_FOUND}, got {refused:?}"
        );
        assert_eq!(
            refused.message(),
            Some(expected.clone()),
            "case {region:?}: expected {expected:?}, got {refused:?}"
        );
    }
}
