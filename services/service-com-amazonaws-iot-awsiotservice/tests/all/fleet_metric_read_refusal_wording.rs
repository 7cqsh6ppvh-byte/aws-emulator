// SPDX-License-Identifier: CC0-1.0

//! WHAT `DescribeFleetMetric` SAYS when the `metricName` it was given names no fleet
//! metric this account holds, end to end over HTTP.
//!
//! Every case drives the real wire path — `MultiServiceRouter::dispatch` over a restJson1
//! request signed for the `iot` signing name — so what is asserted is the status, the
//! `x-amzn-errortype` a client resolves the error shape from, and the serialized `message`
//! member itself, not an internal function's return value.
//!
//! The rules under test:
//!
//! * the operation that REPORTS one fleet metric refuses a `metricName` the account holds
//!   no metric under with `ResourceNotFoundException` (HTTP 404) whose `message` opens by
//!   naming the refused call — its error code and the operation's name — and then states
//!   the fleet-metric family's account-qualified sentence: the fixed text is
//!   `An error occurred (ResourceNotFoundException) when calling the DescribeFleetMetric
//!   operation: FleetMetric `, the `:` between account and name and the closing
//!   ` not found.`, and the variable parts are the account the record would belong to and
//!   the name the `{metricName}` URI label carried;
//! * that opening belongs to THIS operation: the WRITE of one metric
//!   (`UpdateFleetMetric`) keeps its own sentence for the same absent metric, and no other
//!   registry family's reader gains an opening;
//! * none of it is about the request's shape: the same metric read back once it exists is
//!   served, and the refusal returns the moment the record is gone again.
//!
//! The table spans what the rule generalises over — the form and the length of the
//! `metricName` within the modelled `FleetMetricName` constraint
//! (`smithy_query(query="operation",operation="DescribeFleetMetric")`: `@length` 1..128,
//! pattern `^[a-zA-Z0-9_\-\.]+$`) and HOW the name came to be absent (never created, left
//! absent by a refused create, or created and then deleted) — rather than one recorded
//! request.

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

/// The region every request in this suite is signed for. None of the answers under test
/// is regional.
const REGION: &str = "ap-south-1";

/// The wire error shape of a fleet metric this service does not hold.
const NOT_FOUND: &str = "ResourceNotFoundException";

/// A custom field of type `Number` the account declares, so a create has a numeric field
/// to aggregate.
const NUMBER_CUSTOM_FIELD: &str = "attributes.temperature";

/// The opening `DescribeFleetMetric`'s not-found `message` carries ahead of the
/// fleet-metric family's sentence: the error code the same response carries in
/// `x-amzn-errortype`, and the name of the operation that was refused.
const REFUSED_READ_OPENING: &str =
    "An error occurred (ResourceNotFoundException) when calling the DescribeFleetMetric \
     operation: ";

/// The whole sentence `DescribeFleetMetric` refuses an absent `metricName` with.
fn expected_read_message(metric_name: &str) -> String {
    format!("{REFUSED_READ_OPENING}FleetMetric {ACCOUNT_ID}:{metric_name} not found.")
}

/// A metric name and HOW the account came to hold no metric under it.
struct Absent {
    case: &'static str,
    metric_name: String,
    /// Whether the name must be created and then deleted before the read, so the refusal
    /// is asserted for a record that once existed as well as for one that never did.
    created_then_deleted: bool,
}

/// Every row the rule must hold for: the metric names differ in length, in case and in
/// each separator the modelled pattern admits, and the ways the name is absent differ.
fn absent_names() -> Vec<Absent> {
    vec![
        Absent {
            case: "a single-character name nobody created",
            metric_name: "f".to_string(),
            created_then_deleted: false,
        },
        Absent {
            case: "a hyphenated name nobody created",
            metric_name: "sim-probe-missing".to_string(),
            created_then_deleted: false,
        },
        Absent {
            case: "a name carrying dots and an underscore",
            metric_name: "Fleet.Metric_9".to_string(),
            created_then_deleted: false,
        },
        Absent {
            case: "an all-digit name",
            metric_name: "0123456789".to_string(),
            created_then_deleted: false,
        },
        Absent {
            case: "a name at the modelled maximum length",
            metric_name: "n".repeat(128),
            created_then_deleted: false,
        },
        Absent {
            case: "a name whose metric was created and then deleted",
            metric_name: "created-then-deleted".to_string(),
            created_then_deleted: true,
        },
        Absent {
            case: "a dotted name whose metric was created and then deleted",
            metric_name: "lifecycle.metric_01".to_string(),
            created_then_deleted: true,
        },
    ]
}

/// One emulator: the shared engine plus a router with this service mounted, reached the
/// way the production router reaches it.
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

    /// An emulator whose thing index exists and has finished building, which is the state
    /// a fleet metric can be created under.
    async fn with_active_index() -> Self {
        let emulator = Self::new();
        let configured = emulator
            .call(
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
        // Finish the build the clock owes the index by moving its recorded due instant
        // into the past — the state a caller that waited out the span would find, with no
        // test waiting on the clock.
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

    async fn call(&self, method: &str, path: &str, body: Option<&Value>) -> Reply {
        let host = format!("iot.{REGION}.amazonaws.com");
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
                    "AWS4-HMAC-SHA256 Credential=AKIDTESTIOT/20260101/{REGION}/iot/aws4_request, \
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
            .map(str::to_string);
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
    async fn describe_metric(&self, metric_name: &str) -> Reply {
        self.call("GET", &format!("/fleet-metric/{metric_name}"), None)
            .await
    }

    /// `UpdateFleetMetric` — `PATCH /fleet-metric/{metricName}`, whose `indexName` is
    /// `@required`.
    async fn update_metric(&self, metric_name: &str) -> Reply {
        self.call(
            "PATCH",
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

    /// `DeleteFleetMetric` — `DELETE /fleet-metric/{metricName}`.
    async fn delete_metric(&self, metric_name: &str) -> Reply {
        self.call("DELETE", &format!("/fleet-metric/{metric_name}"), None)
            .await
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
}

/// RULE: `DescribeFleetMetric` refuses a `metricName` the account holds no metric under
/// with 404 / `ResourceNotFoundException` whose `message` is the opening that names the
/// refused call followed by the fleet-metric family's account-qualified sentence.
#[tokio::test]
async fn a_read_of_an_absent_fleet_metric_states_the_operation_qualified_sentence() {
    let emulator = Emulator::with_active_index().await;

    for row in absent_names() {
        let name = row.metric_name.as_str();
        if row.created_then_deleted {
            let created = emulator.create_metric(name).await;
            assert_eq!(
                created.status, 200,
                "case {:?}: the metric must be creatable, got {created:?}",
                row.case
            );
            let served = emulator.describe_metric(name).await;
            assert_eq!(
                served.status, 200,
                "case {:?}: the read is served while the metric exists, got {served:?}",
                row.case
            );
            assert_eq!(
                served.message(),
                None,
                "case {:?}: a served read carries no message, got {served:?}",
                row.case
            );
            let deleted = emulator.delete_metric(name).await;
            assert_eq!(
                deleted.status, 200,
                "case {:?}: the metric must be deletable, got {deleted:?}",
                row.case
            );
        }

        let refused = emulator.describe_metric(name).await;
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
        let expected = expected_read_message(name);
        assert_eq!(
            refused.message(),
            Some(expected.clone()),
            "case {:?}: expected {expected:?}, got {refused:?}",
            row.case
        );
    }
}

/// RULE: a create the service refuses leaves no metric behind, so the read of that name
/// states the same refusal — the sentence is about the account's state, not about how the
/// name came to be absent.
#[tokio::test]
async fn a_name_left_absent_by_a_refused_create_is_read_in_the_same_wording() {
    let emulator = Emulator::with_active_index().await;

    // Each body is refused for its own reason, so the rule is checked over more than one
    // way of failing to create: an aggregation the field's type does not admit, and a
    // `period` that is no whole number of minutes (modelled range 60..86400).
    for (case, metric_name, body) in [
        (
            "an arithmetic statistic over a managed textual field",
            "refused-aggregation",
            json!({
                "queryString": "thingName:*",
                "aggregationType": { "name": "Statistics", "values": ["average"] },
                "aggregationField": "thingName",
                "period": 60,
                "indexName": THING_INDEX_NAME,
            }),
        ),
        (
            "a period that is not a whole number of minutes",
            "refused.period_01",
            json!({
                "queryString": "thingName:*",
                "aggregationType": { "name": "Statistics", "values": ["count"] },
                "aggregationField": NUMBER_CUSTOM_FIELD,
                "period": 90,
                "indexName": THING_INDEX_NAME,
            }),
        ),
    ] {
        let refused_create = emulator
            .call("PUT", &format!("/fleet-metric/{metric_name}"), Some(&body))
            .await;
        assert_eq!(
            refused_create.status, 400,
            "case {case:?}: the create is refused 400, got {refused_create:?}"
        );

        let refused_read = emulator.describe_metric(metric_name).await;
        let expected = expected_read_message(metric_name);
        assert_eq!(
            refused_read.status, 404,
            "case {case:?}: a refused create leaves no metric to read, got {refused_read:?}"
        );
        assert_eq!(
            refused_read.message(),
            Some(expected.clone()),
            "case {case:?}: expected {expected:?}, got {refused_read:?}"
        );
    }
}

/// RULE: the opening belongs to the operation that states it — the WRITE of one fleet
/// metric and the reader of another registry family each keep their own sentence for a
/// resource the account does not hold.
#[tokio::test]
async fn the_other_planes_keep_their_own_sentence_for_the_same_absent_metric() {
    let emulator = Emulator::with_active_index().await;

    for metric_name in ["absent-metric", "Absent.Metric_2", &"m".repeat(128)] {
        // The WRITE half of the fleet-metric family states the name alone.
        let written = emulator.update_metric(metric_name).await;
        assert_eq!(
            written.status, 404,
            "case {metric_name:?}: the write of an absent metric is refused 404, got {written:?}"
        );
        let write_expected = format!("FleetMetric {metric_name} doesn't exist");
        assert_eq!(
            written.message(),
            Some(write_expected.clone()),
            "case {metric_name:?}: expected {write_expected:?}, got {written:?}"
        );
    }

    // Another registry family's reader: `ThingGroupName` is `^[a-zA-Z0-9:_-]+$`, so this
    // name is that family's own.
    for thing_group_name in ["absent-group", "Absent_Group:2"] {
        let refused = emulator
            .call("GET", &format!("/thing-groups/{thing_group_name}"), None)
            .await;
        assert_eq!(
            refused.status, 404,
            "case {thing_group_name:?}: the group read is refused 404, got {refused:?}"
        );
        let expected = format!("ThingGroup {ACCOUNT_ID}:{thing_group_name} not found.");
        assert_eq!(
            refused.message(),
            Some(expected.clone()),
            "case {thing_group_name:?}: expected {expected:?}, got {refused:?}"
        );
    }
}
