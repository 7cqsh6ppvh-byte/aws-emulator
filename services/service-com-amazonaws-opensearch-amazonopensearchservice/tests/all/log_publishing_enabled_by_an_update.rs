// SPDX-License-Identifier: CC0-1.0

//! What configuring a log type's publishing with `UpdateDomainConfig` does to the destination
//! it names, and what the records that destination then takes LOOK like.
//!
//! The rules under test, each asserted over a table rather than one call:
//!
//! * **configuring a log type's publishing PROVES the wiring of the destination it names,
//!   whichever of the two calls that take `LogPublishingOptions` configured it**: the service
//!   opens its test streams in the group and writes its test event there
//!   ([`service_com_amazonaws_opensearch_amazonopensearchservice::state::log_probes`]), so a
//!   client that turned a log type on after the create sees the same proof as one that named
//!   it on the create — and a destination whose resource policy withholds the grant is left
//!   holding the caller's stream alone, which is what that refusal is about;
//! * **a record a domain publishes is the JSON document the engine's own layout writes**: it
//!   names which log it is (`type`), the level, the `component` that stated it, the cluster and
//!   the node it came from, the `message` that component stated and the fields that log's
//!   records carry — so a consumer of the group reads a record's fields by name rather than
//!   parsing a sentence.
//!
//! The rows differ along what those rules generalise over: how the log type came to publish
//! (named on the create, turned on by a later change), whether the destination the change names
//! admits this service, and which log type carries the work whose record's form is read.
//!
//! The harness comes from [`super::domain_lifecycle`], the data-plane addressing from
//! [`super::domain_rest_data_plane`] and the log-group reader from
//! [`super::log_publishing_delivery`]; this suite adds no second copy of any of them.

use std::time::Duration;

use serde_json::{json, Value};
use service_com_amazonaws_opensearch_amazonopensearchservice::state::log_probes::{
    CALLER_PROBE_STREAM, PROBE_MESSAGE, SERVICE_PROBE_STREAM,
};
use service_com_amazonaws_opensearch_amazonopensearchservice::state::log_publishing::{
    time_value, RECORD_TYPE_APPLICATION, RECORD_TYPE_INDEX_SLOW, RECORD_TYPE_SEARCH_SLOW,
};

use super::domain_lifecycle::{
    baseline_create, log_group_arn, settled_domain, Emulator, DEFAULT_ACCESS_KEY_ID,
};
use super::domain_rest_data_plane::{endpoint_of, rest};
use super::log_publishing_delivery::events;

/// The group a later change points the indexing slow log at.
const INDEX_GROUP: &str = "/aws/opensearch/domains/configured-index-slow";

/// The group it points the search slow log at.
const SEARCH_GROUP: &str = "/aws/opensearch/domains/configured-search-slow";

/// The group it points the application log at.
const APPLICATION_GROUP: &str = "/aws/opensearch/domains/configured-application";

/// A created group whose own resource policy grants this service NOTHING, so a change naming
/// it is refused — and is left holding the caller's probe alone.
const UNGRANTED_GROUP: &str = "/aws/opensearch/domains/configured-ungranted";

/// The index whose slow-log thresholds every operation reaches.
const LOGGED: &str = "configured";

/// The marker the written document carries, which the record of that write states as part of
/// the source it logged.
const MARKER: &str = "configured-marker";

/// The settings the index carries, as the engine names them, at a threshold every operation
/// reaches.
const INDEX_THRESHOLD: &str = "index.indexing.slowlog.threshold.index.warn";
const SEARCH_THRESHOLD: &str = "index.search.slowlog.threshold.query.warn";
const REACHED: &str = "0ms";

/// The error a change the service will not provision is refused with.
const REFUSAL_STATUS: u16 = 400;

/// The streams the service probes a destination through, and the one event each carries.
fn probe_streams() -> [&'static str; 2] {
    [CALLER_PROBE_STREAM, SERVICE_PROBE_STREAM]
}

/// Every `(stream, message)` pair `FilterLogEvents` reports for `group`.
async fn probes(emulator: &Emulator, group: &str) -> Vec<(String, String)> {
    let answer = emulator
        .logs_call("FilterLogEvents", json!({ "logGroupName": group }))
        .await;
    assert_eq!(
        answer.status, 200,
        "case FilterLogEvents({group:?}): expected 200, got {} with {:?}",
        answer.status, answer.body
    );
    answer.body["events"]
        .as_array()
        .map(|found| {
            found
                .iter()
                .map(|event| {
                    (
                        event["logStreamName"]
                            .as_str()
                            .unwrap_or_default()
                            .to_string(),
                        event["message"].as_str().unwrap_or_default().to_string(),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

/// One domain of this suite, with the four groups above created through CloudWatch Logs
/// itself — three of them granting this service delivery and one withholding it.
async fn with_groups(domain: &str) -> (Emulator, String) {
    let emulator = Emulator::with_log_groups();
    for group in [INDEX_GROUP, SEARCH_GROUP, APPLICATION_GROUP] {
        emulator.created_log_group(group).await;
    }
    emulator
        .created_log_group_without_grant(UNGRANTED_GROUP)
        .await;
    let mut body = baseline_create(domain);
    // The data-plane work below is signed by this emulator's own credential, so the domain's
    // access policy has to admit it.
    body["AccessPolicies"] = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "AWS": "*" },
            "Action": "es:ESHttp*",
            "Resource": "*",
        }],
    })
    .to_string()
    .into();
    // "All the logs are disabled by default": this domain publishes nothing until a change
    // configures a destination.
    body.as_object_mut()
        .expect("the create body is an object")
        .remove("LogPublishingOptions");
    let created = emulator.create(body).await;
    assert_eq!(
        created.status, 200,
        "setup CreateDomain({domain:?}): expected 200, got {} with {:?}",
        created.status, created.body
    );
    settled_domain(&emulator, domain).await;
    let host = endpoint_of(&emulator, domain);
    (emulator, host)
}

/// The `LogPublishingOptions` map that publishes each pair's log type to its own group.
fn enabling(pairs: &[(&str, &str)]) -> Value {
    let mut map = ::serde_json::Map::new();
    for (log_type, group) in pairs {
        map.insert(
            (*log_type).to_string(),
            json!({ "Enabled": true, "CloudWatchLogsLogGroupArn": log_group_arn(group) }),
        );
    }
    Value::Object(map)
}

/// RULE: the duration a slow-log record states is spelled as the engine spells one — the
/// largest unit the duration reaches at least one of, with at most one decimal place and no
/// trailing zero — so a reader of the group reads `took` the way it reads the engine's own.
///
/// The rows span every unit a duration can be stated in, both sides of each unit's boundary,
/// a value that rounds and the two edges: no length at all, and a length shorter than the
/// smallest unit the engine names. No operation of this emulator takes long enough to produce
/// the larger ones, which is why the reading is driven directly.
#[test]
fn a_stated_duration_is_spelled_as_the_engine_spells_one() {
    let rows: &[(&str, Duration, &str)] = &[
        ("no length at all", Duration::ZERO, "0s"),
        (
            "shorter than the smallest unit the engine names",
            Duration::from_nanos(640),
            "640nanos",
        ),
        ("one microsecond", Duration::from_nanos(1_000), "1micros"),
        ("a fraction of a millisecond", Duration::from_nanos(415_300), "415.3micros"),
        ("one millisecond", Duration::from_millis(1), "1ms"),
        ("a fraction of a second", Duration::from_micros(10_260), "10.3ms"),
        ("one second", Duration::from_secs(1), "1s"),
        ("a fraction of a minute", Duration::from_millis(1_300), "1.3s"),
        ("one minute", Duration::from_secs(60), "1m"),
        ("a fraction of an hour", Duration::from_secs(90), "1.5m"),
        ("one hour", Duration::from_secs(3_600), "1h"),
        ("a fraction of a day", Duration::from_secs(5_400), "1.5h"),
        ("one day", Duration::from_secs(86_400), "1d"),
        ("more than a day", Duration::from_secs(129_600), "1.5d"),
    ];
    for (case, took, expected) in rows {
        let stated = time_value(*took);
        assert_eq!(
            stated, *expected,
            "case {case:?}: expected {took:?} to be stated as {expected:?}, got {stated:?}"
        );
    }
}

#[tokio::test]
async fn a_change_that_configures_a_destination_proves_its_wiring() {
    let domain = "configured-destinations";
    let (emulator, _host) = with_groups(domain).await;

    // No destination has been configured, so no group holds a probe of any kind.
    for group in [INDEX_GROUP, SEARCH_GROUP, APPLICATION_GROUP, UNGRANTED_GROUP] {
        assert!(
            probes(&emulator, group).await.is_empty(),
            "case \"before any destination is configured\": expected {group} to be untouched, \
             got {:?}",
            probes(&emulator, group).await
        );
    }

    // A change naming a destination whose policy withholds the grant is refused — and the
    // destination it resolved is left holding the CALLER's probe alone, which is what that
    // refusal is about.
    let refused = emulator
        .update_config(
            domain,
            json!({ "LogPublishingOptions": enabling(&[("INDEX_SLOW_LOGS", UNGRANTED_GROUP)]) }),
        )
        .await;
    assert_eq!(
        refused.status, REFUSAL_STATUS,
        "case \"a destination that withholds the grant\": expected {REFUSAL_STATUS}, got {} \
         with {:?}",
        refused.status, refused.body
    );
    let left = probes(&emulator, UNGRANTED_GROUP).await;
    assert_eq!(
        left,
        vec![(CALLER_PROBE_STREAM.to_string(), PROBE_MESSAGE.to_string())],
        "case \"a destination that withholds the grant\": expected the caller's probe alone, \
         got {left:?}"
    );

    // A DRY RUN configures no destination, so it probes none: the group a dry run names is
    // left exactly as it was, whether the destination admits this service or withholds it.
    for (case, group) in [
        ("a dry run naming the ungranted destination", UNGRANTED_GROUP),
        ("a dry run naming a granted destination", INDEX_GROUP),
    ] {
        let before = probes(&emulator, group).await;
        let dry = emulator
            .update_config(
                domain,
                json!({
                    "DryRun": true,
                    "LogPublishingOptions": enabling(&[("INDEX_SLOW_LOGS", group)]),
                }),
            )
            .await;
        assert!(
            dry.status == 200 || dry.status == REFUSAL_STATUS,
            "case {case:?}: expected the dry run to be answered, got {} with {:?}",
            dry.status,
            dry.body
        );
        assert_eq!(
            probes(&emulator, group).await,
            before,
            "case {case:?}: expected {group} to be left as it was, since a dry run configures \
             no destination"
        );
    }

    // The change that IS accepted probes every destination it configured, through both
    // streams, with the one test event each carries.
    let updated = emulator
        .update_config(
            domain,
            json!({
                "LogPublishingOptions": enabling(&[
                    ("INDEX_SLOW_LOGS", INDEX_GROUP),
                    ("SEARCH_SLOW_LOGS", SEARCH_GROUP),
                    ("ES_APPLICATION_LOGS", APPLICATION_GROUP),
                ]),
            }),
        )
        .await;
    assert_eq!(
        updated.status, 200,
        "case \"the destinations a change configures\": expected 200, got {} with {:?}",
        updated.status, updated.body
    );
    for group in [INDEX_GROUP, SEARCH_GROUP, APPLICATION_GROUP] {
        let found = probes(&emulator, group).await;
        for stream in probe_streams() {
            assert!(
                found
                    .iter()
                    .any(|(written, message)| written == stream && message == PROBE_MESSAGE),
                "case \"the destination {group} a change configured\": expected the service's \
                 test event in {stream}, got {found:?}"
            );
        }
    }

    // The proof a reader finds is ONE test event per probe stream, not one per call that
    // configured the destination: the same change again adds nothing.
    let before = probes(&emulator, INDEX_GROUP).await;
    settled_domain(&emulator, domain).await;
    let again = emulator
        .update_config(
            domain,
            json!({ "LogPublishingOptions": enabling(&[("INDEX_SLOW_LOGS", INDEX_GROUP)]) }),
        )
        .await;
    assert_eq!(
        again.status, 200,
        "case \"the same destination configured again\": expected 200, got {} with {:?}",
        again.status, again.body
    );
    assert_eq!(
        probes(&emulator, INDEX_GROUP).await,
        before,
        "case \"the same destination configured again\": expected the group to hold the probe \
         it already held"
    );
}

/// One row of the record-form table: the work a client does, and the log the record of it
/// belongs to.
struct Form {
    case: &'static str,
    method: &'static str,
    path: String,
    body: Option<Value>,
    status: u16,
    group: &'static str,
    /// The `type` the engine's layout gives that log, and the `component` that stated it.
    record_type: &'static str,
    component: &'static str,
    level: &'static str,
    /// Whether a record of this log states how long the work took.
    times_the_work: bool,
}

#[tokio::test]
async fn every_published_record_is_the_document_the_engines_layout_writes() {
    let domain = "configured-record-form";
    let (emulator, host) = with_groups(domain).await;
    let updated = emulator
        .update_config(
            domain,
            json!({
                "LogPublishingOptions": enabling(&[
                    ("INDEX_SLOW_LOGS", INDEX_GROUP),
                    ("SEARCH_SLOW_LOGS", SEARCH_GROUP),
                    ("ES_APPLICATION_LOGS", APPLICATION_GROUP),
                ]),
            }),
        )
        .await;
    assert_eq!(
        updated.status, 200,
        "setup UpdateDomainConfig({domain:?}): expected 200, got {} with {:?}",
        updated.status, updated.body
    );
    let created = rest(
        &emulator,
        DEFAULT_ACCESS_KEY_ID,
        &host,
        "PUT",
        &format!("/{LOGGED}"),
        Some(json!({
            "settings": {
                "number_of_shards": 1,
                INDEX_THRESHOLD: REACHED,
                SEARCH_THRESHOLD: REACHED,
            },
        })),
    )
    .await;
    assert_eq!(
        created.status, 200,
        "setup PUT /{LOGGED}: expected 200, got {} with {:?}",
        created.status, created.body
    );

    let rows = vec![
        Form {
            case: "a write the index's own threshold makes slow",
            method: "PUT",
            path: format!("/{LOGGED}/_doc/marked?refresh=true"),
            body: Some(json!({ "marker": MARKER })),
            status: 201,
            group: INDEX_GROUP,
            record_type: RECORD_TYPE_INDEX_SLOW,
            component: "i.i.s.index",
            level: "WARN",
            times_the_work: true,
        },
        Form {
            case: "a read the index's own threshold makes slow",
            method: "POST",
            path: format!("/{LOGGED}/_search"),
            body: Some(json!({ "query": { "match_all": {} } })),
            status: 200,
            group: SEARCH_GROUP,
            record_type: RECORD_TYPE_SEARCH_SLOW,
            component: "i.s.s.query",
            level: "WARN",
            times_the_work: true,
        },
        Form {
            case: "a change to the indexes the cluster holds",
            method: "PUT",
            path: format!("/{LOGGED}/_settings"),
            body: Some(json!({ "index.number_of_replicas": "0" })),
            status: 200,
            group: APPLICATION_GROUP,
            record_type: RECORD_TYPE_APPLICATION,
            component: "o.o.c.m.MetadataUpdateSettingsService",
            level: "INFO",
            times_the_work: false,
        },
    ];

    for row in rows {
        let before = events(&emulator, row.group).await.len();
        let answer = rest(
            &emulator,
            DEFAULT_ACCESS_KEY_ID,
            &host,
            row.method,
            &row.path,
            row.body.clone(),
        )
        .await;
        assert_eq!(
            answer.status, row.status,
            "case {:?}: expected {}, got {} with {:?}",
            row.case, row.status, answer.status, answer.body
        );
        let after = events(&emulator, row.group).await;
        let produced = &after[before.min(after.len())..];
        assert_eq!(
            produced.len(),
            1,
            "case {:?}: expected one record in {}, got {produced:?}",
            row.case,
            row.group
        );
        let record: Value = serde_json::from_str(&produced[0]).unwrap_or_else(|_| {
            panic!(
                "case {:?}: every record a domain publishes is a JSON document, got {:?}",
                row.case, produced[0]
            )
        });
        assert_eq!(
            (
                record["type"].as_str(),
                record["component"].as_str(),
                record["level"].as_str(),
                record["cluster.name"].as_str(),
                record["node.name"].as_str().is_some_and(|node| !node.is_empty()),
                record["node.id"].as_str() == record["node.name"].as_str(),
                record["timestamp"].as_str().is_some_and(|at| !at.is_empty()),
                record["message"]
                    .as_str()
                    .is_some_and(|message| message.contains(LOGGED)),
            ),
            (
                Some(row.record_type),
                Some(row.component),
                Some(row.level),
                Some(format!("{}:{domain}", ::engine::EMULATOR_ACCOUNT_ID).as_str()),
                true,
                true,
                true,
                true,
            ),
            "case {:?}: expected the {} record of this cluster, got {record}",
            row.case,
            row.record_type
        );
        assert_eq!(
            record["took"].as_str().is_some() && record["took_millis"].as_str().is_some(),
            row.times_the_work,
            "case {:?}: expected how long the work took on a slow-log record only, got {record}",
            row.case
        );
    }
}
