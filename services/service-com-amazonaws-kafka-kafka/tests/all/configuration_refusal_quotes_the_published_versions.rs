// SPDX-License-Identifier: CC0-1.0

//! WHICH Apache Kafka versions a configuration writer's per-property refusal says
//! it checked a property name against, driven end to end over the same
//! `MultiServiceRouter` the emulator serves from (the shared `kafka_harness`).
//!
//! RULE under test: a `server.properties` key is admitted or refused by the
//! SERVICE, which checks it against the broker software it still runs — so the
//! version list the refusal quotes ("Key checked against versions: [...]") is the
//! SEQUENCE the service enumerates for that sentence ([`CHECKED_AGAINST_ORDER`],
//! written out here rather than read from the code under test), identical for every
//! request and for both writers that store a body, and its releases are exactly the
//! releases the same service publishes as offered through `ListKafkaVersions`
//! (`Status` = `ACTIVE`): every offered release is named, and a release the service
//! has retired — one it goes on publishing so the clusters already on it stay
//! discoverable — is named by none. A caller that pins one version is not told its
//! key was checked against that version alone.
//!
//! So neither half of the clause is asserted against the helper that builds it: the
//! sequence is this suite's own constant, and the live half is read off the
//! service's own published catalog, so it holds whatever the catalog comes to
//! publish.
//!
//! The rows differ along what the rule generalises over: what the request declares
//! (no `KafkaVersions` at all, one pinned version, several, the newest and an
//! older one), which writer stores the body (`CreateConfiguration`'s first revision
//! and `UpdateConfiguration`'s next one, whose configuration declared its own
//! versions at create time), and which key offends (one Apache Kafka does not have
//! and one Amazon MSK reserves).

use serde_json::{json, Value};

use crate::kafka_harness::{kafka_version_release, pct, Emulator, Reply};

/// A key Apache Kafka does not have, and a real broker property Amazon MSK manages
/// itself: both are keys no MSK configuration may set, so both are refused through
/// the per-property envelope.
const OFFENDING_KEYS: [(&str, &str); 2] = [("nosuchkey.at.all", "1"), ("broker.id", "7")];

/// The sequence the service names the Apache Kafka builds in when it reports which
/// versions it checked a `server.properties` key against: its own enumeration,
/// which is NEITHER ascending by release NOR the order `ListKafkaVersions` pages its
/// rows in. It names two of its releases TWICE (`3.8.x`, `3.9.x`), and it names the
/// newest release on its base line (`4.2.x`) where the catalog publishes that
/// release on its KRaft line (`4.2.x.kraft`) — the clause is this one sentence's own
/// fact, not a projection of the catalog.
///
/// Source: the sentence the service itself renders in this refusal, which is both
/// the builds it names and the order and multiplicity it names them in. Written out
/// here rather than read from the service's own table, so this suite pins the
/// sequence instead of the code under test pinning it; its RELEASES are
/// cross-checked below against the catalog `ListKafkaVersions` publishes, which is
/// the half this service derives.
///
/// Shared with `all/configuration_property_refusal_envelope.rs`, which asserts the
/// LAYOUT of the same message, so one suite holds the sequence for both.
pub(crate) const CHECKED_AGAINST_ORDER: &[&str] = &[
    "3.7.x.kraft",
    "4.1.x.kraft",
    "3.9.x",
    "3.6.0",
    "3.8.x.kraft",
    "3.9.x.kraft",
    "3.7.x",
    "3.8.x",
    "4.2.x",
    "3.8.x",
    "3.9.x",
    "4.0.x.kraft",
];

/// [`CHECKED_AGAINST_ORDER`] as the clause the sentence carries it in.
pub(crate) fn checked_against_clause() -> String {
    CHECKED_AGAINST_ORDER.join(", ")
}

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

/// The releases a quoted version list names, each once: the numeric release of
/// every token in it, which is what ties the sentence to the published catalog —
/// the variant component of a version string names a LINE of a release rather than
/// a release of its own.
fn quoted_releases(quoted: &str) -> Vec<Vec<u32>> {
    let mut releases: Vec<Vec<u32>> = Vec::new();
    for token in quoted.split(", ") {
        let release = kafka_version_release(token);
        if !releases.contains(&release) {
            releases.push(release);
        }
    }
    releases
}

/// The version list the create below refuses with, which the hand-written sequence
/// is compared against: what the service really puts on the wire.
async fn quoted_by_a_refusal(emulator: &Emulator) -> String {
    let reply = emulator
        .call(
            "POST",
            "/v1/configurations",
            Some(create_body(
                "checked-versions-probe",
                None,
                b"nosuchkey.at.all=1\n",
            )),
        )
        .await;
    assert_eq!(
        (reply.status, reply.error_code()),
        (400, "BadRequestException"),
        "expected the probe's unsupported key to be refused, got {} {}",
        reply.status,
        reply.body
    );
    quoted_versions(reply.error_message())
        .unwrap_or_else(|| panic!("the refusal quoted no versions: {}", reply.error_message()))
        .to_string()
}

/// The two halves of the service's published catalog, each version once and in
/// published order: the ones published as offered and the ones published as
/// deprecated.
///
/// Read the way a paginating client reads the catalog — page after page at two rows
/// a page, following the token each page hands back — and reduced to one status per
/// version, since a version the catalog publishes more than one row for is offered
/// under the status its LAST row carries.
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

/// RULE: the version list the refusal quotes is the service's own sequence, in the
/// order and with the multiplicity it enumerates — the same one whatever the
/// request declared, for either offending key.
#[tokio::test]
async fn the_refusal_quotes_the_services_own_versions_whatever_the_request_declared() {
    let emulator = Emulator::new();
    let checked = checked_against_clause();
    assert_eq!(
        quoted_by_a_refusal(&emulator).await,
        checked,
        "expected the clause the service puts on the wire to be its own sequence {:?}",
        CHECKED_AGAINST_ORDER
    );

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
                unsupported_key_message(key, value, &checked),
                "case {case:?}/{key}: expected the per-property envelope naming the service's \
                 own versions, got {:?}",
                reply.error_message()
            );
            // The same list for every row: the sequence is the service's, so a
            // request cannot narrow, widen or reorder it.
            assert_eq!(
                quoted_versions(reply.error_message()),
                Some(checked.as_str()),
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
async fn an_updates_refusal_quotes_the_same_versions() {
    let emulator = Emulator::new();
    let checked = checked_against_clause();

    // The configuration itself declares one version, so a list read off the record
    // rather than off the service would show up here.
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
            unsupported_key_message(key, value, &checked),
            "case {key}: expected the per-property envelope naming the same versions, got {:?}",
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

/// RULE, the live half: the releases the quoted list names are exactly the releases
/// the service publishes as offered — every one of them, including releases no row
/// of this suite names, and none of the releases it publishes only as deprecated,
/// which a configuration may still DECLARE itself valid for.
///
/// Read off the service's own published catalog, so the assertion holds whatever
/// the catalog comes to publish, and compared at RELEASE level because a version
/// string's variant component names a line of a release rather than a release:
/// the catalog publishes a release under the lines it offers it on, and the key is
/// checked against the software of that release.
#[tokio::test]
async fn the_quoted_releases_are_exactly_the_ones_the_service_offers() {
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
    // The sequence itself, written out in this suite: the order, the two repeated
    // tokens and the base-line spelling of the newest release included.
    assert_eq!(
        quoted,
        checked_against_clause(),
        "expected the service's own sequence {CHECKED_AGAINST_ORDER:?}, got {quoted:?}"
    );
    let named = quoted_releases(quoted);

    let offered_releases = quoted_releases(&offered.join(", "));
    for version in &offered {
        assert!(
            named.contains(&kafka_version_release(version)),
            "case offered={version:?}: every release the service offers must be named, got \
             {quoted:?}"
        );
    }
    for version in &deprecated {
        // A release the catalog also publishes an ACTIVE row for is offered: only a
        // release with no offered line at all is one the service has retired.
        if offered_releases.contains(&kafka_version_release(version)) {
            continue;
        }
        assert!(
            !named.contains(&kafka_version_release(version)),
            "case deprecated={version:?}: a release the service no longer offers must not be \
             named, got {quoted:?}"
        );
    }
    assert_eq!(
        named.len(),
        offered_releases.len(),
        "expected the quoted list to name the offered releases and nothing else, got {quoted:?} \
         against {offered:?}"
    );
}
