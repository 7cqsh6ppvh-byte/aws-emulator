// SPDX-License-Identifier: CC0-1.0

//! The `Url` a read of an IAM OIDC provider reports is settled when the provider is
//! REGISTERED and does not move under the address a later read is served at, end to end over
//! the awsQuery wire.
//!
//! RULE: a provider's reported URL is the registered issuer, scheme removed, announced on the
//! address this emulator was reached at WHEN THE PROVIDER WAS CREATED for an issuer under one
//! of AWS's own endpoint zones — a service this emulator emulates hosts such an issuer and
//! publishes it at this emulator's endpoint — and the registered host-and-path itself for an
//! issuer nothing here hosts. Either way the value belongs to the provider rather than to the
//! call that reports it: a client that configured a trust relationship against the announced
//! issuer must still find that issuer after this emulator has been restarted on another port,
//! so a read served elsewhere reports what the create settled. The ARN is derived from the
//! registered text alone, so it never names a serving address.
//!
//! `tests/all/open_id_connect_published_url.rs` spans the HOSTS an issuer is registered
//! under, at one fixed serving address. This suite spans the other axis the rule generalises
//! over: the serving address itself — at create time and, independently, at read time — so a
//! read that derived any part of the `Url` from its OWN request is caught whatever that
//! request's authority happens to be. The rows therefore differ along the serving host and
//! port (two ports on one host, two hosts on one port, and a base carrying no port at all),
//! along whether the create and the read are served at the SAME address, and along the
//! issuer's own form (host alone, one path segment, nested segments, an issuer carrying a
//! port, an issuer AWS hosts, and an issuer whose authority is the very address the emulator
//! answers on).
//!
//! The awsQuery harness is `tests/all/user_lifecycle.rs`'s, the served router the one
//! `tests/all/open_id_connect_published_url.rs` owns, and the ARN derivation the one
//! `tests/all/open_id_connect_providers.rs` owns.

use smithy_server_runtime::EndpointUrl;

use crate::open_id_connect_providers::{expected_arn, issuer_of};
use crate::open_id_connect_published_url::served_router;
use crate::user_lifecycle::{call, element, elements};

/// The `host[:port]` of a served base — the authority a read could lift out of its own
/// serving endpoint.
fn authority_of(base: &str) -> &str {
    let after_scheme = base
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(base);
    after_scheme.split('/').next().unwrap_or(after_scheme)
}

/// Whether the registered issuer `registered` is hosted under one of AWS's own endpoint
/// zones, which is what decides whether a read announces it on this emulator's own address.
///
/// The zones are the shared list
/// (`service_common::data_plane_addressing::AWS_ENDPOINT_DNS_SUFFIXES`), read here through
/// the host of the registered issuer.
fn aws_hosted(registered: &str) -> bool {
    let host = issuer_of(registered)
        .split('/')
        .next()
        .unwrap_or_default()
        .split(':')
        .next()
        .unwrap_or_default();
    [".amazonaws.com", ".amazonaws.com.cn", ".api.aws", ".on.aws"]
        .iter()
        .any(|zone| host.ends_with(zone))
}

/// What a read must report for the provider registered as `registered` by a create served at
/// `created_at`: the registered host-and-path, on the authority of that create's own endpoint
/// when the issuer is one AWS hosts.
fn expected_url(registered: &str, created_at: &str) -> String {
    let stored = issuer_of(registered);
    if !aws_hosted(registered) {
        return stored.to_string();
    }
    let authority = authority_of(created_at);
    match stored.split_once('/') {
        Some((_host, path)) => format!("{authority}/{path}"),
        None => authority.to_string(),
    }
}

/// The addresses this emulator is served at across the suite: a loopback address with the
/// default data port, the same host on another port, another host on that same port, and a
/// host carrying no port at all. Every one is an `https` base, the only form an endpoint
/// takes (`smithy_server_runtime::EndpointUrl::parse`).
const SERVED_BASES: &[&str] = &[
    "https://127.0.0.1:9297",
    "https://127.0.0.1:34177",
    "https://localhost:9297",
    "https://emulator.example.internal",
];

/// The issuers registered, spanning the forms the rule holds over.
const REGISTERED: &[(&str, &str)] = &[
    ("a host alone", "https://server.example.org"),
    ("one path segment", "https://example.com/oidc"),
    (
        "nested path segments under an issuer AWS hosts",
        "https://oidc.eks.eu-west-1.amazonaws.com/id/EXAMPLED539D4633E53DE1B716D3041E",
    ),
    (
        "an issuer whose host carries a port",
        "https://idp.example.net:8443/auth/realms/main",
    ),
    (
        // The issuer's authority is the very address the first served base answers on, so
        // the registered value and the serving endpoint COINCIDE at create time and then
        // part company when the read is served elsewhere.
        "an issuer registered under this emulator's own authority",
        "https://127.0.0.1:9297/tenant-oidc",
    ),
];

/// RULE: a read reports what the create settled, whatever address the emulator is served at
/// when the provider is read.
#[tokio::test]
async fn the_reported_url_is_the_one_the_create_settled() {
    for (case, registered) in REGISTERED {
        let expected_arn = expected_arn(registered);

        for created_at in SERVED_BASES {
            // One account per pair, so the provider every read reports is this row's.
            let mut router = served_router(created_at);
            let (status, created) =
                call(&router, "CreateOpenIDConnectProvider", &[("Url", registered)]).await;
            assert_eq!(
                status, 200,
                "case {case:?} created at {created_at:?}: CreateOpenIDConnectProvider must \
                 succeed, got {status}: {created}"
            );
            let arn = element(&created, "OpenIDConnectProviderArn");
            assert_eq!(
                arn, expected_arn,
                "case {case:?} created at {created_at:?}: expected the ARN of the registered \
                 issuer {expected_arn:?}, got {arn:?}"
            );
            let settled = expected_url(registered, created_at);

            for read_at in SERVED_BASES {
                // The address this emulator answers on MOVES under the stored record — a
                // restart on another port is exactly this — and the provider is read again.
                router.set_url_base(EndpointUrl::parse(read_at).expect("a served endpoint"));

                let (status, read) = call(
                    &router,
                    "GetOpenIDConnectProvider",
                    &[("OpenIDConnectProviderArn", arn.as_str())],
                )
                .await;
                assert_eq!(
                    status, 200,
                    "case {case:?} created at {created_at:?}, read at {read_at:?}: \
                     GetOpenIDConnectProvider must succeed, got {status}: {read}"
                );
                let url = element(&read, "Url");
                assert_eq!(
                    url, settled,
                    "case {case:?} created at {created_at:?}, read at {read_at:?}: expected \
                     the issuer the create settled {settled:?}, got {url:?}"
                );
                let authority = authority_of(read_at);
                if !settled.contains(authority) {
                    assert!(
                        !url.contains(authority),
                        "case {case:?} created at {created_at:?}, read at {read_at:?}: \
                         expected the reported issuer to carry none of the READ's serving \
                         authority {authority:?}, got {url:?}"
                    );
                }

                // The listing reads the SAME record, so the ARN it reports names the issuer
                // the account registered, whatever a read announces it on.
                let (status, listed) = call(&router, "ListOpenIDConnectProviders", &[]).await;
                assert_eq!(
                    status, 200,
                    "case {case:?} created at {created_at:?}, read at {read_at:?}: \
                     ListOpenIDConnectProviders must succeed, got {status}: {listed}"
                );
                let arns = elements(&listed, "Arn");
                assert_eq!(
                    arns,
                    vec![expected_arn.clone()],
                    "case {case:?} created at {created_at:?}, read at {read_at:?}: expected \
                     the listing to report only {expected_arn:?}, got {arns:?}"
                );
            }
        }
    }
}

/// RULE: the registered issuer is the provider's identity, so a second create for it
/// collides on the text the request carried — whichever address either call was served at.
#[tokio::test]
async fn the_registered_issuer_collides_whatever_address_serves_the_second_create() {
    let registered = "https://oidc.eks.us-east-1.amazonaws.com/id/EXAMPLEB1C2D3E4F5A60718293A4B5C";
    for created_at in SERVED_BASES {
        let mut router = served_router(created_at);
        let (status, created) =
            call(&router, "CreateOpenIDConnectProvider", &[("Url", registered)]).await;
        assert_eq!(
            status, 200,
            "created at {created_at:?}: the first create must succeed, got {status}: {created}"
        );

        for retried_at in SERVED_BASES {
            router.set_url_base(EndpointUrl::parse(retried_at).expect("a served endpoint"));
            let (status, refused) =
                call(&router, "CreateOpenIDConnectProvider", &[("Url", registered)]).await;
            assert_eq!(
                status, 409,
                "created at {created_at:?}, retried at {retried_at:?}: a second create for the \
                 same issuer must be refused, got {status}: {refused}"
            );
            let message = element(&refused, "Message");
            let expected = format!("Provider with url {registered} already exists.");
            assert_eq!(
                message, expected,
                "created at {created_at:?}, retried at {retried_at:?}: expected the refusal to \
                 name the issuer the request carried, got {message:?}"
            );
        }
    }
}
