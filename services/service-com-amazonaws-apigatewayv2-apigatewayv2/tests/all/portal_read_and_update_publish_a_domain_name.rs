// SPDX-License-Identifier: CC0-1.0

//! The FORM of `endpointConfiguration.portalDefaultDomainName` on the READ and UPDATE views of
//! a portal — `GetPortal` and `UpdatePortal` — beside the create and the collection that
//! report the same member.
//!
//! The rule, one level above the recorded cases that filed the issue (a `GetPortal` and an
//! `UpdatePortal` whose member was asserted by SHAPE rather than by value):
//!
//! > `EndpointConfigurationResponse$PortalDefaultDomainName` is "the portal default domain
//! > name. This domain name is generated and managed by API Gateway", `@required` and typed
//! > `__stringMin3Max256`
//! > (`smithy_query(query="shape",shape="EndpointConfigurationResponse")`). A member typed as a
//! > domain name carries a DNS NAME and nothing else: a dotted sequence of host labels, each a
//! > letter-digit-hyphen label of at most 63 characters, with no `:<port>` suffix, no scheme,
//! > no path and no bare address literal — because a consumer writes the value in a `Host`
//! > header and points a DNS alias at it (`PortalDomainHostedZoneId` beside it is for exactly
//! > that), and neither a port nor an address can be aliased. The name is generated from the
//! > portal's own id and Region, settled once by the create, so every view of the portal
//! > reports that one name; the ADDRESS a client of this machine dials to reach that name's
//! > site is announced by the portal's URL-typed members instead (`Preview$PreviewUrl`), which
//! > is why the listener's port appears there and never here.
//!
//! The rows span what the rule generalises over: the endpoint the calls reach this emulator at
//! (a loopback literal with a port, a loopback literal with none, the loopback NAME with a
//! port, one of AWS's own hosts, and a bracketed IPv6 literal, whose own colons belong in no
//! name), the Region the calls are signed for, and the `EndpointConfigurationRequest`
//! alternative the portal is created with (API
//! Gateway's default domain, and a domain the account brought with its certificate). Within
//! each row every view is asserted — the create, the read, each of three patches, and the
//! collection — because the issue's two causes are two views of one generated value.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::api_lifecycle::{as_str, call_at_host, emulator};
use crate::portal_data_plane::{
    fetch, fetch_path_until_served, refused, served, FORBIDDEN, FORBIDDEN_MESSAGE,
};
use crate::portal_lifecycle::{
    assert_published_domain_name, PORTAL_DOMAIN_ID_PREFIX, PORTAL_DOMAIN_LABEL,
};

/// The modelled bound of the member under test: `PortalDefaultDomainName` targets
/// `__stringMin3Max256`
/// (`smithy_query(query="shape",shape="EndpointConfigurationResponse")`).
const NAME_LENGTH: (usize, usize) = (3, 256);

/// The most characters one DNS label carries (RFC 1035 §2.3.4), which every label of a
/// generated name is held to.
const MAX_LABEL: usize = 63;

/// One row: where the calls are addressed, the Region they are signed for, and the domain
/// configuration the create names.
struct Row {
    case: &'static str,
    host: &'static str,
    region: &'static str,
    endpoint_configuration: fn(&str) -> Value,
}

/// API Gateway's own generated domain: the alternative that brings nothing.
fn default_domain(_region: &str) -> Value {
    json!({ "none": {} })
}

/// A domain the account brought with the certificate it is served under: the other
/// alternative, which is reported BESIDE the generated name and displaces nothing.
fn brought_domain(region: &str) -> Value {
    json!({
        "acmManaged": {
            "domainName": "developers.example.com",
            "certificateArn": format!(
                "arn:aws:acm:{region}:000000000000:certificate/\
                 11111111-2222-3333-4444-555555555555"
            )
        }
    })
}

/// The zone this emulator may announce a name of its own in: the loopback zone RFC 6761
/// reserves (`service_common::data_plane_addressing::LOOPBACK_ZONE`), which is what every
/// endpoint a client reaches this emulator at resolves to — an address names no zone, and a
/// host that names a service is not this emulator's zone to announce in.
const LOOPBACK_ZONE: &str = "localhost";

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "the recorded cases: a portal read and patched through the emulator's \
                   loopback endpoint",
            host: "127.0.0.1:33103",
            region: "us-west-2",
            endpoint_configuration: default_domain,
        },
        Row {
            case: "the loopback NAME with a port, and a domain the account brought",
            host: "localhost:9297",
            region: "eu-west-1",
            endpoint_configuration: brought_domain,
        },
        Row {
            case: "an address with no port at all",
            host: "127.0.0.1",
            region: "ap-southeast-2",
            endpoint_configuration: default_domain,
        },
        Row {
            case: "a client that resolves AWS's own hosts: this service's endpoint host",
            host: "apigateway.eu-north-1.amazonaws.com",
            region: "eu-north-1",
            endpoint_configuration: brought_domain,
        },
        Row {
            case: "a bracketed IPv6 loopback literal with a port, whose own colons belong in \
                   no name",
            host: "[::1]:9297",
            region: "us-east-1",
            endpoint_configuration: default_domain,
        },
    ]
}

/// The `portalDefaultDomainName` one view of a portal reports, asserted to be reported at all:
/// the member is `@required` on `EndpointConfigurationResponse`.
fn reported(case: &str, view: &str, body: &Value) -> String {
    let endpoint = body
        .get("endpointConfiguration")
        .cloned()
        .unwrap_or(Value::Null);
    let name = as_str(&endpoint, "portalDefaultDomainName");
    assert!(
        !name.is_empty(),
        "case {case:?}: {view} must report a portalDefaultDomainName, got {body}"
    );
    name
}

/// Assert `name` is shaped like a DNS domain name: dotted letter-digit-hyphen labels, within
/// the modelled length, with no `:<port>` suffix, no scheme, no path and no bare address
/// literal — the three forms that cannot be resolved by name or aliased.
fn assert_domain_name_shape(case: &str, view: &str, name: &str) {
    let (min, max) = NAME_LENGTH;
    let length = name.chars().count();
    assert!(
        (min..=max).contains(&length),
        "case {case:?}: {view} must report {min}..{max} characters, got {length} in {name:?}"
    );
    assert!(
        !name.contains(':'),
        "case {case:?}: {view} must report a name with no port, got {name:?}"
    );
    assert!(
        !name.contains("://") && !name.contains('/') && !name.contains('@') && !name.contains(' '),
        "case {case:?}: {view} must report a bare name with no scheme, userinfo or path, got \
         {name:?}"
    );
    assert!(
        name.parse::<std::net::IpAddr>().is_err(),
        "case {case:?}: {view} must report a name rather than an address literal, got {name:?}"
    );
    let labels: Vec<&str> = name.split('.').collect();
    assert!(
        labels.len() >= 2,
        "case {case:?}: {view} must report a dotted name, got {name:?}"
    );
    for label in &labels {
        let shaped = (1..=MAX_LABEL).contains(&label.chars().count())
            && label
                .chars()
                .all(|character| character.is_ascii_alphanumeric() || character == '-')
            && !label.starts_with('-')
            && !label.ends_with('-');
        assert!(
            shaped,
            "case {case:?}: {view} must report letter-digit-hyphen labels, got {label:?} in \
             {name:?}"
        );
    }
}

/// Create one portal of `row` and answer `(its id, the created body)`.
async fn portal_of_row(emulator: &MultiServiceRouter, row: &Row, index: usize) -> (String, Value) {
    let case = row.case;
    let (status, created) = call_at_host(
        emulator,
        row.host,
        row.region,
        "POST",
        "/v2/portals",
        Some(json!({
            "authorization": { "none": {} },
            "endpointConfiguration": (row.endpoint_configuration)(row.region),
            "portalContent": crate::portal_lifecycle::portal_content(&format!(
                "Domain Name View Portal {index}"
            ))
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: expected 201 from CreatePortal, got {status} {created}"
    );
    (as_str(&created, "portalId"), created)
}

/// The patches an `UpdatePortal` carries, each named for the failure message: the member is the
/// SERVICE's, so none of them rebuilds it into something else.
fn patches(region: &str) -> Vec<(&'static str, Value)> {
    vec![
        (
            "a patch that touches only the portal's content",
            json!({
                "portalContent": crate::portal_lifecycle::portal_content("Renamed View Portal")
            }),
        ),
        (
            "a patch that rewrites the endpoint configuration to the default domain",
            json!({ "endpointConfiguration": { "none": {} } }),
        ),
        (
            "a patch that brings a domain of the account's own",
            json!({ "endpointConfiguration": brought_domain(region) }),
        ),
    ]
}

/// RULE: every view of a portal — the create, the read, each patch's answer and the collection
/// — reports the DNS NAME this service generated for that portal, never the authority of a
/// listener of this emulator's own.
#[tokio::test]
async fn every_view_of_a_portal_publishes_a_dns_domain_name() {
    for row in rows() {
        let case = row.case;
        let emulator = emulator();
        let (portal_id, created) = portal_of_row(&emulator, &row, 0).await;
        let published = reported(case, "CreatePortal", &created);
        assert_domain_name_shape(case, "CreatePortal", &published);
        assert_published_domain_name(case, &published, &portal_id);
        // The name is generated from the portal's own id and the Region it lives in, in the
        // zone this emulator may announce a name of its own in — so it names THIS portal and
        // nothing of the request but the Region it was signed for.
        assert_eq!(
            published,
            format!(
                "{PORTAL_DOMAIN_ID_PREFIX}{portal_id}.{PORTAL_DOMAIN_LABEL}.{}.{LOOPBACK_ZONE}",
                row.region
            ),
            "case {case:?}: expected the name generated for {portal_id}, got {published:?}"
        );
        // And it is not the endpoint the call reached this emulator at, which is no portal's
        // site.
        assert_ne!(
            published, row.host,
            "case {case:?}: the endpoint this emulator is reached at is not the portal's own \
             domain, got {published:?}"
        );

        // The READ view — cause 1 of the issue: the reader a client that did not make the
        // create uses reports the one settled name.
        let (status, read) = call_at_host(
            &emulator,
            row.host,
            row.region,
            "GET",
            &format!("/v2/portals/{portal_id}"),
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from GetPortal, got {status} {read}"
        );
        let read_name = reported(case, "GetPortal", &read);
        assert_domain_name_shape(case, "GetPortal", &read_name);
        assert_eq!(
            read_name, published,
            "case {case:?}: expected GetPortal to report the settled name, got {read}"
        );

        // The UPDATE view — cause 2: the post-mutation body a client caches instead of issuing
        // another read, for every patch that rebuilds the endpoint configuration around the
        // member.
        for (what, patch) in patches(row.region) {
            let (status, patched) = call_at_host(
                &emulator,
                row.host,
                row.region,
                "PATCH",
                &format!("/v2/portals/{portal_id}"),
                Some(patch),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected 200 from UpdatePortal with {what}, got {status} \
                 {patched}"
            );
            let patched_name = reported(case, "UpdatePortal", &patched);
            assert_domain_name_shape(case, "UpdatePortal", &patched_name);
            assert_eq!(
                patched_name, published,
                "case {case:?}: {what} must carry the generated name over, got {patched}"
            );
        }

        // The collection reports the same name in the portal's summary.
        let (status, listed) =
            call_at_host(&emulator, row.host, row.region, "GET", "/v2/portals", None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from ListPortals, got {status} {listed}"
        );
        let summary = listed
            .get("items")
            .and_then(Value::as_array)
            .and_then(|items| {
                items
                    .iter()
                    .find(|item| as_str(item, "portalId") == portal_id)
                    .cloned()
            })
            .unwrap_or_else(|| {
                panic!("case {case:?}: ListPortals must report {portal_id}, got {listed}")
            });
        let summary_name = reported(case, "ListPortals", &summary);
        assert_domain_name_shape(case, "ListPortals", &summary_name);
        assert_eq!(
            summary_name, published,
            "case {case:?}: expected the settled name in the summary of {portal_id}, got {listed}"
        );

        // Two portals of one account publish two names: the id in the first label is what
        // separates them, so nothing about the name is shared state.
        let (other_id, other_created) = portal_of_row(&emulator, &row, 1).await;
        let other = reported(case, "CreatePortal", &other_created);
        assert_domain_name_shape(case, "CreatePortal", &other);
        assert_ne!(
            other, published,
            "case {case:?}: expected a name of its own for {other_id}, got {other:?} beside \
             {published:?} for {portal_id}"
        );
    }
}

/// RULE's other half: the name the read and update views publish is one this service ANSWERS
/// for — a request addressing it reaches that portal's own site — while the port of the
/// listener the site is served on stays in the URL-typed member that announces an address.
#[tokio::test]
async fn the_published_name_is_answered_for_and_carries_no_listener_port() {
    for row in rows() {
        let case = row.case;
        let emulator = emulator();
        let (portal_id, created) = portal_of_row(&emulator, &row, 0).await;
        let published = reported(case, "CreatePortal", &created);

        // Read it back, which is the view the issue's first cause is about, and address what
        // THAT body reported: nothing is live yet, so the name answers the refusal a site with
        // nothing published earns — an answer of this service, not a routing failure.
        let (status, read) = call_at_host(
            &emulator,
            row.host,
            row.region,
            "GET",
            &format!("/v2/portals/{portal_id}"),
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from GetPortal, got {status} {read}"
        );
        let read_name = reported(case, "GetPortal", &read);
        assert_eq!(
            read_name, published,
            "case {case:?}: expected GetPortal to report the name the create settled, got {read}"
        );
        refused(
            &format!("{case}: {read_name} before the publish"),
            &fetch(&emulator, &read_name, "/").await,
            FORBIDDEN,
            FORBIDDEN_MESSAGE,
        );

        let (status, body) = call_at_host(
            &emulator,
            row.host,
            row.region,
            "POST",
            &format!("/v2/portals/{portal_id}/publish"),
            Some(json!({})),
        )
        .await;
        assert_eq!(
            status, 202,
            "case {case:?}: expected 202 from PublishPortal, got {status} {body}"
        );

        // A publish only STARTS the build, so the wait is for the CONDITION: the portal's page
        // being served at the name the read view published.
        let page = fetch_path_until_served(&emulator, case, &read_name, "/").await;
        served(case, &page, &portal_id);

        // The update view publishes that same name, and the ADDRESS the site is served at is
        // announced by the URL-typed member instead: it carries a port, which is exactly what
        // the domain-name member must not.
        let (status, patched) = call_at_host(
            &emulator,
            row.host,
            row.region,
            "PATCH",
            &format!("/v2/portals/{portal_id}"),
            Some(json!({
                "portalContent": crate::portal_lifecycle::portal_content("Patched View Portal")
            })),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from UpdatePortal, got {status} {patched}"
        );
        assert_eq!(
            reported(case, "UpdatePortal", &patched),
            read_name,
            "case {case:?}: expected the update to carry the published name over, got {patched}"
        );

        let (status, started) = call_at_host(
            &emulator,
            row.host,
            row.region,
            "POST",
            &format!("/v2/portals/{portal_id}/preview"),
            Some(json!({})),
        )
        .await;
        assert_eq!(
            status, 202,
            "case {case:?}: expected 202 from PreviewPortal, got {status} {started}"
        );
        let (status, previewing) = call_at_host(
            &emulator,
            row.host,
            row.region,
            "GET",
            &format!("/v2/portals/{portal_id}"),
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from GetPortal, got {status} {previewing}"
        );
        let preview_url = previewing
            .get("preview")
            .map(|preview| as_str(preview, "previewUrl"))
            .unwrap_or_default();
        assert!(
            preview_url.starts_with("https://") && !preview_url.contains(&read_name),
            "case {case:?}: expected the preview URL to announce the address the site is \
             served at rather than the published name, got {preview_url:?} beside {read_name:?}"
        );
    }
}
