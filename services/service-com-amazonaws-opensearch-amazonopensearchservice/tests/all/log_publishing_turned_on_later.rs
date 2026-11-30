// SPDX-License-Identifier: CC0-1.0

//! What a client that PROVISIONS a domain and then turns slow-log and application-log
//! publishing on observes, driven over the real wire path: the domain is created through
//! this service's own `CreateDomain`, the readiness a client polls for is read through
//! `DescribeDomain`, publishing is turned on through `UpdateDomainConfig`, the work is done
//! through signed requests to the endpoint that read published, and the records are read back
//! through the CloudWatch Logs service's OWN `FilterLogEvents` on the same shared engine — so
//! what is asserted is what the client and the reader of the log group see.
//!
//! The rule under test: a domain converges, within the span the service owes its
//! provisioning, to a settled record a client's poll accepts — `Created` true, `Processing`
//! false, its processing status terminal and an `Endpoint` the domain's own data plane answers
//! on — and from then on the log group each of its records is delivered into is the one the
//! option IN FORCE for that record's log type names AT THE INSTANT of the work, whichever
//! call put it in force: an option turned on after the create delivers from then on, one
//! re-pointed at another group delivers there and no longer into the group it named before,
//! one turned off delivers nowhere, and a change refused for a destination that does not
//! exist leaves the options in force — and so the delivery — exactly as they were.
//!
//! The rows differ along what the rule generalises over: which log type carries the work and
//! which operation produces its record (a write, a read, a change to the indexes the cluster
//! holds), how the type came NOT to publish (no option at all, an option that is disabled, an
//! option turned off again) and how it came to publish (named on the create, turned on by a
//! later change, re-pointed by one), whether the destination the change names exists, and
//! whether the index the work touches sets a threshold the work reaches — a twin index at the
//! engine's disabled default standing beside the one at `0ms` in every round.
//!
//! The harness comes from [`super::domain_lifecycle`], the data-plane addressing from
//! [`super::domain_rest_data_plane`] and the log-group reader from
//! [`super::log_publishing_delivery`]; this suite adds no second copy of any of them.

use serde_json::{json, Value};
use service_com_amazonaws_opensearch_amazonopensearchservice::state::log_publishing::{
    INDEX_THRESHOLD_SETTING, LOG_TYPE_APPLICATION, LOG_TYPE_INDEX_SLOW, LOG_TYPE_SEARCH_SLOW,
    SEARCH_THRESHOLD_SETTING,
};
use service_com_amazonaws_opensearch_amazonopensearchservice::state::{
    PROCESSING_STATUS_ACTIVE, SETTINGS_INDEX_SECTION,
};

use super::domain_configuration_rules::assert_refusal;
use super::domain_lifecycle::{
    baseline_create, log_group_arn, settled_domain, Emulator, DEFAULT_ACCESS_KEY_ID,
};
use super::domain_rest_data_plane::rest;
use super::log_publishing_delivery::events;
use super::log_publishing_destinations::NO_SUCH_GROUP;
use super::service_software_update::message;

/// The error a change the service will not provision is refused with.
const REFUSAL: &str = "ValidationException";

/// The group the indexing slow log is published to while it publishes at all.
const INDEX_GROUP: &str = "/aws/opensearch/domains/turned-on-index-slow";

/// The group the search slow log is published to.
const SEARCH_GROUP: &str = "/aws/opensearch/domains/turned-on-search-slow";

/// The group the application log is published to.
const APPLICATION_GROUP: &str = "/aws/opensearch/domains/turned-on-application";

/// A second created group, which a later change RE-POINTS the indexing slow log at.
const MOVED_GROUP: &str = "/aws/opensearch/domains/turned-on-moved";

/// A group no `CreateLogGroup` of this suite created, so a change naming it names a
/// destination that does not exist.
const UNCREATED_GROUP: &str = "/aws/opensearch/domains/turned-on-never-created";

/// The index whose slow-log thresholds every operation reaches.
const LOGGED: &str = "logged";

/// Its twin, at the engine's documented default, which no operation reaches.
const QUIET: &str = "quiet";

/// The engine's documented default for a slow-log threshold level, which disables it.
const DISABLED_THRESHOLD: &str = "-1";

/// A threshold every operation this suite performs reaches.
const REACHED_THRESHOLD: &str = "0ms";

/// The level both twins set, of the engine's four.
const LEVEL: &str = "warn";

/// The logger the engine states a slow WRITE under, which is what a record of one names
/// itself by — so a record found in a group can be told apart from the other log type's.
const INDEXING_LOGGER: &str = "index.indexing.slowlog.index";

/// The logger it states a slow READ under, whichever phase of the search it was.
const SEARCH_LOGGER: &str = "index.search.slowlog";

/// What the cluster's application log states of an index it did not hold before.
const CREATING_INDEX: &str = "creating index";

/// The log group each log type publishes to while every type publishes: one group per type,
/// so a record delivered under the wrong log type is a failure rather than invisible.
fn destinations() -> Vec<(&'static str, &'static str)> {
    vec![
        (LOG_TYPE_INDEX_SLOW, INDEX_GROUP),
        (LOG_TYPE_SEARCH_SLOW, SEARCH_GROUP),
        (LOG_TYPE_APPLICATION, APPLICATION_GROUP),
    ]
}

/// The `LogPublishingOptions` map that publishes each pair's log type to its own group.
fn enabling(pairs: &[(&str, &str)]) -> Value {
    let mut map = ::serde_json::Map::new();
    for (log_type, group) in pairs {
        map.insert(
            (*log_type).to_string(),
            json!({
                "Enabled": true,
                "CloudWatchLogsLogGroupArn": log_group_arn(group),
            }),
        );
    }
    Value::Object(map)
}

/// The full name of a slow-log threshold setting at `LEVEL`: the setting's name below the
/// index settings section the engine reads it in.
fn threshold_setting(setting: &str) -> String {
    format!("{SETTINGS_INDEX_SECTION}.{setting}.{LEVEL}")
}

/// Both slow-log thresholds of one index set to `value`.
fn thresholds(value: &str) -> Value {
    json!({
        threshold_setting(INDEX_THRESHOLD_SETTING): value,
        threshold_setting(SEARCH_THRESHOLD_SETTING): value,
    })
}

/// What `DescribeDomain` reports `domain` publishing — absent where it publishes nothing.
async fn publishing(emulator: &Emulator, domain: &str) -> Option<Value> {
    let answer = emulator.describe(domain).await;
    assert_eq!(
        answer.status, 200,
        "case DescribeDomain({domain:?}): expected 200, got {} with {:?}",
        answer.status, answer.body
    );
    answer.body["DomainStatus"]
        .get("LogPublishingOptions")
        .cloned()
}

/// One emulator with every group above created through CloudWatch Logs itself, and a domain
/// created with `options` on the cheapest legal single-node topology, waited out to the
/// settled record a client's readiness poll accepts.
///
/// The create's configuration is the smallest one a client provisions for this surface — one
/// burstable data node, no dedicated master, no zone awareness, the smallest `gp3` volume —
/// because what the clock owes a create is a property of the create and not of the cluster it
/// names, and this is the topology a client reaching for a log-publishing domain asks for.
/// Answers the data-plane host the settled domain published.
async fn with_a_settled_domain(domain: &str, options: Value) -> (Emulator, String) {
    let emulator = Emulator::with_log_groups();
    for group in [INDEX_GROUP, SEARCH_GROUP, APPLICATION_GROUP, MOVED_GROUP] {
        emulator.created_log_group(group).await;
    }

    let mut body = baseline_create(domain);
    body["ClusterConfig"] = json!({
        "InstanceType": "t3.small.search",
        "InstanceCount": 1,
        "DedicatedMasterEnabled": false,
        "ZoneAwarenessEnabled": false,
    });
    body["EBSOptions"] = json!({ "EBSEnabled": true, "VolumeType": "gp3", "VolumeSize": 10 });
    // The data-plane work below is signed by this emulator's own credential, so the domain's
    // access policy has to admit it: the baseline body carries a policy with no statement at
    // all, which admits nothing.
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
    body["LogPublishingOptions"] = options;

    let created = emulator.create(body).await;
    assert_eq!(
        created.status, 200,
        "case CreateDomain({domain:?}): expected 200, got {} with {:?}",
        created.status, created.body
    );

    // The readiness a client polls for, waited out by looking again for the CONDITION rather
    // than for a stretch of time.
    let status = settled_domain(&emulator, domain).await;
    assert_eq!(
        (
            status["Created"].as_bool(),
            status["Processing"].as_bool(),
            status["DomainProcessingStatus"].as_str(),
        ),
        (Some(true), Some(false), Some(PROCESSING_STATUS_ACTIVE)),
        "case DescribeDomain({domain:?}): expected the settled record a readiness poll \
         accepts, got {status:?}"
    );
    let endpoint = status["Endpoint"].as_str().unwrap_or_default().to_string();
    assert!(
        !endpoint.is_empty(),
        "case DescribeDomain({domain:?}): expected a published Endpoint, got {status:?}"
    );

    // The address a client is configured with is one it can USE: the poll a client opens with
    // on the host it read out of `DescribeDomain` is answered by the domain's own data plane.
    let health = rest(
        &emulator,
        DEFAULT_ACCESS_KEY_ID,
        &endpoint,
        "GET",
        "/_cluster/health",
        None,
    )
    .await;
    assert_eq!(
        health.status, 200,
        "case GET /_cluster/health on the published Endpoint {endpoint:?}: expected 200, got {} \
         with {:?}",
        health.status, health.body
    );
    (emulator, endpoint)
}

/// Create `index` on the domain at `host`, with both its slow-log thresholds at `threshold`.
async fn created_index(emulator: &Emulator, host: &str, index: &str, threshold: &str) {
    let created = rest(
        emulator,
        DEFAULT_ACCESS_KEY_ID,
        host,
        "PUT",
        &format!("/{index}"),
        Some(json!({ "settings": { "number_of_shards": 1, "number_of_replicas": 0 } })),
    )
    .await;
    assert_eq!(
        created.status, 200,
        "case PUT /{index}: expected 200, got {} with {:?}",
        created.status, created.body
    );
    let settings = rest(
        emulator,
        DEFAULT_ACCESS_KEY_ID,
        host,
        "PUT",
        &format!("/{index}/_settings"),
        Some(thresholds(threshold)),
    )
    .await;
    assert_eq!(
        settings.status, 200,
        "case PUT /{index}/_settings ({threshold}): expected 200, got {} with {:?}",
        settings.status, settings.body
    );
}

/// The two twins every round works on: the index whose thresholds the work reaches, and the
/// one at the engine's disabled default.
async fn created_twins(emulator: &Emulator, host: &str) {
    created_index(emulator, host, LOGGED, REACHED_THRESHOLD).await;
    created_index(emulator, host, QUIET, DISABLED_THRESHOLD).await;
}

/// One round of work on the domain at `host`: an index the cluster did not hold before — a
/// change to its own state, which its application log states — and a document written into
/// and a search of EACH twin, so every round produces work for all three log types.
async fn work(emulator: &Emulator, host: &str, round: &str) {
    let made = format!("made-{round}");
    let created = rest(
        emulator,
        DEFAULT_ACCESS_KEY_ID,
        host,
        "PUT",
        &format!("/{made}"),
        Some(json!({ "settings": { "number_of_shards": 1, "number_of_replicas": 0 } })),
    )
    .await;
    assert_eq!(
        created.status, 200,
        "case {round}: expected PUT /{made} to be served, got {} with {:?}",
        created.status, created.body
    );

    for index in [LOGGED, QUIET] {
        let written = rest(
            emulator,
            DEFAULT_ACCESS_KEY_ID,
            host,
            "PUT",
            &format!("/{index}/_doc/{round}"),
            Some(json!({ "title": "a document" })),
        )
        .await;
        assert!(
            written.status == 200 || written.status == 201,
            "case {round}: expected the write to /{index} to be served, got {} with {:?}",
            written.status,
            written.body
        );
        let searched = rest(
            emulator,
            DEFAULT_ACCESS_KEY_ID,
            host,
            "POST",
            &format!("/{index}/_search"),
            Some(json!({ "query": { "match_all": {} } })),
        )
        .await;
        assert_eq!(
            searched.status, 200,
            "case {round}: expected the search of /{index} to be served, got {} with {:?}",
            searched.status, searched.body
        );
    }
}

/// Change what `domain` publishes, asserting the change was accepted and waiting it out to
/// the settled record — so the next round of work runs with the new options in force.
async fn given_publishing(emulator: &Emulator, domain: &str, case: &str, options: &Value) {
    let answer = emulator
        .update_config(domain, json!({ "LogPublishingOptions": options.clone() }))
        .await;
    assert_eq!(
        answer.status, 200,
        "case UpdateDomainConfig({case}): expected 200, got {} with {:?}",
        answer.status, answer.body
    );
    settled_domain(emulator, domain).await;
    assert_eq!(
        publishing(emulator, domain).await,
        Some(options.clone()),
        "case DescribeDomain({case}): expected each log type echoed under its own key"
    );
}

/// The records `group` holds that name `index`.
async fn naming(emulator: &Emulator, group: &str, index: &str) -> Vec<String> {
    events(emulator, group)
        .await
        .into_iter()
        .filter(|record| record.contains(&format!("[{index}]")) || record.contains(index))
        .collect()
}

/// Assert `group` holds no record at all — what a log type the domain does not publish
/// leaves behind, however much work the domain does.
async fn assert_empty(emulator: &Emulator, group: &str, case: &str) {
    let held = events(emulator, group).await;
    assert!(
        held.is_empty(),
        "case {case}: expected {group} to hold no record, got {held:?}"
    );
}

/// RULE: a domain settles to the record a readiness poll accepts, and a log type turned on by
/// a later change delivers its own records into the group that change names from then on —
/// while the same domain delivered nothing before, including through a change refused for a
/// destination that does not exist.
#[tokio::test]
async fn publishing_turned_on_after_the_create_delivers_from_then_on() {
    let domain = "logs-turned-on";
    // Created publishing NOTHING: one log type present but DISABLED and the other two absent
    // from the map, the two forms a domain does not publish a type in.
    let disabled = json!({
        LOG_TYPE_SEARCH_SLOW: {
            "Enabled": false,
            "CloudWatchLogsLogGroupArn": log_group_arn(SEARCH_GROUP),
        },
    });
    let (emulator, host) = with_a_settled_domain(domain, disabled.clone()).await;
    created_twins(&emulator, &host).await;

    // A domain that publishes no log type delivers nothing, whatever work it does.
    work(&emulator, &host, "before").await;
    for (_, group) in destinations() {
        assert_empty(&emulator, group, "nothing published").await;
    }

    // A change whose destination names a log group that does not exist is refused where the
    // client made it, and leaves the options in force — and so the delivery — untouched.
    let case = "a destination nobody created";
    let answer = emulator
        .update_config(
            domain,
            json!({
                "LogPublishingOptions": enabling(&[(LOG_TYPE_INDEX_SLOW, UNCREATED_GROUP)]),
            }),
        )
        .await;
    assert_refusal(&answer, REFUSAL, case);
    assert_eq!(
        message(&answer, case),
        NO_SUCH_GROUP,
        "case UpdateDomainConfig({case}): expected the existence refusal, got {:?}",
        message(&answer, case)
    );
    assert_eq!(
        publishing(&emulator, domain).await,
        Some(disabled),
        "case DescribeDomain({case}): a refused change leaves the options in force as they \
         were"
    );
    let reported = publishing(&emulator, domain).await;
    assert!(
        !format!("{reported:?}").contains(UNCREATED_GROUP),
        "case DescribeDomain({case}): a refused change leaves no trace of its destination, \
         got {reported:?}"
    );
    work(&emulator, &host, "refused").await;
    for (_, group) in destinations() {
        assert_empty(&emulator, group, case).await;
    }

    // Turned on, each log type to its own group, the client's next round of work is delivered
    // — each record into the group of ITS log type and no other, and only for the twin whose
    // own threshold the work reaches.
    let enabled = enabling(&destinations());
    given_publishing(&emulator, domain, "every log type turned on", &enabled).await;
    work(&emulator, &host, "on").await;

    let indexing = events(&emulator, INDEX_GROUP).await;
    assert!(
        indexing
            .iter()
            .any(|record| record.contains(INDEXING_LOGGER) && record.contains(LOGGED)),
        "case \"the indexing log turned on\": expected the write to be stated in {INDEX_GROUP}, \
         got {indexing:?}"
    );
    assert!(
        !indexing.iter().any(|record| record.contains(SEARCH_LOGGER)),
        "case \"the indexing log turned on\": expected no read stated in {INDEX_GROUP}, got \
         {indexing:?}"
    );

    let searching = events(&emulator, SEARCH_GROUP).await;
    assert!(
        searching
            .iter()
            .any(|record| record.contains(SEARCH_LOGGER) && record.contains(LOGGED)),
        "case \"the search log turned on\": expected the read to be stated in {SEARCH_GROUP}, \
         got {searching:?}"
    );
    assert!(
        !searching
            .iter()
            .any(|record| record.contains(INDEXING_LOGGER)),
        "case \"the search log turned on\": expected no write stated in {SEARCH_GROUP}, got \
         {searching:?}"
    );

    let application = events(&emulator, APPLICATION_GROUP).await;
    assert!(
        application
            .iter()
            .any(|record| record.contains(CREATING_INDEX) && record.contains("made-on")),
        "case \"the application log turned on\": expected the index the round created to be \
         stated in {APPLICATION_GROUP}, got {application:?}"
    );
    assert!(
        !application
            .iter()
            .any(|record| record.contains(INDEXING_LOGGER) || record.contains(SEARCH_LOGGER)),
        "case \"the application log turned on\": expected no slow-log record in \
         {APPLICATION_GROUP}, got {application:?}"
    );

    // The twin at the engine's disabled default reaches no level, so neither slow-log group
    // holds a record of the work done on it.
    for group in [INDEX_GROUP, SEARCH_GROUP] {
        let quiet = naming(&emulator, group, QUIET).await;
        assert!(
            quiet.is_empty(),
            "case \"the twin at {DISABLED_THRESHOLD}\": expected no record of it in {group}, \
             got {quiet:?}"
        );
    }

    // And the work done BEFORE publishing was turned on is not delivered retroactively: the
    // indexing group holds the one write of the round that ran with the option in force.
    let writes = naming(&emulator, INDEX_GROUP, LOGGED).await;
    assert_eq!(
        writes.len(),
        1,
        "case \"work done before the change\": expected only the round run with the option in \
         force to be delivered, got {writes:?}"
    );
}

/// RULE, continued: the group a record goes to is the one the option in force names at the
/// instant of the work — so a log type re-pointed at another group delivers there and no
/// longer into the group it named before, and one turned off delivers nowhere, while a type
/// the change leaves alone keeps delivering.
#[tokio::test]
async fn a_re_pointed_option_delivers_to_its_new_group_and_a_disabled_one_to_none() {
    let domain = "logs-re-pointed";
    let (emulator, host) = with_a_settled_domain(domain, enabling(&destinations())).await;
    created_twins(&emulator, &host).await;

    work(&emulator, &host, "before").await;
    let before_indexing = events(&emulator, INDEX_GROUP).await.len();
    let before_searching = events(&emulator, SEARCH_GROUP).await.len();
    assert!(
        before_indexing > 0 && before_searching > 0,
        "case \"publishing named on the create\": expected both slow-log groups to hold the \
         round's records, got {before_indexing} and {before_searching}"
    );
    assert_empty(&emulator, MOVED_GROUP, "before the change").await;

    // The indexing log re-pointed at another group, the search log turned off, the
    // application log left exactly as it was.
    let changed = json!({
        LOG_TYPE_INDEX_SLOW: {
            "Enabled": true,
            "CloudWatchLogsLogGroupArn": log_group_arn(MOVED_GROUP),
        },
        LOG_TYPE_SEARCH_SLOW: {
            "Enabled": false,
            "CloudWatchLogsLogGroupArn": log_group_arn(SEARCH_GROUP),
        },
        LOG_TYPE_APPLICATION: {
            "Enabled": true,
            "CloudWatchLogsLogGroupArn": log_group_arn(APPLICATION_GROUP),
        },
    });
    given_publishing(&emulator, domain, "re-pointed and turned off", &changed).await;
    work(&emulator, &host, "after").await;

    let moved = events(&emulator, MOVED_GROUP).await;
    assert!(
        moved
            .iter()
            .any(|record| record.contains(INDEXING_LOGGER) && record.contains(LOGGED)),
        "case \"a re-pointed option\": expected the write to be stated in {MOVED_GROUP}, got \
         {moved:?}"
    );
    assert_eq!(
        events(&emulator, INDEX_GROUP).await.len(),
        before_indexing,
        "case \"a re-pointed option\": expected the group it named before to hold no further \
         record"
    );
    assert_eq!(
        events(&emulator, SEARCH_GROUP).await.len(),
        before_searching,
        "case \"an option turned off\": expected its group to hold no further record"
    );
    let application = events(&emulator, APPLICATION_GROUP).await;
    assert!(
        application
            .iter()
            .any(|record| record.contains(CREATING_INDEX) && record.contains("made-after")),
        "case \"an option the change leaves alone\": expected it to keep delivering, got \
         {application:?}"
    );
}
