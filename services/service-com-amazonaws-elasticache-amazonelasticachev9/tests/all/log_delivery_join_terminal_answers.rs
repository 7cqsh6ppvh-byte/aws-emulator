// SPDX-License-Identifier: CC0-1.0

//! What a client that POLLS a cache's log-delivery flow observes at every arm of it: a
//! terminal answer, reached without any call but the read itself.
//!
//! RULE: every status member of a cache's log-delivery flow leaves the transient value the
//! call that started it answered and reaches a TERMINAL one on the service's own clock — the
//! cache's `CacheClusterStatus` (`creating` then `available`, and never left transient by a
//! change confined to the log-delivery configurations) and each
//! `LogDeliveryConfiguration$Status` (`enabling` for a log type newly asked for, `modifying`
//! for one already configured, `disabling` for one asked for no longer, settling `active` or,
//! for a withdrawal, leaving the cache's list) — so a client whose only call is
//! `DescribeCacheClusters` converges at every arm instead of polling a value that never
//! settles. The reply that reports the cache `available` carries, with
//! `ShowCacheNodeInfo=true`, the node `Endpoint` that client needs to reach the cache
//! (`Endpoint`: "represents the information required for client programs to connect to a cache
//! node"), and a log-delivery change leaves that endpoint where it was: the same address and
//! port across every arm.
//!
//! So the arms of a delivery flow are each independently observable. A client that turns a
//! delivery on, re-points it, turns it off and asks for it again can tell "still being set
//! up" from "carrying" from "gone" at every step — the distinction the enabled, disabled and
//! re-enabled arms of such a flow rest on — rather than spending its own timeout on a status
//! that never reaches a terminal value.
//!
//! The rows span what the rule generalises over: the ARM the client is waiting on (a delivery
//! newly asked for by the create, a settled one re-pointed, one asked for no longer, one asked
//! for again) and the LOG TYPE the configuration names
//! (`smithy_query(query="shape",shape="LogType")`: `slow-log | engine-log`), driven over a
//! destination this service resolves nothing against (`kinesis-firehose`), so what is under
//! test is the convergence of the statuses rather than the resolution of a destination.
//!
//! What the suites beside this one pin: `log_delivery_withdrawal_window` the transient status
//! each KIND of change puts a configuration in, `cache_slow_log` what the engine records and
//! renders, and — across services, where the destination and the delivered records live —
//! `core/router/tests/all/elasticache_slow_log_delivery_to_cloudwatch_logs.rs`,
//! `elasticache_log_delivery_destination_resolution.rs` and
//! `elasticache_slow_log_arms_from_an_in_vpc_client.rs`.
//!
//! What is new here is the POLLING CLIENT's vantage point: that one reply carries the cache's
//! own terminal status, the configuration's and the node endpoint together, and that the
//! endpoint survives every arm. The transient status each change answers is re-checked from
//! that vantage point deliberately — it is the value the client polls OUT of, so an arm whose
//! transient half were wrong would make the terminal half meaningless — rather than taken on
//! trust from the sibling suite. The request builder and the reply projector below stay local
//! to this suite for the same reason the sibling's are local to it: each spans its own
//! destination axis (a stream per arm here, a log group there), and neither is the shape every
//! suite of the crate sends.

use crate::harness::{
    assert_own_endpoint, cluster_create_params, params, poll_until, Emulator, Reply, REGION,
};

/// The engine the clusters of this suite run, which is one whose caches carry a slow log.
const ENGINE: &str = "redis";

/// The `CacheClusterStatus` a create answers with, and the one the clock owes it.
const CREATING: &str = "creating";
/// See [`CREATING`].
const AVAILABLE: &str = "available";

/// Every value `LogDeliveryConfiguration$Status` takes
/// (`smithy_query(query="shape",shape="LogDeliveryConfigurationStatus")`), so a status this
/// suite reads is checked against the modelled set rather than only against the one value the
/// arm expects.
const STATUS_VALUES: [&str; 5] = ["active", "enabling", "modifying", "disabling", "error"];

/// The transient statuses the three kinds of change put a configuration in, and the settled
/// one a configuration that is carrying logs reports.
const ENABLING: &str = "enabling";
/// See [`ENABLING`].
const MODIFYING: &str = "modifying";
/// See [`ENABLING`].
const DISABLING: &str = "disabling";
/// See [`ENABLING`].
const ACTIVE: &str = "active";

/// The `DestinationType` of the configurations here: a Kinesis Data Firehose delivery stream,
/// which this service holds no view of, so a configuration naming one settles with no
/// destination to resolve — where a configuration settles by RESOLVING a CloudWatch Logs group
/// is the cross-service suite's.
const FIREHOSE: &str = "kinesis-firehose";

/// The two delivery streams the arms point a configuration at, so re-pointing one is a change
/// to the destination rather than the same request sent twice.
const FIRST_STREAM: &str = "ldj-first-stream";
/// See [`FIRST_STREAM`].
const SECOND_STREAM: &str = "ldj-second-stream";

/// The `LogFormat` every configuration here asks for.
const JSON: &str = "json";

/// The log types `LogDeliveryConfigurationRequest$LogType` takes
/// (`smithy_query(query="shape",shape="LogType")`).
const LOG_TYPES: [&str; 2] = ["slow-log", "engine-log"];

/// The form pairs of ONE `LogDeliveryConfigurationRequest`: the log type, and the delivery
/// stream it asks that log type to be delivered to — `None` to ask for it to be delivered no
/// longer, which is what `Enabled: false` says.
fn delivery(log_type: &str, stream: Option<&str>) -> Vec<(String, String)> {
    let prefix = "LogDeliveryConfigurations.LogDeliveryConfigurationRequest.1";
    let mut pairs = vec![
        (format!("{prefix}.LogType"), log_type.to_string()),
        (format!("{prefix}.Enabled"), stream.is_some().to_string()),
    ];
    if let Some(stream) = stream {
        pairs.extend([
            (format!("{prefix}.DestinationType"), FIREHOSE.to_string()),
            (
                format!("{prefix}.DestinationDetails.KinesisFirehoseDetails.DeliveryStream"),
                stream.to_string(),
            ),
            (format!("{prefix}.LogFormat"), JSON.to_string()),
        ]);
    }
    pairs
}

/// The one log-delivery configuration a reply reports, as a client reads it: its status, the
/// destination it carries and the format it is rendered in — `None` for a cache that reports
/// no configuration at all.
///
/// Every cluster of this suite holds a configuration for ONE log type at a time, so the
/// members a reply carries belong to that one configuration.
fn configuration(reply: &Reply, case: &str) -> Option<(String, String, String, String)> {
    let log_type = reply.text("LogDeliveryConfiguration/LogType")?;
    let status = reply
        .text("LogDeliveryConfiguration/Status")
        .unwrap_or_default();
    assert!(
        STATUS_VALUES.contains(&status),
        "case {case:?}: a configuration's status must be one of {STATUS_VALUES:?}, got {}",
        reply.body
    );
    Some((
        log_type.to_string(),
        status.to_string(),
        reply
            .text("LogDeliveryConfiguration/DestinationDetails/KinesisFirehoseDetails/DeliveryStream")
            .unwrap_or_default()
            .to_string(),
        reply
            .text("LogDeliveryConfiguration/LogFormat")
            .unwrap_or_default()
            .to_string(),
    ))
}

/// The node endpoint a single-node cluster publishes, which is what the client reads for the
/// data-plane arm of the flow.
///
/// That it is an endpoint of this emulator's OWN — a host it answers on and a port the core
/// assigned — is the harness's one reading of that question
/// ([`crate::harness::assert_own_endpoint`]), so this suite adds only the projection the arms
/// compare across one another.
fn node_endpoint(reply: &Reply, case: &str) -> (String, String) {
    let nodes = reply.all("CacheNodes/CacheNode/CacheNodeId");
    assert_eq!(
        nodes.len(),
        1,
        "case {case:?}: a cache of one node must report exactly one node, got {}",
        reply.body
    );
    let address = reply
        .text("CacheNodes/CacheNode/Endpoint/Address")
        .unwrap_or_default()
        .to_string();
    let port = reply.text("CacheNodes/CacheNode/Endpoint/Port");
    assert_own_endpoint(case, "the node's endpoint", &address, port);
    (address, port.unwrap_or_default().to_string())
}

/// Poll `DescribeCacheClusters` — the client's only call — until the cache reports
/// `available` AND its configuration for `log_type` has reached `settles_at`, which is `None`
/// where what the clock owes the configuration is to take it out of the cache's list.
async fn awaited(
    emulator: &Emulator,
    case: &str,
    cluster: &str,
    log_type: &str,
    settles_at: Option<&str>,
) -> Reply {
    let waiting_for = match settles_at {
        Some(status) => format!("the cache {AVAILABLE} with its {log_type} delivery {status}"),
        None => format!("the cache {AVAILABLE} carrying no {log_type} delivery at all"),
    };
    let settled = poll_until(
        emulator,
        REGION,
        case,
        &waiting_for,
        "DescribeCacheClusters",
        &params(&[
            ("CacheClusterId", cluster),
            ("ShowCacheNodeInfo", "true"),
        ]),
        |reply| {
            if reply.text("CacheCluster/CacheClusterStatus") != Some(AVAILABLE) {
                return false;
            }
            match (settles_at, reply.text("LogDeliveryConfiguration/Status")) {
                (Some(status), reported) => reported == Some(status),
                (None, reported) => reported.is_none(),
            }
        },
    )
    .await;
    if settles_at.is_none() {
        assert!(
            configuration(&settled, case).is_none(),
            "case {case:?}: a withdrawn delivery leaves the cache's list, got {}",
            settled.body
        );
    }
    settled
}

/// One arm of the flow: the change that starts it, the transient status the call that made it
/// must report, and what the clock then owes the configuration.
struct Arm {
    case: &'static str,
    /// The delivery stream the arm asks the log type to be delivered to, and `None` for the
    /// arm that asks for it to be delivered no longer.
    asks_for: Option<&'static str>,
    /// The `LogDeliveryConfiguration$Status` the call that made the change must report.
    transient: &'static str,
    /// The destination that call must report the configuration carrying — for a withdrawal,
    /// the one it was delivering to.
    reports_stream: &'static str,
    /// The status the clock owes it, and `None` where what it owes is the configuration's
    /// removal from the cache's list.
    settles_at: Option<&'static str>,
}

/// The arms a client drives after the create, in order.
const ARMS: [Arm; 3] = [
    Arm {
        case: "a settled delivery re-pointed",
        asks_for: Some(SECOND_STREAM),
        transient: MODIFYING,
        reports_stream: SECOND_STREAM,
        settles_at: Some(ACTIVE),
    },
    Arm {
        case: "a delivery asked for no longer",
        asks_for: None,
        transient: DISABLING,
        reports_stream: SECOND_STREAM,
        settles_at: None,
    },
    Arm {
        case: "a delivery asked for again",
        asks_for: Some(FIRST_STREAM),
        transient: ENABLING,
        reports_stream: FIRST_STREAM,
        settles_at: Some(ACTIVE),
    },
];

#[tokio::test]
async fn every_arm_of_a_log_delivery_flow_reaches_a_terminal_answer_for_a_polling_client() {
    let emulator = Emulator::new();
    for log_type in LOG_TYPES {
        let cluster = format!("ldj-{log_type}");
        let create_arm = format!("a {log_type} delivery the create asks for");

        // THE CREATE: answered with the transient statuses a client polls out of — the cache
        // being created, and its delivery being set up.
        let mut request =
            cluster_create_params(&cluster, &[("Engine", ENGINE), ("NumCacheNodes", "1")]);
        request.extend(delivery(log_type, Some(FIRST_STREAM)));
        let created = emulator.call("CreateCacheCluster", &request).await;
        assert_eq!(
            created.status, 200,
            "case {create_arm:?}: CreateCacheCluster must be served, got {} {}",
            created.status, created.body
        );
        assert_eq!(
            (
                created.text("CacheCluster/CacheClusterId"),
                created.text("CacheCluster/CacheClusterStatus"),
            ),
            (Some(cluster.as_str()), Some(CREATING)),
            "case {create_arm:?}: the create must echo the cache it is creating, got {}",
            created.body
        );
        assert_eq!(
            configuration(&created, &create_arm),
            Some((
                log_type.to_string(),
                ENABLING.to_string(),
                FIRST_STREAM.to_string(),
                JSON.to_string(),
            )),
            "case {create_arm:?}: a delivery newly asked for is reported being set up, got {}",
            created.body
        );

        // ... and a client that polls the read alone reaches a terminal answer on both, with
        // the endpoint it needs next in the same reply.
        let settled = awaited(&emulator, &create_arm, &cluster, log_type, Some(ACTIVE)).await;
        assert_eq!(
            configuration(&settled, &create_arm),
            Some((
                log_type.to_string(),
                ACTIVE.to_string(),
                FIRST_STREAM.to_string(),
                JSON.to_string(),
            )),
            "case {create_arm:?}: the settled delivery keeps the destination asked for, got {}",
            settled.body
        );
        let endpoint = node_endpoint(&settled, &create_arm);

        // EVERY LATER ARM: the change answers its own transient status, and the same poll
        // reaches that arm's terminal answer — with the cache back to a terminal status of its
        // own and the endpoint a client already holds unmoved.
        for arm in &ARMS {
            let case = format!("{} ({log_type})", arm.case);
            let mut change = params(&[
                ("CacheClusterId", cluster.as_str()),
                ("ApplyImmediately", "true"),
            ]);
            change.extend(delivery(log_type, arm.asks_for));
            let answered = emulator.call("ModifyCacheCluster", &change).await;
            assert_eq!(
                answered.status, 200,
                "case {case:?}: ModifyCacheCluster must be served, got {} {}",
                answered.status, answered.body
            );
            assert_eq!(
                configuration(&answered, &case),
                Some((
                    log_type.to_string(),
                    arm.transient.to_string(),
                    arm.reports_stream.to_string(),
                    JSON.to_string(),
                )),
                "case {case:?}: the change must report the status it puts the delivery in, \
                 carrying the destination that delivery holds, got {}",
                answered.body
            );
            let settled = awaited(&emulator, &case, &cluster, log_type, arm.settles_at).await;
            if let Some(status) = arm.settles_at {
                assert_eq!(
                    configuration(&settled, &case),
                    Some((
                        log_type.to_string(),
                        status.to_string(),
                        arm.reports_stream.to_string(),
                        JSON.to_string(),
                    )),
                    "case {case:?}: the settled delivery keeps what the change asked for, got {}",
                    settled.body
                );
            }
            assert_eq!(
                node_endpoint(&settled, &case),
                endpoint,
                "case {case:?}: a log-delivery change must leave the cache reachable where it \
                 was published, got {}",
                settled.body
            );
        }
    }
}
