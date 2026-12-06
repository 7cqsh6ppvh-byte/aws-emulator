// SPDX-License-Identifier: CC0-1.0

//! The `Url` a read of an IAM OIDC provider REPORTS, end to end over the awsQuery wire.
//!
//! RULE: a provider's reported URL is the registered issuer with its `https://` scheme
//! removed — "the URL of the identity provider … should correspond to the iss claim in the
//! provider's OpenID Connect ID tokens" (`CreateOpenIDConnectProvider$Url`) — announced on
//! the address THIS emulator is reached at whenever the registered issuer sits under one of
//! AWS's own endpoint zones. Such an issuer belongs to a service this emulator emulates, and
//! that service publishes the issuer at this emulator's endpoint with the path AWS gives it
//! kept as it is, so the announced authority is the one the provider's discovery document and
//! key set are served on — which is what a relying party does with the value: it fetches
//! `<Url>/.well-known/openid-configuration`. Every other registered issuer names an identity
//! provider OUTSIDE the emulated partition, which nothing here hosts, and is reported exactly
//! as registered. The path, the port and every other character after the authority are the
//! registered ones either way.
//!
//! The URL is also the provider's identity: its ARN is derived from the registered text, and
//! "you cannot register the same provider multiple times in a single Amazon Web Services
//! account", so the ARN names the registered issuer whatever the read announces, and the
//! second create for one issuer collides on the text the request carried.
//!
//! The suite is a TABLE whose rows differ along what the rule generalises over: whether the
//! host is one AWS itself publishes an endpoint at, which service's endpoint it is, which AWS
//! endpoint zone it sits in, how many path segments the issuer carries, whether it carries a
//! path or a port at all, and whether the host is a third-party one.
//!
//! The awsQuery harness is `tests/all/user_lifecycle.rs`'s, driven here against a router
//! SERVED at an address — which is what the production router is, and what gives the
//! announced authority a host to name.

use std::sync::Arc;

use smithy_server_runtime::{EndpointUrl, MultiServiceRouter};

use crate::user_lifecycle::{account_id, call, element};

/// The address the emulator under test is served at: a loopback address with a port, the one
/// form a client on this machine can reach.
const SERVED_BASE: &str = "https://127.0.0.1:9297";

/// Its `host:port` — the authority a read announces an AWS-hosted issuer on, and the one no
/// third-party issuer may acquire.
const SERVED_AUTHORITY: &str = "127.0.0.1:9297";

/// A router serving only this service over one shared engine, SERVED at `base` — the state
/// the production router is in once the data port is bound.
///
/// `base` is a parameter rather than [`SERVED_BASE`] because the serving address is itself an
/// axis the rule generalises over, which
/// `tests/all/open_id_connect_url_survives_the_serving_address.rs` spans by taking this same
/// constructor with every address in its table.
pub(crate) fn served_router(base: &str) -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.set_url_base(EndpointUrl::parse(base).expect("a served endpoint"));
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(engine),
    );
    router
}

/// One row: the issuer URL the create registers, the `Url` every read must report, and the
/// resource portion of the ARN the create derives.
struct Reported {
    case: &'static str,
    /// The `Url` the create carries, scheme included, as a caller supplies one.
    registered: &'static str,
    /// What a read must report, with no scheme, for a provider created and read at
    /// [`SERVED_BASE`].
    reported: &'static str,
    /// The registered host-and-path, which the provider's ARN names whatever the read
    /// announces.
    identity: &'static str,
}

/// Rows spanning the hosts an issuer is registered under. The AWS endpoint zones are the
/// shared list (`service_common::data_plane_addressing::AWS_ENDPOINT_DNS_SUFFIXES`), which
/// carries `api.aws` and `amazonaws.com.cn` beside `amazonaws.com`.
const REPORTED: &[Reported] = &[
    Reported {
        case: "a user-pool issuer of a service this emulator also emulates",
        registered: "https://cognito-idp.us-west-2.amazonaws.com/us-west-2_A1b2C3d4E",
        reported: "127.0.0.1:9297/us-west-2_A1b2C3d4E",
        identity: "cognito-idp.us-west-2.amazonaws.com/us-west-2_A1b2C3d4E",
    },
    Reported {
        case: "an issuer of another AWS service, with several path segments",
        registered: "https://oidc.eks.eu-west-1.amazonaws.com/id/7A1B2C3D4E5F",
        reported: "127.0.0.1:9297/id/7A1B2C3D4E5F",
        identity: "oidc.eks.eu-west-1.amazonaws.com/id/7A1B2C3D4E5F",
    },
    Reported {
        case: "an AWS-hosted issuer carrying no path at all",
        registered: "https://oidc.eks.us-east-1.amazonaws.com",
        reported: "127.0.0.1:9297",
        identity: "oidc.eks.us-east-1.amazonaws.com",
    },
    Reported {
        case: "an AWS-hosted issuer in the dual-stack endpoint zone",
        registered: "https://oidc.eks.us-east-2.api.aws/id/9F8E7D6C5B4A",
        reported: "127.0.0.1:9297/id/9F8E7D6C5B4A",
        identity: "oidc.eks.us-east-2.api.aws/id/9F8E7D6C5B4A",
    },
    Reported {
        case: "an AWS-hosted issuer in the China partition's endpoint zone",
        registered: "https://cognito-idp.cn-north-1.amazonaws.com.cn/cn-north-1_A1b2C3d4E",
        reported: "127.0.0.1:9297/cn-north-1_A1b2C3d4E",
        identity: "cognito-idp.cn-north-1.amazonaws.com.cn/cn-north-1_A1b2C3d4E",
    },
    Reported {
        case: "a third-party issuer",
        registered: "https://server.example.com/oidc",
        reported: "server.example.com/oidc",
        identity: "server.example.com/oidc",
    },
    Reported {
        case: "a third-party host that merely ends in an AWS zone's label",
        registered: "https://amazonaws.com.example.net/oidc",
        reported: "amazonaws.com.example.net/oidc",
        identity: "amazonaws.com.example.net/oidc",
    },
    Reported {
        case: "an issuer whose host carries a port",
        registered: "https://server.example.com:8443/oidc",
        reported: "server.example.com:8443/oidc",
        identity: "server.example.com:8443/oidc",
    },
];

/// RULE: the `Url` a read reports is the registered host-and-path on the authority this
/// emulator answers on for an issuer AWS hosts, and the registered host-and-path itself for
/// any other — while the provider's ARN names the registered issuer in both cases.
#[tokio::test]
async fn a_read_reports_the_issuer_on_an_address_that_serves_it() {
    for row in REPORTED {
        // One account per row, so the provider a read reports is this row's.
        let router = served_router(SERVED_BASE);
        let (status, created) = call(
            &router,
            "CreateOpenIDConnectProvider",
            &[("Url", row.registered)],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {:?}: CreateOpenIDConnectProvider must succeed, got {status}: {created}",
            row.case
        );

        // The provider's identity is the URL as it was REGISTERED, and the ARN is derived
        // from it.
        let arn = element(&created, "OpenIDConnectProviderArn");
        let expected_arn = format!(
            "arn:aws:iam::{}:oidc-provider/{}",
            account_id(),
            row.identity
        );
        assert_eq!(
            arn, expected_arn,
            "case {:?}: expected the ARN {expected_arn:?} of the registered issuer, got \
             {arn:?}",
            row.case
        );

        // Two reads, because what a provider reports must not move under a caller that read
        // it twice — and a third after a WRITE on the provider that is not about its URL, so
        // a registration whose client IDs change still reports one issuer.
        for attempt in 1..=3 {
            if attempt == 3 {
                let (status, added) = call(
                    &router,
                    "AddClientIDToOpenIDConnectProvider",
                    &[
                        ("OpenIDConnectProviderArn", arn.as_str()),
                        ("ClientID", "sts.amazonaws.com"),
                    ],
                )
                .await;
                assert_eq!(
                    status, 200,
                    "case {:?}: AddClientIDToOpenIDConnectProvider must succeed, got {status}: \
                     {added}",
                    row.case
                );
            }
            let (status, body) = call(
                &router,
                "GetOpenIDConnectProvider",
                &[("OpenIDConnectProviderArn", arn.as_str())],
            )
            .await;
            assert_eq!(
                status, 200,
                "case {:?}: read {attempt} must succeed, got {status}: {body}",
                row.case
            );
            let url = element(&body, "Url");
            assert_eq!(
                url, row.reported,
                "case {:?}: expected read {attempt} to report {:?}, got {url:?}",
                row.case, row.reported
            );
            // An issuer this emulator does not host keeps its own authority, so it never
            // acquires this emulator's address.
            if row.reported == row.identity {
                assert!(
                    !url.contains(SERVED_AUTHORITY),
                    "case {:?}: expected read {attempt} to carry none of this emulator's own \
                     address {SERVED_AUTHORITY:?}, got {url:?}",
                    row.case
                );
            } else {
                assert!(
                    url.starts_with(SERVED_AUTHORITY),
                    "case {:?}: expected read {attempt} to announce the issuer on \
                     {SERVED_AUTHORITY:?}, got {url:?}",
                    row.case
                );
            }
        }
    }
}

/// RULE: the registered URL is the provider's identity, so registering the SAME issuer twice
/// collides on the issuer the request named.
#[tokio::test]
async fn the_registered_issuer_is_the_providers_identity() {
    let router = served_router(SERVED_BASE);
    let issuer = "https://cognito-idp.us-west-2.amazonaws.com/us-west-2_Z9y8X7w6V";
    let (status, created) = call(&router, "CreateOpenIDConnectProvider", &[("Url", issuer)]).await;
    assert_eq!(
        status, 200,
        "the first create must succeed, got {status}: {created}"
    );

    let (status, refused) = call(&router, "CreateOpenIDConnectProvider", &[("Url", issuer)]).await;
    assert_eq!(
        status, 409,
        "a second create for the same issuer must be refused, got {status}: {refused}"
    );
    let message = element(&refused, "Message");
    let expected = format!("Provider with url {issuer} already exists.");
    assert_eq!(
        message, expected,
        "expected the refusal to name the issuer the request carried, got {message:?}"
    );
}
