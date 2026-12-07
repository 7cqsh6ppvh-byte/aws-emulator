// SPDX-License-Identifier: CC0-1.0

//! ONE asset authority per rendered hosted UI customization, and the write's answer
//! and the read-back agreeing on it — driven through the router exactly as an SDK and
//! a browser drive it, on the harness [`super::hosted_ui_asset_domain`] already
//! builds for these operations (its router, its calls, its branding request and its
//! anonymous fetch), reached through the test crate root rather than copied.
//!
//! Where the sibling suites assert WHICH authority each member carries
//! (`hosted_ui_asset_endpoint` for the endpoint a request reached,
//! `hosted_ui_asset_domain` for the caller that reaches no endpoint of this
//! emulator, `hosted_ui_asset_locator_is_fetchable` and `hosted_ui_css_locator` for
//! the bytes each one serves), this suite asserts what holds BETWEEN them:
//!
//! > The locators of one answer (`UICustomizationType.ImageUrl` and the `CSSUrl`
//! > beside it) carry ONE authority, the write's answer and every later read of the
//! > same level publish that same authority to the same caller, and a caller that
//! > reaches no endpoint of this emulator is never published the hostname it
//! > addressed — the authority is the pool's own hosted UI asset distribution held
//! > in service state, the value `DescribeUserPoolDomain` reports as
//! > `DomainDescriptionType.CloudFrontDistribution`.
//!
//! For the caller that DID reach an endpoint of this emulator the rows assert those
//! invariants alone — one authority per answer, the write and the read-back agreeing,
//! and the bytes served — and not one expected host: which host such an answer
//! names is the subject of `hosted_ui_asset_endpoint`, and the recorded host of one
//! is a per-run value of the recording's own account.
//!
//! The rows span what the rule generalises over: WHICH endpoint the branding call
//! reached (an address this emulator answers on, and a host AWS publishes this
//! service at, which is none of its addresses), WHICH assets the level holds (a
//! style sheet, a logo image, both), and WHICH level holds them (the pool-level
//! `ALL` default and one app client) — a level holding one asset publishes one
//! locator, so the rule is about the members an answer carries rather than a fixed
//! pair.
//!
//! Each assertion names the case it is about and reports the value it saw.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::hosted_ui_asset_domain::{
    authority, call_on, client, fetch, hosted_domain_distribution, path, pool, router, set_request,
    ALL_CLIENTS, VERSION_PLACEHOLDER,
};

/// A host AWS itself publishes this service at, which is no endpoint of this
/// emulator: the caller that resolves AWS's own hostnames.
const AWS_ENDPOINT: &str = "cognito-idp.us-east-1.amazonaws.com";

/// An address this emulator answers on, in the `host:port` form its own listener
/// carries.
const OWN_ENDPOINT: &str = "127.0.0.1:9297";

/// The two members a rendered UI customization publishes a locator in.
const LOCATOR_MEMBERS: [&str; 2] = ["ImageUrl", "CSSUrl"];

/// Call `operation` on `endpoint`, requiring success.
async fn ok_on(
    router: &MultiServiceRouter,
    case: &str,
    endpoint: &str,
    operation: &str,
    body: &Value,
) -> Value {
    let (status, payload) = call_on(router, endpoint, operation, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: {operation} must succeed, got {status} with {payload}"
    );
    payload
}

/// Every locator `rendered` carries, as `(member, authority, url)`.
fn locators(case: &str, rendered: &Value) -> Vec<(&'static str, String, String)> {
    LOCATOR_MEMBERS
        .into_iter()
        .filter_map(|member| {
            let url = rendered.get(member).and_then(Value::as_str)?;
            Some((member, authority(case, url), url.to_string()))
        })
        .collect()
}

/// One row: the endpoint the branding calls are addressed to, the level they
/// configure, and the assets they store there.
struct Row {
    case: &'static str,
    endpoint: &'static str,
    /// Whether that host is an address this emulator answers on, which decides
    /// whether the locators name it or the pool's own asset distribution.
    own_endpoint: bool,
    client_level: bool,
    css: Option<&'static str>,
    logo: Option<&'static [u8]>,
}

/// The table.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "both assets of the pool-level default, read at an address this emulator \
                   answers on",
            endpoint: OWN_ENDPOINT,
            own_endpoint: true,
            client_level: false,
            css: Some(".banner-customizable { padding: 25px 0; }"),
            logo: Some(b"\x89PNG\r\n\x1a\nboth-assets"),
        },
        Row {
            case: "both assets of an app client, read at a host AWS publishes this service at",
            endpoint: AWS_ENDPOINT,
            own_endpoint: false,
            client_level: true,
            css: Some("#root { --brand: #00ff88; }"),
            logo: Some(b"\x89PNG\r\n\x1a\naws-host"),
        },
        Row {
            case: "a style sheet alone, at an app client, read at a host AWS publishes this \
                   service at",
            endpoint: AWS_ENDPOINT,
            own_endpoint: false,
            client_level: true,
            css: Some(".label-customizable { color: #1166ff; }"),
            logo: None,
        },
        Row {
            case: "a logo image alone, at the pool-level default, read at a host AWS publishes \
                   this service at",
            endpoint: AWS_ENDPOINT,
            own_endpoint: false,
            client_level: false,
            css: None,
            logo: Some(b"\x89PNG\r\n\x1a\nlogo-only"),
        },
    ]
}

#[tokio::test]
async fn one_answer_publishes_one_asset_authority_and_the_read_back_agrees() {
    for (index, row) in rows().into_iter().enumerate() {
        let case = row.case;
        let router = router();
        let user_pool_id = pool(&router, &format!("asset-authority-{index}")).await;
        let app_client = client(&router, &user_pool_id, &format!("asset-authority-{index}")).await;
        // The pool's own asset distribution, read over the wire from the domain it
        // is served through, so this suite names no value of its own.
        let distribution =
            hosted_domain_distribution(&router, &user_pool_id, &format!("asset-authority-{index}"))
                .await;
        // The authority a caller that reaches no endpoint of this emulator is owed:
        // the pool's own asset distribution from state. A caller that DID reach an
        // endpoint of this emulator is owed an authority that serves the asset,
        // which the rows below assert as the invariants of the answer rather than as
        // one expected host — the recorded host of such an answer is a per-run value
        // of the recording's own account (see this issue's Resolution section).
        let expected_authority = (!row.own_endpoint).then(|| distribution.clone());
        let level = if row.client_level {
            app_client.clone()
        } else {
            ALL_CLIENTS.to_string()
        };

        let written = ok_on(
            &router,
            case,
            row.endpoint,
            "SetUICustomization",
            &set_request(
                &user_pool_id,
                row.client_level.then_some(app_client.as_str()),
                row.css,
                row.logo,
            ),
        )
        .await;
        let written = written["UICustomization"].clone();
        let read = ok_on(
            &router,
            case,
            row.endpoint,
            "GetUICustomization",
            &json!({ "UserPoolId": user_pool_id, "ClientId": level }),
        )
        .await;
        let read = read["UICustomization"].clone();

        for (answered_by, rendered) in [
            ("SetUICustomization", &written),
            ("GetUICustomization", &read),
        ] {
            // A locator per asset the level HOLDS, and no other: there is nothing
            // else to fetch.
            let owed: Vec<&str> = LOCATOR_MEMBERS
                .into_iter()
                .filter(|member| {
                    if *member == "ImageUrl" {
                        row.logo.is_some()
                    } else {
                        row.css.is_some()
                    }
                })
                .collect();
            let carried = locators(case, rendered);
            assert_eq!(
                carried
                    .iter()
                    .map(|(member, _, _)| *member)
                    .collect::<Vec<&str>>(),
                owed,
                "case {case:?}: {answered_by} must publish a locator per stored asset, got \
                 {rendered}"
            );

            let version = rendered["CSSVersion"].as_str().unwrap_or_else(|| {
                panic!("case {case:?}: {answered_by} reports the CSS version, got {rendered}")
            });
            // ONE authority per answer: every locator of this answer names the one
            // host that serves this level's assets for this caller.
            let one_authority = carried
                .first()
                .map(|(_, host, _)| host.clone())
                .unwrap_or_else(|| panic!("case {case:?}: {answered_by} publishes a locator"));
            for (member, carried_authority, url) in carried {
                assert_eq!(
                    carried_authority, one_authority,
                    "case {case:?}: {answered_by} must publish {member} at the one authority \
                     {one_authority:?} of this answer, got {url}"
                );
                if let Some(expected) = expected_authority.as_deref() {
                    // The caller that reaches no endpoint of this emulator is
                    // published the pool's own asset distribution from state, and
                    // never the hostname it addressed.
                    assert_eq!(
                        carried_authority, expected,
                        "case {case:?}: {answered_by} must publish {member} at {expected:?}, got \
                         {url}"
                    );
                    assert_ne!(
                        carried_authority, row.endpoint,
                        "case {case:?}: {answered_by} must not publish {member} at the host the \
                         request addressed, got {url}"
                    );
                }

                // The authority really serves the asset: a style sheet locator a
                // WRITE publishes is a template, which a client follows with the
                // version in force substituted.
                let expected_bytes = if member == "ImageUrl" {
                    row.logo.expect("a logo locator names a stored image").to_vec()
                } else {
                    row.css
                        .expect("a style sheet locator names a stored document")
                        .as_bytes()
                        .to_vec()
                };
                let (status, served) = fetch(&router, case, &url.replace(VERSION_PLACEHOLDER, version)).await;
                assert_eq!(
                    (status, served == expected_bytes),
                    (200, true),
                    "case {case:?}: {answered_by}'s {member} must serve the stored asset, got \
                     {status} with {} bytes",
                    served.len()
                );
            }
        }

        // The write's answer and the read-back publish one authority per member, so
        // a client that stores one and reads the other is pointed at one host.
        let authority_of = |rendered: &Value| -> Vec<(&'static str, String)> {
            locators(case, rendered)
                .into_iter()
                .map(|(member, host, _)| (member, host))
                .collect()
        };
        assert_eq!(
            authority_of(&written),
            authority_of(&read),
            "case {case:?}: the read-back must publish the write's authority, got {read}"
        );
        // The level's own path is published too, so one authority addresses one
        // level's assets rather than another level's.
        for (member, _, url) in locators(case, &read) {
            assert!(
                path(case, &url).starts_with(&format!("/{user_pool_id}/{level}/")),
                "case {case:?}: {member} must address this level's assets, got {url}"
            );
        }
    }
}
