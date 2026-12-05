// SPDX-License-Identifier: CC0-1.0

//! The CLASS a Lightsail failure body names in its modelled `code` member, driven
//! over the wire through the same front door a client uses: `POST /` with
//! `X-Amz-Target: Lightsail_20161128.<Operation>` and an `awsJson1_1` body,
//! dispatched by the multi-service router, so the modelled-constraint walk, the
//! handlers and the awsJson error envelope are all exercised rather than bypassed.
//! The harness is `instance_lifecycle`'s and the Region table is
//! `domain_region_restriction`'s, so this file stands up no second emulator and
//! keeps no second copy of either.
//!
//! The rule under test: every Lightsail error shape models `{code, docs, message,
//! tip}`, and `code` names the CLASS of the refusal — what a client branches on,
//! since one exception shape answers refusals a caller repairs in different ways —
//! independently of the shape `__type` names. So the member is present on EVERY
//! refusal, whichever layer answered it, and its value follows the class:
//!
//! * a call the endpoint it reached does not serve AT ALL — the domain and
//!   distribution APIs, which Lightsail serves from the N. Virginia (`us-east-1`)
//!   endpoint alone — is `UnsupportedOperation`: nothing the request carried is
//!   wrong, so the repair is to address the API where it is served;
//! * a required member the request supplied NO value for is `MissingParams`,
//!   whether the member was left out of the request altogether (answered by the
//!   request boundary, which renders a body of its own) or arrived carrying
//!   nothing (answered by the handler);
//! * a refusal of any other class keeps the class its own answerer stated — the
//!   rewrite that completes a boundary-rendered body is per member and never
//!   overwrites one.
//!
//! `input_refusal_class.rs` pins the sentences those refusals carry and the
//! `InvalidResourceName` class; this suite pins the `code` member itself across
//! both layers.

use serde_json::{json, Value};

use crate::domain_region_restriction::{other_regions, DOMAIN_REGION};
use crate::instance_lifecycle::{error_code, Emulator};

/// The wire error (awsJson `__type`) every refusal in this suite is answered in:
/// the modelled shape's own name.
const INVALID_INPUT: &str = "InvalidInputException";

/// The body `code` Lightsail reports for a call the endpoint it reached does not
/// serve at all.
///
/// SOURCE: the recorded refusal of a `GetDistributionMetricData` made outside
/// `us-east-1`, which carries this class beside the documented restriction as its
/// message.
const UNSUPPORTED_OPERATION: &str = "UnsupportedOperation";

/// The body `code` Lightsail reports for a required member the request supplied no
/// value for.
///
/// SOURCE: the recorded refusal of a `GetRelationalDatabaseLogStreams` that
/// supplied no `relationalDatabaseName`.
const MISSING_PARAMS: &str = "MissingParams";

/// The body `code` Lightsail reports for a value that is no resource name — one of
/// the other classes, here only to show the completion of a boundary-rendered body
/// leaves a class its answerer stated alone.
const INVALID_RESOURCE_NAME: &str = "InvalidResourceName";

/// The DNS zone, the certificate and the distribution the region-restricted rows
/// address, all created in the one Region their APIs are served from.
const ZONE: &str = "refusal-class.example";
const CERTIFICATE: &str = "refusal-class-certificate";
const DISTRIBUTION: &str = "refusal-class-distribution";
/// The instance the distribution originates at.
const ORIGIN_INSTANCE: &str = "refusal-class-origin";

/// A window a metric read asks over, well formed so nothing about it can be what a
/// refusal is about.
const WINDOW_START: i64 = 1_760_000_000;
/// See [`WINDOW_START`].
const WINDOW_END: i64 = WINDOW_START + 3_600;

/// A `GetDistributionMetricData` request naming every member the model requires,
/// so the only thing left for a refusal is the endpoint it is made against.
fn distribution_metric_body() -> Value {
    json!({
        "distributionName": DISTRIBUTION,
        "metricName": "Requests",
        "unit": "None",
        "period": 300,
        "startTime": WINDOW_START,
        "endTime": WINDOW_END,
        "statistics": ["Sum"],
    })
}

/// Stand up an emulator holding the zone, the certificate, the distribution and
/// the instance it originates at, each created in the Region those APIs are served
/// from.
async fn emulator_with_region_restricted_records() -> Emulator {
    let emulator = Emulator::new();
    emulator
        .ok_at(
            None,
            Some(DOMAIN_REGION),
            "CreateInstances",
            json!({
                "instanceNames": [ORIGIN_INSTANCE],
                "availabilityZone": "us-east-1a",
                "blueprintId": "amazon_linux_2023",
                "bundleId": "micro_3_0",
            }),
        )
        .await;
    emulator
        .ok_at(
            None,
            Some(DOMAIN_REGION),
            "CreateDomain",
            json!({"domainName": ZONE}),
        )
        .await;
    emulator
        .ok_at(
            None,
            Some(DOMAIN_REGION),
            "CreateCertificate",
            json!({"certificateName": CERTIFICATE, "domainName": ZONE}),
        )
        .await;
    emulator
        .ok_at(
            None,
            Some(DOMAIN_REGION),
            "CreateDistribution",
            json!({
                "distributionName": DISTRIBUTION,
                "origin": {"name": ORIGIN_INSTANCE},
                "defaultCacheBehavior": {"behavior": "cache"},
                "bundleId": "small_1_0",
            }),
        )
        .await;
    emulator
}

/// Every door onto a record whose API Lightsail serves from one Region alone, as
/// `(case, operation, body)`.
///
/// The rows span what the rule generalises over: both families the restriction
/// covers (the DNS zone with its entries, subdomains and certificates, and the CDN
/// distribution), the kind of call (a create, a read, a listing, an edit, a delete,
/// a metric read, a cache reset, a tag change), a body that names no resource at
/// all and one that names several members, and the two doors that learn the kind of
/// record only after resolving the name it was handed (`TagResource` /
/// `UntagResource`).
fn region_restricted_rows() -> Vec<(&'static str, &'static str, Value)> {
    vec![
        ("listing distributions", "GetDistributions", json!({})),
        (
            "listing the distribution plans",
            "GetDistributionBundles",
            json!({}),
        ),
        (
            "reading a distribution's latest cache reset",
            "GetDistributionLatestCacheReset",
            json!({"distributionName": DISTRIBUTION}),
        ),
        (
            "resetting a distribution's cache",
            "ResetDistributionCache",
            json!({"distributionName": DISTRIBUTION}),
        ),
        (
            "reading a distribution metric",
            "GetDistributionMetricData",
            distribution_metric_body(),
        ),
        (
            "creating a distribution",
            "CreateDistribution",
            json!({
                "distributionName": "refusal-class-fresh-cdn",
                "origin": {"name": ORIGIN_INSTANCE},
                "defaultCacheBehavior": {"behavior": "cache"},
                "bundleId": "small_1_0",
            }),
        ),
        (
            "updating a distribution",
            "UpdateDistribution",
            json!({"distributionName": DISTRIBUTION, "defaultCacheBehavior": {"behavior": "dont-cache"}}),
        ),
        (
            "attaching a certificate to a distribution",
            "AttachCertificateToDistribution",
            json!({"distributionName": DISTRIBUTION, "certificateName": CERTIFICATE}),
        ),
        (
            "detaching a distribution's certificate",
            "DetachCertificateFromDistribution",
            json!({"distributionName": DISTRIBUTION}),
        ),
        (
            "setting a distribution's IP address type",
            "SetIpAddressType",
            json!({
                "resourceType": "Distribution",
                "resourceName": DISTRIBUTION,
                "ipAddressType": "dualstack",
            }),
        ),
        (
            "deleting a distribution",
            "DeleteDistribution",
            json!({"distributionName": DISTRIBUTION}),
        ),
        ("listing zones", "GetDomains", json!({})),
        (
            "reading a zone",
            "GetDomain",
            json!({"domainName": ZONE}),
        ),
        (
            "creating a zone",
            "CreateDomain",
            json!({"domainName": "refusal-class-fresh.example"}),
        ),
        (
            "adding a record to a zone",
            "CreateDomainEntry",
            json!({
                "domainName": ZONE,
                "domainEntry": {"name": format!("api.{ZONE}"), "type": "A", "target": "192.0.2.30"},
            }),
        ),
        (
            "deleting a zone",
            "DeleteDomain",
            json!({"domainName": ZONE}),
        ),
        ("listing certificates", "GetCertificates", json!({})),
        (
            "requesting a certificate",
            "CreateCertificate",
            json!({"certificateName": "refusal-class-fresh-cert", "domainName": ZONE}),
        ),
        (
            "deleting a certificate",
            "DeleteCertificate",
            json!({"certificateName": CERTIFICATE}),
        ),
        ("listing subdomains", "GetSubdomains", json!({})),
        (
            "checking a subdomain",
            "CheckSubdomainAvailability",
            json!({"subdomainName": "refusal-class.example-site.com"}),
        ),
        (
            "tagging a certificate",
            "TagResource",
            json!({"resourceName": CERTIFICATE, "tags": [{"key": "env", "value": "test"}]}),
        ),
        (
            "untagging a distribution",
            "UntagResource",
            json!({"resourceName": DISTRIBUTION, "tagKeys": ["env"]}),
        ),
    ]
}

/// Assert `status`/`body` is a 400 `InvalidInputException` whose body `code` is
/// `code`.
fn assert_class(case: &str, status: u16, body: &Value, code: &str) {
    assert_eq!(
        status, 400,
        "case {case}: expected HTTP 400, got {status} {body:?}"
    );
    assert_eq!(
        error_code(body),
        INVALID_INPUT,
        "case {case}: expected the wire error {INVALID_INPUT}, got {body:?}"
    );
    assert_eq!(
        body["code"].as_str(),
        Some(code),
        "case {case}: expected the body code {code}, got {body:?}"
    );
}

// ---------------------------------------------------------------------------
// The class of a call the endpoint does not serve
// ---------------------------------------------------------------------------

/// RULE: a call to an API the endpoint the request reached does not serve at all is
/// refused with the `UnsupportedOperation` class in the body's `code` — on every
/// door onto those records, in every Region that is not the one serving them.
#[tokio::test]
async fn every_region_restricted_api_reports_the_unsupported_operation_class() {
    let emulator = emulator_with_region_restricted_records().await;

    for region in other_regions() {
        for (case, operation, body) in region_restricted_rows() {
            let case = format!("{operation}: {case} in {region}");
            let (status, answered) = emulator
                .call_in(Some(region), operation, body)
                .await;
            assert_class(&case, status, &answered, UNSUPPORTED_OPERATION);
            // The class is not the malformed-parameter one: a client that reads
            // `code` must be able to tell "address this elsewhere" from "fix this
            // value".
            assert_ne!(
                answered["code"].as_str(),
                Some("InvalidParams"),
                "case {case}: a Region restriction is no malformed parameter, got {answered:?}"
            );
        }
    }
}

/// RULE: the class belongs to the refusal, not to the operation — the same calls
/// made in the Region those APIs are served from are not refused that way at all,
/// so none of the rows above is refused for something else it carried.
#[tokio::test]
async fn the_same_calls_report_no_unsupported_operation_class_where_they_are_served() {
    let emulator = emulator_with_region_restricted_records().await;

    for (case, operation, body) in region_restricted_rows() {
        let case = format!("{operation}: {case} in {DOMAIN_REGION}");
        let (_, answered) = emulator
            .call_in(Some(DOMAIN_REGION), operation, body)
            .await;
        assert_ne!(
            answered["code"].as_str(),
            Some(UNSUPPORTED_OPERATION),
            "case {case}: expected the call to be served where its API lives, got {answered:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// The class of a required member that carried no value
// ---------------------------------------------------------------------------

/// One required member and the rest of a request that is well formed without it, as
/// `(operation, the required member, the rest of the body, whether the member
/// arriving EMPTY reaches the handler)`.
///
/// The rows span what the rule generalises over: the operation that refuses, the
/// kind of call (reads, a create, a delete, a verification, a tag change), and the
/// TYPE of the member left out — a resource name, a dotted domain name, an alarm
/// name, a value of a modelled enum and a LIST.
///
/// The last column is a property of the MEMBER, not of the rule: a member whose
/// naming rule this service states itself is handed to the handler whatever it
/// carries, so an empty one reaches the same refusal there; a member the
/// centralized walk measures against a modelled `@pattern` is refused by that walk
/// for breaking the pattern instead, which is a different class and is pinned in
/// `input_refusal_class.rs`. A list is not a string, so there is no empty form of
/// it that supplies no value.
fn required_members() -> Vec<(&'static str, &'static str, Value, bool)> {
    vec![
        (
            "GetRelationalDatabaseLogStreams",
            "relationalDatabaseName",
            json!({}),
            true,
        ),
        (
            "GetRelationalDatabaseLogEvents",
            "relationalDatabaseName",
            json!({"logStreamName": "error"}),
            true,
        ),
        (
            "GetDistributionMetricData",
            "distributionName",
            json!({
                "metricName": "Requests",
                "unit": "None",
                "period": 300,
                "startTime": WINDOW_START,
                "endTime": WINDOW_END,
                "statistics": ["Sum"],
            }),
            true,
        ),
        (
            "GetInstanceMetricData",
            "instanceName",
            json!({
                "metricName": "CPUUtilization",
                "unit": "Percent",
                "period": 300,
                "startTime": WINDOW_START,
                "endTime": WINDOW_END,
                "statistics": ["Average"],
            }),
            true,
        ),
        (
            "SendContactMethodVerification",
            "protocol",
            json!({}),
            true,
        ),
        ("GetInstance", "instanceName", json!({}), false),
        ("GetDomain", "domainName", json!({}), false),
        ("CreateDomain", "domainName", json!({}), false),
        ("DeleteAlarm", "alarmName", json!({}), false),
        (
            "TagResource",
            "tags",
            json!({"resourceName": "refusal-class-tagged"}),
            false,
        ),
    ]
}

/// The sentence Lightsail refuses a request that supplied no value for a required
/// member with.
fn missing_parameters_message(members: &[&str]) -> String {
    format!("These parameters are required: {}", members.join(", "))
}

/// RULE: a required member the request supplied NO value for is refused with the
/// `MissingParams` class in the body's `code`, beside the sentence naming the
/// parameter — the SAME class whether the member was left out of the request
/// altogether (answered by the request boundary, which renders a body of its own)
/// or arrived carrying nothing (answered by the handler), because the class belongs
/// to the refusal and not to the layer that answered it.
#[tokio::test]
async fn a_required_member_with_no_value_reports_the_missing_params_class() {
    let emulator = Emulator::new();

    for (operation, member, rest, empty_reaches_the_handler) in required_members() {
        // Left out of the request altogether.
        let case = format!("{operation} without {member}");
        let (status, body) = emulator.call(operation, rest.clone()).await;
        assert_class(&case, status, &body, MISSING_PARAMS);
        assert_eq!(
            body["message"].as_str(),
            Some(missing_parameters_message(&[member]).as_str()),
            "case {case}: expected the required-parameter sentence, got {body:?}"
        );

        if !empty_reaches_the_handler {
            continue;
        }
        // The same member arriving EMPTY supplies no value either.
        let case = format!("{operation} with an empty {member}");
        let mut request = rest.clone();
        request[member] = json!("");
        let (status, body) = emulator.call(operation, request).await;
        assert_class(&case, status, &body, MISSING_PARAMS);
        assert_eq!(
            body["message"].as_str(),
            Some(missing_parameters_message(&[member]).as_str()),
            "case {case}: expected the required-parameter sentence, got {body:?}"
        );
    }
}

/// RULE: the class travels with the refusal rather than with the request's shape,
/// so a call that supplies NEITHER of the two members it requires is refused with
/// the same class — the request boundary states the first required member it finds
/// absent, and a client branches on the class either way.
#[tokio::test]
async fn a_request_missing_every_required_member_reports_the_same_class() {
    let emulator = Emulator::new();

    let case = "TagResource without either member";
    let (status, body) = emulator.call("TagResource", json!({})).await;
    assert_class(case, status, &body, MISSING_PARAMS);
    let message = body["message"].as_str().unwrap_or("<no message>");
    assert!(
        message.contains("resourceName"),
        "case {case}: expected a missing parameter to be named, got {message:?}"
    );
}

// ---------------------------------------------------------------------------
// Every other class is left to its own answerer
// ---------------------------------------------------------------------------

/// RULE: completing a boundary-rendered body writes the class only where there is
/// none, so a refusal a handler answered keeps the class IT stated — a value that
/// is no resource name stays `InvalidResourceName` on the very operations whose
/// absent member is `MissingParams` above.
#[tokio::test]
async fn a_refusal_of_another_class_keeps_the_class_its_answerer_stated() {
    let emulator = Emulator::new();

    // Values that are no resource name, differing along what the naming rule
    // generalises over: a leading separator, a single character and a name
    // carrying a space.
    for name in ["-leading", "x", "two words"] {
        let case = format!("GetRelationalDatabaseLogStreams addressing {name:?}");
        let (status, body) = emulator
            .call(
                "GetRelationalDatabaseLogStreams",
                json!({"relationalDatabaseName": name}),
            )
            .await;
        assert_class(&case, status, &body, INVALID_RESOURCE_NAME);
    }
}

/// RULE: a refusal of a class this service does not word itself is answered exactly
/// as its own renderer wrote it — the boundary's `ValidationException` for a value
/// outside a modelled `@pattern` is not relabelled as one of Lightsail's own
/// classes.
#[tokio::test]
async fn a_boundary_refusal_this_service_does_not_word_is_left_alone() {
    let emulator = Emulator::new();

    // A dotted name, which the modelled `TagResource$resourceName` pattern
    // `^\w[\w\-]*\w$` does not admit, so the constraint walk refuses it.
    let (status, body) = emulator
        .call(
            "TagResource",
            json!({"resourceName": ZONE, "tags": [{"key": "env"}]}),
        )
        .await;
    assert_eq!(
        status, 400,
        "case TagResource naming a dotted name: expected HTTP 400, got {status} {body:?}"
    );
    assert_eq!(
        error_code(&body),
        "ValidationException",
        "case TagResource naming a dotted name: expected the boundary walk's own refusal, got \
         {body:?}"
    );
    assert_eq!(
        body["code"].as_str(),
        None,
        "case TagResource naming a dotted name: expected no Lightsail class on a refusal this \
         service does not word, got {body:?}"
    );
}
