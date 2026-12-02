// SPDX-License-Identifier: CC0-1.0

//! The SETTINGS the AWS-managed response headers policies are published with, end to end
//! over HTTP.
//!
//! Every assertion goes through the router, so each case exercises routing, restXml
//! (de)serialization, the handler, the persisted state and serialization — the same path a
//! client takes.
//!
//! The rule under test: a policy Amazon Web Services publishes is REFERENCE DATA — every
//! account holds the same one under the identifier Amazon publishes for it — so the settings
//! every read reports for it are the published ones, the same through the listing, the
//! policy read and the configuration read. A managed policy's `Comment` and the
//! `SecurityHeadersConfig` it adds are fixed properties of that policy, not values this
//! service may paraphrase or choose: `ContentTypeOptions$Override` is a BEHAVIOURAL promise
//! ("whether CloudFront overrides the `X-Content-Type-Options` HTTP response header received
//! from the origin"), so a client reading the managed policy's guarantees has to be told the
//! one the managed policy really makes.
//!
//! The table below is EVERY entry Amazon publishes, spelled out HERE rather than read from
//! the crate, so a catalogue that drifts from what Amazon publishes fails this suite.
//! Source: the CloudFront Developer Guide's "Using the managed response headers policies",
//! which states each policy's identifier, its name, the description it carries and the
//! headers it adds. The rows include the entries no issue cited (the two CORS-only policies
//! and the security-headers-only one), and they differ along what the rule generalises over:
//! whether the policy states a CORS configuration, whether it adds the security headers, and
//! whether it answers preflight requests.
//!
//! [`crate::managed_policy_catalogs`] asserts the catalogue's identifiers, names, `Type` and
//! paging for the same family; this suite asserts the SETTINGS each published entry carries.
//!
//! The wire harness is the one [`crate::distribution_lifecycle`] builds.

use smithy_server_runtime::MultiServiceRouter;

use crate::distribution_lifecycle::{call, emulator, Answer, API_VERSION};

/// The `Type` a policy Amazon Web Services published reports, and the filter a listing of
/// exactly those policies carries. One of the values the modelled
/// `ResponseHeadersPolicyType` enum admits.
const TYPE_MANAGED: &str = "managed";

/// `Strict-Transport-Security`'s `max-age` in the published security headers: one year.
const STRICT_TRANSPORT_SECURITY_MAX_AGE: &str = "31536000";

// ---------------------------------------------------------------------------
// The published catalogue, as Amazon states it
// ---------------------------------------------------------------------------

/// One entry of the published catalogue: the identifier and name Amazon publishes for the
/// policy, the description it carries, and whether it adds the published security headers.
struct Published {
    id: &'static str,
    name: &'static str,
    /// `ResponseHeadersPolicyConfig$Comment` — the description Amazon publishes for the
    /// policy, word for word.
    comment: &'static str,
    /// Whether the policy carries a `SecurityHeadersConfig` at all.
    security_headers: bool,
    /// Whether the policy carries a `CorsConfig` at all.
    cors: bool,
}

/// Every managed response headers policy Amazon publishes, in the order the guide lists them.
fn published() -> Vec<Published> {
    vec![
        Published {
            id: "60669652-455b-4ae9-85a4-c4c02393f86c",
            name: "Managed-SimpleCORS",
            comment: "Allows all origins for simple CORS requests",
            security_headers: false,
            cors: true,
        },
        Published {
            id: "5cc3b908-e619-4b99-88e5-2cf7f45965bd",
            name: "Managed-CORS-With-Preflight",
            comment: "Allows all origins for CORS requests, including preflight requests",
            security_headers: false,
            cors: true,
        },
        Published {
            id: "eaab4381-ed33-4a86-88ca-d9558dc6cd63",
            name: "Managed-CORS-with-preflight-and-SecurityHeadersPolicy",
            comment: "Allows all origins for CORS requests, including preflight requests, and \
                      adds security headers",
            security_headers: true,
            cors: true,
        },
        Published {
            id: "e61eb345-f6c1-4b97-f0d2-0bdcb2b0b6d3",
            name: "Managed-CORS-and-SecurityHeadersPolicy",
            comment: "Allows all origins for simple CORS requests, and adds security headers",
            security_headers: true,
            cors: true,
        },
        Published {
            id: "67f7725c-6f97-4210-82d7-5512b31e9d03",
            name: "Managed-SecurityHeadersPolicy",
            comment: "Adds a set of security headers to every response",
            security_headers: true,
            cors: false,
        },
    ]
}

/// One `(path, value)` the `SecurityHeadersConfig` of every published policy that adds the
/// security headers carries.
///
/// `X-Content-Type-Options` is the one header of the set the published policy applies
/// WHATEVER the origin said, so its `Override` stands apart from the rest of the block: a
/// response served under the policy carries `nosniff` even over an origin that set the
/// header itself. The other sections leave a header the origin already set alone.
const SECURITY_HEADERS: &[(&str, &str)] = &[
    ("ContentTypeOptions/Override", "true"),
    ("FrameOptions/Override", "false"),
    ("FrameOptions/FrameOption", "SAMEORIGIN"),
    ("ReferrerPolicy/Override", "false"),
    ("ReferrerPolicy/ReferrerPolicy", "strict-origin-when-cross-origin"),
    ("XSSProtection/Override", "false"),
    ("XSSProtection/Protection", "true"),
    ("XSSProtection/ModeBlock", "true"),
    ("StrictTransportSecurity/Override", "false"),
    ("StrictTransportSecurity/IncludeSubdomains", "true"),
    ("StrictTransportSecurity/Preload", "false"),
    (
        "StrictTransportSecurity/AccessControlMaxAgeSec",
        STRICT_TRANSPORT_SECURITY_MAX_AGE,
    ),
];

// ---------------------------------------------------------------------------
// Calling the surface
// ---------------------------------------------------------------------------

/// A `GET` of `path` under this service's API version.
async fn get_path(router: &MultiServiceRouter, path: &str) -> Answer {
    call(router, "GET", &format!("/{API_VERSION}{path}"), None, None).await
}

/// Each policy the managed listing serves, as `(Id, Type, ResponseHeadersPolicyConfig)`.
async fn listed_configs(
    router: &MultiServiceRouter,
) -> Vec<(String, String, crate::distribution_lifecycle::Node)> {
    let answer = get_path(
        router,
        &format!("/response-headers-policy?Type={TYPE_MANAGED}"),
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "the managed listing must answer HTTP 200, got {} with {}",
        answer.status, answer.raw
    );
    answer
        .root()
        .at("Items")
        .map(|items| items.children_named("ResponseHeadersPolicySummary"))
        .unwrap_or_default()
        .into_iter()
        .map(|summary| {
            let id = summary
                .text_at("ResponseHeadersPolicy/Id")
                .unwrap_or_default()
                .to_string();
            let kind = summary.text_at("Type").unwrap_or_default().to_string();
            let config = summary
                .at("ResponseHeadersPolicy/ResponseHeadersPolicyConfig")
                .unwrap_or_else(|| {
                    panic!("the summary of {id} carries no configuration: {}", answer.raw)
                })
                .clone();
            (id, kind, config)
        })
        .collect()
}

/// Assert the configuration element `config` is the one `entry` is published with.
fn assert_published_config(
    config: &crate::distribution_lifecycle::Node,
    entry: &Published,
    reader: &str,
) {
    let case = entry.name;

    let name = config.text_at("Name").unwrap_or_default();
    assert_eq!(
        name, entry.name,
        "case {case} ({reader}): expected the published Name, got {name:?}"
    );

    let comment = config.text_at("Comment").unwrap_or_default();
    assert_eq!(
        comment, entry.comment,
        "case {case} ({reader}): expected the published Comment {:?}, got {comment:?}",
        entry.comment
    );

    let cors = config.at("CorsConfig");
    assert_eq!(
        cors.is_some(),
        entry.cors,
        "case {case} ({reader}): expected CorsConfig present={}, got present={}",
        entry.cors,
        cors.is_some()
    );

    let security = config.at("SecurityHeadersConfig");
    assert_eq!(
        security.is_some(),
        entry.security_headers,
        "case {case} ({reader}): expected SecurityHeadersConfig present={}, got present={}",
        entry.security_headers,
        security.is_some()
    );
    if let Some(security) = security {
        for (path, expected) in SECURITY_HEADERS {
            let reported = security.text_at(path).unwrap_or_else(|| {
                panic!("case {case} ({reader}): the security headers carry no {path}")
            });
            assert_eq!(
                reported, *expected,
                "case {case} ({reader}): expected {path} {expected:?}, got {reported:?}"
            );
        }
    }
}

// ---------------------------------------------------------------------------
// The rule
// ---------------------------------------------------------------------------

/// Every read of a published response headers policy reports the settings Amazon publishes
/// for it: the listing of the managed kind, the policy read and the configuration read all
/// answer from the one catalogue, so none of them can report a comment or an override the
/// published policy does not carry.
#[tokio::test]
async fn every_read_of_a_published_policy_reports_its_published_settings() {
    let router = emulator();
    let listed = listed_configs(&router).await;

    for entry in published() {
        let case = entry.name;

        let (_, kind, config) = listed
            .iter()
            .find(|(id, _, _)| id == entry.id)
            .unwrap_or_else(|| {
                panic!("case {case}: the managed listing does not carry {}", entry.id)
            });
        assert_eq!(
            kind, TYPE_MANAGED,
            "case {case}: expected the summary to state Type {TYPE_MANAGED}, got {kind:?}"
        );
        assert_published_config(config, &entry, "ListResponseHeadersPolicies");

        let read = get_path(&router, &format!("/response-headers-policy/{}", entry.id)).await;
        assert_eq!(
            read.status, 200,
            "case {case}: expected HTTP 200 reading the published policy, got {} with {}",
            read.status, read.raw
        );
        let read_config = read
            .root()
            .child("ResponseHeadersPolicyConfig")
            .unwrap_or_else(|| {
                panic!(
                    "case {case}: the policy read carries no configuration: {}",
                    read.raw
                )
            });
        assert_published_config(read_config, &entry, "GetResponseHeadersPolicy");

        let config_read = get_path(
            &router,
            &format!("/response-headers-policy/{}/config", entry.id),
        )
        .await;
        assert_eq!(
            config_read.status, 200,
            "case {case}: expected HTTP 200 reading the published configuration, got {} with {}",
            config_read.status, config_read.raw
        );
        assert_published_config(
            config_read.root(),
            &entry,
            "GetResponseHeadersPolicyConfig",
        );
    }
}
