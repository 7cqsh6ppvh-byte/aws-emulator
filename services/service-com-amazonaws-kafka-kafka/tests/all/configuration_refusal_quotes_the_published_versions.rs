// SPDX-License-Identifier: CC0-1.0

//! WHICH Apache Kafka versions a configuration writer's per-property refusal says
//! it checked a property name against, driven end to end over the same
//! `MultiServiceRouter` the emulator serves from (the shared `kafka_harness`).
//!
//! RULE under test: a `server.properties` key is admitted or refused by the SERVICE,
//! which checks it against the Apache Kafka versions it still OFFERS — so the
//! version list the refusal quotes ("Key checked against versions: [...]") is the
//! LIVE set the same service publishes as offered through `ListKafkaVersions`
//! (`Status` = `ACTIVE`), each version named once in published order, and never the
//! versions it has deprecated: a key is not consulted against software no cluster
//! could be given, and the only thing a caller can act on in that refusal is which
//! versions it may still target. It is the SAME list whatever the request's
//! `KafkaVersions` carried: a caller that pins one version is not told its key was
//! checked against that version alone.
//!
//! The rows differ along what the rule generalises over: what the request declares
//! (no `KafkaVersions` at all, one pinned version, several, the newest and an
//! older one), which writer stores the body (`CreateConfiguration`'s first revision
//! and `UpdateConfiguration`'s next one, whose configuration declared its own
//! versions at create time), and which key offends (one Apache Kafka does not have
//! and one Amazon MSK reserves).

use serde_json::{json, Value};

use crate::kafka_harness::{pct, Emulator, Reply};

/// A key Apache Kafka does not have, and a real broker property Amazon MSK manages
/// itself: both are keys no MSK configuration may set, so both are refused through
/// the per-property envelope.
const OFFENDING_KEYS: [(&str, &str); 2] = [("nosuchkey.at.all", "1"), ("broker.id", "7")];

/// The per-property envelope Amazon MSK refuses such a key with, for the key, the
/// value the body gave it and the versions the service says it checked.
///
/// Written out here rather than taken from the service's own renderer, so this
/// assertion cannot agree with a renderer that is wrong: the layout — the newlines,
/// the two-space indent, the space on each side of every `:` and inside every
/// bracket pair — is part of the message.
fn unsupported_key_message(key: &str, value: &str, checked: &str) -> String {
    format!(
        "[ {{\n  \"name\" : \"{key}\",\n  \"value\" : \"{value}\",\n  \"errorMessages\" : \
         [ \"Key '{key}' is not supported by at least one Apache Kafka version. Key checked \
         against versions: [{checked}]\" ]\n}} ]"
    )
}

/// The version list a refusal's sentence quotes, read back out of `message`, or
/// `None` when the message is not that sentence at all.
fn quoted_versions(message: &str) -> Option<&str> {
    let (_, tail) = message.split_once("Key checked against versions: [")?;
    let (versions, _) = tail.split_once(']')?;
    Some(versions)
}

/// Every version `ListKafkaVersions` publishes as OFFERED, each ONCE and in
/// published order, read the way a paginating client reads the catalog: page after
/// page at two rows a page, following the token each page hands back.
///
/// A version the catalog publishes more than one row for is offered under the
/// status its LAST row carries, so each version is reduced to that one status
/// before the list is taken — which is the same reduction a client makes of the
/// published rows.
///
/// This is the list the refusals below must quote, taken from the service's own
/// published catalog rather than written out here, so the assertion is "the refusal
/// quotes the versions this service still offers" and holds whatever the catalog
/// comes to publish. The DEPRECATED versions it also publishes are what
/// [`a_deprecated_version_is_never_quoted`] pins out of the list.
async fn offered_versions(emulator: &Emulator) -> Vec<String> {
    let (offered, _) = catalog_rows(emulator).await;
    offered
}

/// The same walk, reporting BOTH halves of the catalog: the versions published as
/// offered and the versions published as deprecated, each once and in published
/// order.
async fn catalog_rows(emulator: &Emulator) -> (Vec<String>, Vec<String>) {
    let mut seen: Vec<(String, String)> = Vec::new();
    let mut token: Option<String> = None;
    // Bounded so a token that never clears fails the suite instead of looping: the
    // catalog is a constant of the service, far shorter than this many rows.
    for _ in 0..512 {
        let query = match &token {
            Some(value) => format!("?maxResults=2&nextToken={}", pct(value)),
            None => "?maxResults=2".to_string(),
        };
        let reply: Reply = emulator
            .call("GET", &format!("/v1/kafka-versions{query}"), None)
            .await;
        assert_eq!(
            reply.status, 200,
            "expected ListKafkaVersions to be served, got {} {}",
            reply.status, reply.body
        );
        for entry in reply.at("/kafkaVersions").as_array().cloned().unwrap_or_default() {
            let version = entry["version"]
                .as_str()
                .unwrap_or_else(|| panic!("a catalog row without a version: {entry}"))
                .to_string();
            let status = entry["status"]
                .as_str()
                .unwrap_or_else(|| panic!("a catalog row without a status: {entry}"))
                .to_string();
            // The LAST row published for a version carries the status it is
            // offered under, so a later row replaces an earlier one in place.
            match seen.iter_mut().find(|(held, _)| *held == version) {
                Some((_, held_status)) => *held_status = status,
                None => seen.push((version, status)),
            }
        }
        match reply.body.get("nextToken").and_then(Value::as_str) {
            Some(next) => token = Some(next.to_string()),
            None => {
                assert!(
                    !seen.is_empty(),
                    "expected the catalog to publish at least one version"
                );
                let offered = seen
                    .iter()
                    .filter(|(_, status)| status == "ACTIVE")
                    .map(|(version, _)| version.clone())
                    .collect();
                let deprecated = seen
                    .iter()
                    .filter(|(_, status)| status != "ACTIVE")
                    .map(|(version, _)| version.clone())
                    .collect();
                return (offered, deprecated);
            }
        }
    }
    panic!("the catalog walk did not end");
}

/// A `CreateConfiguration` body for `name` declaring `versions` (omitting the
/// member where the row names none) and carrying `body` as its `server.properties`.
fn create_body(name: &str, versions: Option<&[&str]>, body: &[u8]) -> Value {
    let mut request = json!({
        "name": name,
        "serverProperties": ::aws_smithy_types::base64::encode(body),
    });
    if let Some(versions) = versions {
        request["kafkaVersions"] = json!(versions);
    }
    request
}

/// RULE: the version list the refusal quotes is the set the service still offers,
/// each version once in published order — whatever the request declared.
#[tokio::test]
async fn the_refusal_quotes_the_offered_versions_whatever_the_request_declared() {
    let emulator = Emulator::new();
    let published = offered_versions(&emulator).await.join(", ");

    // `(case, the KafkaVersions the request declares)`: the member omitted, one
    // version pinned, two pinned, and the newest the catalog publishes.
    let declarations: Vec<(&str, Option<Vec<&str>>)> = vec![
        ("no kafkaVersions at all", None),
        ("one pinned version", Some(vec!["3.6.0"])),
        ("another pinned version", Some(vec!["3.9.x"])),
        ("two pinned versions", Some(vec!["3.7.x", "3.9.x"])),
    ];

    for (case, versions) in &declarations {
        for (key, value) in OFFENDING_KEYS {
            let name = format!(
                "checked-{}-{}",
                key.replace('.', "-"),
                case.replace(' ', "-")
            );
            let reply = emulator
                .call(
                    "POST",
                    "/v1/configurations",
                    Some(create_body(
                        &name,
                        versions.as_deref(),
                        format!("{key}={value}\n").as_bytes(),
                    )),
                )
                .await;
            assert_eq!(
                (reply.status, reply.error_code()),
                (400, "BadRequestException"),
                "case {case:?}/{key}: expected 400 BadRequestException, got {} {}",
                reply.status,
                reply.body
            );
            assert_eq!(
                reply.error_message(),
                unsupported_key_message(key, value, &published),
                "case {case:?}/{key}: expected the per-property envelope naming the offered \
                 versions, got {:?}",
                reply.error_message()
            );
            // The same list for every row: the set is the service's, so a request
            // cannot narrow or widen it.
            assert_eq!(
                quoted_versions(reply.error_message()),
                Some(published.as_str()),
                "case {case:?}/{key}: expected the quoted versions to be request-independent, \
                 got {:?}",
                reply.error_message()
            );
        }
    }
}

/// RULE: the same list, through the other writer that stores a body — a
/// configuration created FOR one pinned version is still told which versions the
/// service checked its update's keys against.
#[tokio::test]
async fn an_updates_refusal_quotes_the_same_offered_versions() {
    let emulator = Emulator::new();
    let published = offered_versions(&emulator).await.join(", ");

    // The configuration itself declares one version, so a list read off the record
    // rather than off the catalog would show up here.
    let created = emulator
        .call(
            "POST",
            "/v1/configurations",
            Some(create_body(
                "checked-versions-updated",
                Some(&["3.6.0"]),
                b"num.partitions=1\n",
            )),
        )
        .await;
    assert_eq!(
        created.status, 200,
        "expected the control configuration to be created, got {} {}",
        created.status, created.body
    );
    let arn = created
        .at("/arn")
        .as_str()
        .expect("the create reported no ARN")
        .to_string();

    for (key, value) in OFFENDING_KEYS {
        let reply = emulator
            .call(
                "PUT",
                &format!("/v1/configurations/{}", pct(&arn)),
                Some(json!({
                    "serverProperties": ::aws_smithy_types::base64::encode(
                        format!("{key}={value}\n").as_bytes(),
                    ),
                })),
            )
            .await;
        assert_eq!(
            (reply.status, reply.error_code()),
            (400, "BadRequestException"),
            "case {key}: expected 400 BadRequestException, got {} {}",
            reply.status,
            reply.body
        );
        assert_eq!(
            reply.error_message(),
            unsupported_key_message(key, value, &published),
            "case {key}: expected the per-property envelope naming the offered versions, got {:?}",
            reply.error_message()
        );
    }

    // And the refused updates appended nothing: the configuration still reports the
    // revision its create stored.
    let described = emulator.describe_configuration(&arn).await;
    assert_eq!(
        described.at("/latestRevision/revision").as_i64(),
        Some(1),
        "a refused update must append nothing, got {}",
        described.body
    );
}

/// RULE, the other half: a version the catalog publishes as DEPRECATED is not one
/// the key was checked against, so it is never quoted — while every version
/// published as offered is, including ones no row of this suite names and ones a
/// configuration may still DECLARE itself valid for.
///
/// Read off the service's own published catalog, so the assertion holds whatever
/// the catalog comes to publish: the two halves of that walk are exactly the two
/// halves of this rule.
#[tokio::test]
async fn a_deprecated_version_is_never_quoted() {
    let emulator = Emulator::new();
    let (offered, deprecated) = catalog_rows(&emulator).await;
    assert!(
        !offered.is_empty() && !deprecated.is_empty(),
        "expected the catalog to publish both offered and deprecated versions, got \
         {offered:?} / {deprecated:?}"
    );

    // Declared for a DEPRECATED version, which is a version a configuration may
    // name: what the key is checked against is the service's own live set either
    // way.
    let declared: Vec<&str> = deprecated
        .first()
        .map(|version| vec![version.as_str()])
        .unwrap_or_default();
    let reply = emulator
        .call(
            "POST",
            "/v1/configurations",
            Some(create_body(
                "checked-versions-live-only",
                Some(&declared),
                b"nosuchkey.at.all=1\n",
            )),
        )
        .await;
    assert_eq!(
        (reply.status, reply.error_code()),
        (400, "BadRequestException"),
        "expected 400 BadRequestException, got {} {}",
        reply.status,
        reply.body
    );
    let quoted = quoted_versions(reply.error_message())
        .unwrap_or_else(|| panic!("the refusal quoted no versions: {}", reply.error_message()));
    let named: Vec<&str> = quoted.split(", ").collect();

    for version in &offered {
        assert!(
            named.contains(&version.as_str()),
            "case offered={version:?}: every version the service offers must be quoted, got \
             {quoted:?}"
        );
    }
    for version in &deprecated {
        assert!(
            !named.contains(&version.as_str()),
            "case deprecated={version:?}: a version the service no longer offers must not be \
             quoted, got {quoted:?}"
        );
    }
    assert_eq!(
        named,
        offered.iter().map(String::as_str).collect::<Vec<&str>>(),
        "expected the offered versions in published order, got {quoted:?}"
    );
}
