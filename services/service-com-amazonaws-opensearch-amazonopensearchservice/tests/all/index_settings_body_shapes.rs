// SPDX-License-Identifier: CC0-1.0

//! The SHAPE a client writes an index's settings in through the update-settings API, and
//! that the settings it names take effect whichever shape carried them.
//!
//! The rule under test: **an update of an index's settings applies the settings the request's
//! body names — the body's own `settings` member where it carries one as an object, and the
//! body itself otherwise — so a client that wraps its settings in `settings` (the shape every
//! other settings-bearing body carries them in, and the shape a settings READ answers with)
//! writes the same settings as one that names them at the top level.** The cluster's own
//! update-settings request takes that wrapper off before it reads a single name, which is why
//! both shapes name one setting; the names inside either shape are read in the flattened and
//! the expanded form alike, with or without the `index.` prefix an index setting's full name
//! carries.
//!
//! Why it matters beyond the read-back: a setting stored where no reader of that setting looks
//! leaves the index behaving as though it had never been given it, while the update answers
//! `acknowledged`. The rows therefore assert the EFFECT as well as the echo, through the
//! setting whose whole purpose is to make the cluster do something later — the indexing
//! slow-log threshold, which decides whether a write is published into the log group the
//! domain's `INDEX_SLOW_LOGS` option names. A threshold a client wrote and the cluster stored
//! out of reach is an empty log group for ever, with the control plane reporting the
//! publishing as enabled.
//!
//! The rows differ along what the rule generalises over: whether the body is wrapped in
//! `settings` or not, and whether the names inside it are flattened with the `index.` prefix,
//! flattened below the index section, or expanded into the `index` section — and, in the
//! second test, the VALUE the threshold is given, which is the engine's documented disabled
//! default rather than a duration every write reaches.

use serde_json::{json, Value};

use super::domain_lifecycle::{baseline_create, log_group_arn, settled_domain, Emulator};
use super::domain_rest_data_plane::{endpoint_of, rest};
use super::log_publishing_delivery::events;

/// The log group the domain under test publishes its indexing slow log to.
const GROUP: &str = "/aws/opensearch/settings-shapes/index-slow";

/// The domain every row works on.
const DOMAIN: &str = "settings-shapes";

/// The indexing slow-log threshold setting, as the engine names it below `index.`: the
/// setting the rows write, and the one whose effect they then observe.
const THRESHOLD: &str = "indexing.slowlog.threshold.index.warn";

/// A duration every write of this emulator reaches, and the engine's documented default for
/// the level, which disables it (`index.indexing.slowlog.threshold.index.warn`: "Default: -1").
const REACHED: &str = "0ms";
const DISABLED: &str = "-1";

/// The access key id every request of this suite is signed with.
use super::domain_lifecycle::DEFAULT_ACCESS_KEY_ID as KEY;

/// One row: a body shape, and the index it is written to.
struct Row {
    case: &'static str,
    index: &'static str,
    /// The body the update carries, built around the value the threshold is given.
    body: fn(&str) -> Value,
}

/// The table: the shapes a client writes one setting in. Every row names the SAME setting,
/// so what differs between them is only the shape that carried it.
const ROWS: &[Row] = &[
    Row {
        case: "the settings at the top level, flattened with the index prefix",
        index: "shape-flat-prefixed",
        body: |value| json!({ format!("index.{THRESHOLD}"): value, "index.number_of_replicas": "0" }),
    },
    Row {
        case: "the settings at the top level, flattened below the index section",
        index: "shape-flat-bare",
        body: |value| json!({ THRESHOLD: value, "number_of_replicas": "0" }),
    },
    Row {
        case: "the settings at the top level, under the index section",
        index: "shape-index-section",
        body: |value| json!({ "index": { THRESHOLD: value, "number_of_replicas": "0" } }),
    },
    Row {
        case: "wrapped in settings, flattened with the index prefix",
        index: "shape-wrapped-prefixed",
        body: |value| {
            json!({
                "settings": {
                    format!("index.{THRESHOLD}"): value,
                    "index.number_of_replicas": "0",
                },
            })
        },
    },
    Row {
        case: "wrapped in settings, flattened below the index section",
        index: "shape-wrapped-bare",
        body: |value| {
            json!({ "settings": { THRESHOLD: value, "number_of_replicas": "0" } })
        },
    },
    Row {
        case: "wrapped in settings, under the index section",
        index: "shape-wrapped-section",
        body: |value| {
            json!({
                "settings": { "index": { THRESHOLD: value, "number_of_replicas": "0" } },
            })
        },
    },
];

/// An emulator holding the granted destination group and a settled domain publishing its
/// indexing slow log into it, with every row's index created on that domain.
async fn given_domain() -> (Emulator, String) {
    let emulator = Emulator::with_log_groups();
    emulator.created_log_group(GROUP).await;
    let mut body = baseline_create(DOMAIN);
    // The data-plane requests below are signed with this emulator's own credential, so the
    // domain's access policy has to admit it; the baseline body carries one that admits
    // nothing.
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
    body["LogPublishingOptions"] = json!({
        "INDEX_SLOW_LOGS": { "Enabled": true, "CloudWatchLogsLogGroupArn": log_group_arn(GROUP) },
    });
    let created = emulator.create(body).await;
    assert_eq!(
        created.status, 200,
        "case CreateDomain({DOMAIN:?}): expected 200, got {} with {:?}",
        created.status, created.body
    );
    settled_domain(&emulator, DOMAIN).await;
    let host = endpoint_of(&emulator, DOMAIN);
    for row in ROWS {
        let answer = rest(&emulator, KEY, &host, "PUT", &format!("/{}", row.index), None).await;
        assert_eq!(
            answer.status, 200,
            "case {:?}: expected the index to be created, got {} with {:?}",
            row.case, answer.status, answer.body
        );
    }
    (emulator, host)
}

/// The settings `index` holds, as the data plane reports them in the FLAT form — the names
/// every reader of a setting looks under.
async fn reported(emulator: &Emulator, host: &str, index: &str, case: &str) -> Value {
    let answer = rest(
        emulator,
        KEY,
        host,
        "GET",
        &format!("/{index}/_settings?flat_settings=true"),
        None,
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "case {case:?}: expected 200 from the settings read, got {} with {:?}",
        answer.status, answer.body
    );
    answer.body[index]["settings"].clone()
}

/// Write `body` on `index` and assert the update was taken.
async fn written(emulator: &Emulator, host: &str, index: &str, case: &str, body: Value) {
    let answer = rest(
        emulator,
        KEY,
        host,
        "PUT",
        &format!("/{index}/_settings"),
        Some(body.clone()),
    )
    .await;
    assert_eq!(
        (answer.status, answer.body["acknowledged"].as_bool()),
        (200, Some(true)),
        "case {case:?}: expected the update of {body} to be taken, got {} with {:?}",
        answer.status,
        answer.body
    );
}

/// RULE: every shape names the same setting, so after each update the index reports that
/// setting under its own full name — and under no other — and the cluster acts on it: a
/// write into the index is published into the group the domain's `INDEX_SLOW_LOGS` option
/// names.
#[tokio::test]
async fn every_settings_body_shape_names_the_same_setting_and_takes_effect() {
    let (emulator, host) = given_domain().await;

    for row in ROWS {
        let case = row.case;
        let index = row.index;
        written(&emulator, &host, index, case, (row.body)(REACHED)).await;

        let settings = reported(&emulator, &host, index, case).await;
        assert_eq!(
            settings[format!("index.{THRESHOLD}")].as_str(),
            Some(REACHED),
            "case {case:?}: expected the threshold under its own name, got {settings}"
        );
        assert_eq!(
            settings["index.number_of_replicas"].as_str(),
            Some("0"),
            "case {case:?}: expected the replica count the same body named, got {settings}"
        );
        let stray: Vec<&String> = settings
            .as_object()
            .into_iter()
            .flatten()
            .map(|(name, _)| name)
            .filter(|name| name.contains("settings"))
            .collect();
        assert!(
            stray.is_empty(),
            "case {case:?}: the body's wrapper is not a section of the names it encloses, got \
             {stray:?} in {settings}"
        );

        // The EFFECT: with a threshold every write reaches, the write is published into the
        // group the domain's option names, which is what the stored setting is for.
        let before = events(&emulator, GROUP).await.len();
        let answer = rest(
            &emulator,
            KEY,
            &host,
            "PUT",
            &format!("/{index}/_doc/one"),
            Some(json!({ "title": "a slow document" })),
        )
        .await;
        assert_eq!(
            answer.status, 201,
            "case {case:?}: expected the document to be written, got {} with {:?}",
            answer.status, answer.body
        );
        let delivered = events(&emulator, GROUP).await;
        let produced = &delivered[before.min(delivered.len())..];
        assert!(
            produced.len() == 1
                && produced[0].contains(index)
                && produced[0].contains("\"took_millis\":"),
            "case {case:?}: expected the write to be published into {GROUP}, got {produced:?}"
        );
    }
}

/// RULE (the same reading, for the value that DISABLES the level): a wrapper is taken off
/// whatever the setting is given, so a threshold written through a wrapped body at the
/// engine's documented default is stored under its own name and makes the cluster publish
/// nothing — the index behaves exactly as one whose threshold was written at the top level.
#[tokio::test]
async fn a_wrapped_body_writes_the_disabling_value_too() {
    let (emulator, host) = given_domain().await;
    let row = &ROWS[ROWS.len() - 1];
    let case = "a disabling threshold through a wrapped body";
    written(&emulator, &host, row.index, case, (row.body)(DISABLED)).await;

    let settings = reported(&emulator, &host, row.index, case).await;
    assert_eq!(
        settings[format!("index.{THRESHOLD}")].as_str(),
        Some(DISABLED),
        "case {case:?}: expected the threshold under its own name, got {settings}"
    );

    let before = events(&emulator, GROUP).await.len();
    let answer = rest(
        &emulator,
        KEY,
        &host,
        "PUT",
        &format!("/{}/_doc/one", row.index),
        Some(json!({ "title": "a document nothing logs" })),
    )
    .await;
    assert_eq!(
        answer.status, 201,
        "case {case:?}: expected the document to be written, got {} with {:?}",
        answer.status, answer.body
    );
    let delivered = events(&emulator, GROUP).await;
    assert_eq!(
        delivered.len(),
        before,
        "case {case:?}: expected the group to take no record, got {delivered:?}"
    );
}
