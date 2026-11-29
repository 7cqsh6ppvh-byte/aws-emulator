// SPDX-License-Identifier: CC0-1.0

//! The ADDRESS an ECR Public repository is published at is a public-registry NAME, and it is
//! the same name for every principal that reads it — never the socket a request arrived on.
//!
//! The rule under test: `Repository$repositoryUri` is "The URI for the repository. You can
//! use this URI for container image `push` and `pull` operations"
//! (`smithy_query(query="shape", shape="Repository")`), so it is a value a container client
//! DIALS and a registry client PARSES. It therefore carries a public-registry name — the
//! fixed `public.ecr.` labels every public-registry authority AWS publishes leads with, over
//! the DNS zone this emulator announces its own names in, and no port — then the registry's
//! alias and the repository's own name. Nothing of the REQUEST reaches it: not the
//! `host[:port]` the caller addressed, not the Region its credential scope names, and not the
//! principal that signed it.
//!
//! Only a cross-service suite can read that last part: who a request speaks for lives in
//! IAM's access-key registry and is published by `sts:GetCallerIdentity`, while `ecr-public`
//! composes the address — so an emulator that published a per-caller address would still pass
//! each crate's own tests. A client that creates a repository under one IAM user and hands the
//! URI to a build or a deploy running as ANOTHER is reading all three at once: if the two are
//! published different addresses, the second pushes to, or pulls from, something the first
//! never created.
//!
//! The rows vary what the rule generalises over: the PRINCIPAL (an IAM user allowed to create
//! repositories, a second IAM user allowed only to read them, and the account's own ambient
//! credential), the ENDPOINT each one addressed (the host an SDK client sends, a loopback
//! socket, a bracketed IPv6 literal, and no endpoint at all), the OPERATION publishing the
//! URI (the create, the filtered read, the unfiltered page), and the repository-name forms
//! the modelled `RepositoryName` pattern admits.
//!
//! The ZONE those fixed labels are written over — read off the address this emulator is
//! served at — is the other half of the rule, and it has its home in the ecr-public crate's
//! own `published_gallery_address` suite, which stands up one emulator per address form this
//! process is served at. It is read here only as the precondition this suite rests on: the
//! new ground below is that the address does not move with the caller.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_ecrpublic_spencerfrontendservice::state::{API_REGION, ARN_NAMESPACE};

// The awsQuery form encoder and the element readers this test crate already owns.
use crate::query_wire::{element, form_encode, opt_element};

/// The `X-Amz-Target` prefix of this service's awsJson1_1 wire, from the ecr-public crate's
/// `OPERATIONS.md` wire-protocol section.
const TARGET_PREFIX: &str = "SpencerFrontendService";

/// The access key id the administrative calls present. Neither STS nor IAM holds a record of
/// it, so it resolves to the account's own ambient identity — the position AWS account root
/// credentials are in, which carries no IAM policy and is not refused.
const ADMIN_KEY: &str = "AKIDECRPUBLICGALLERYADMIN";

/// The two fixed labels every public-registry authority AWS publishes leads with, spelled out
/// here rather than taken from the service crate, so a reworded prefix fails this suite.
const PUBLIC_REGISTRY_PREFIX: &str = "public.ecr.";

/// The public-registry NAME every URI this suite's emulator publishes carries: the fixed
/// labels over the loopback zone, which is the zone this emulator announces its own names in
/// while it is served at a loopback socket ([`SERVED_URL_BASE`]). Spelled out rather than
/// derived, so what is asserted is the name itself and not a recomputation of the
/// implementation's own reading.
const PUBLISHED_AUTHORITY: &str = "public.ecr.localhost";

/// The address this suite's emulator is served at.
const SERVED_URL_BASE: &str = "https://127.0.0.1:9297";

/// The grants the creating principal carries: it may create a repository and read one back.
const AUTHOR_GRANTS: &[&str] = &[
    "ecr-public:CreateRepository",
    "ecr-public:DescribeRepositories",
];

/// The grants the reading principal carries: it may only read, so the address it is published
/// cannot have come from a write of its own.
const READER_GRANTS: &[&str] = &["ecr-public:DescribeRepositories"];

/// The repository names the table creates, spanning the forms the modelled `RepositoryName`
/// pattern `^(?:[a-z0-9]+(?:[._-][a-z0-9]+)*/)*[a-z0-9]+(?:[._-][a-z0-9]+)*$` (length 2..205)
/// admits: a name at the shortest the bound allows, a flat one, one carrying each separator,
/// and a namespaced one whose own slash a reader must not mistake for the registry's.
/// Source: the model, via `smithy_query(query="shape", shape="RepositoryName")`.
const REPOSITORY_NAMES: [&str; 4] = ["ab", "nginx", "team.app_v1-2", "project-a/nginx-web-app"];

/// One endpoint a caller states it reached this emulator at — the `Host` field, which is
/// where a client writes the address it dialled, or nothing at all.
struct Addressed {
    case: &'static str,
    host: Option<String>,
}

/// The endpoints the readers address, spanning the forms a client reaches this emulator by.
/// None of them may reach the published name.
fn addressed() -> Vec<Addressed> {
    vec![
        Addressed {
            case: "the endpoint host an SDK client sends",
            host: Some(sdk_endpoint_host()),
        },
        Addressed {
            case: "a loopback socket a client dialled directly",
            host: Some("127.0.0.1:9297".to_string()),
        },
        Addressed {
            case: "a bracketed IPv6 loopback literal",
            host: Some("[::1]:38001".to_string()),
        },
        Addressed {
            case: "no endpoint on the request at all",
            host: None,
        },
    ]
}

/// The host an SDK client addresses this service at, which AWS publishes its own endpoint
/// under and this emulator does not answer at: a registry client can make no use of it, so no
/// published name is ever written in its zone.
fn sdk_endpoint_host() -> String {
    format!("api.ecr-public.{API_REGION}.amazonaws.com")
}

/// One emulator: ONE engine carrying ecr-public beside IAM and STS, exactly as
/// `core/router/src/lib.rs` mounts them, so the access keys `iam:CreateAccessKey` writes are
/// the ones STS resolves and the documents `iam:PutUserPolicy` wrote are the ones ecr-public
/// reads.
struct Emulator {
    router: MultiServiceRouter,
}

impl Emulator {
    /// An emulator served at [`SERVED_URL_BASE`].
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // Nothing here signs: the `Authorization` header carries only the credential scope,
        // which is where a service reads the caller's access key id from.
        router.set_request_authentication(false);
        router.set_url_base(
            ::smithy_server_runtime::EndpointUrl::parse(SERVED_URL_BASE)
                .expect("the base URL parses"),
        );
        router.register_service(
            service_com_amazonaws_ecrpublic_spencerfrontendservice::EmulatedService::new(
                Arc::clone(&engine),
            ),
        );
        router.register_service(
            service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(
                Arc::clone(&engine),
            ),
        );
        router.register_service(
            service_com_amazonaws_sts_awssecuritytokenservicev20110615::EmulatedService::new(
                engine,
            ),
        );
        Self { router }
    }

    /// One ecr-public call over awsJson1_1, signed by `access_key_id` and addressed to the
    /// endpoint `host` (or to none at all), which must answer 200.
    async fn ecr_public(
        &self,
        case: &str,
        access_key_id: &str,
        host: Option<&str>,
        operation: &str,
        body: Value,
    ) -> Value {
        let mut request = http::Request::builder()
            .method("POST")
            .uri("/")
            .header("content-type", "application/x-amz-json-1.1")
            .header("x-amz-target", format!("{TARGET_PREFIX}.{operation}"))
            .header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 Credential={access_key_id}/20260101/{API_REGION}\
                     /{ARN_NAMESPACE}/aws4_request, SignedHeaders=host;x-amz-target, \
                     Signature=00"
                ),
            );
        if let Some(host) = host {
            request = request.header("host", host);
        }
        let request = request
            .body(Bytes::from(
                serde_json::to_vec(&body).expect("the request body serializes"),
            ))
            .expect("a well-formed ecr-public request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let payload = response.into_body();
        let answered: Value = serde_json::from_slice(&payload).unwrap_or_else(|error| {
            panic!(
                "case {case:?}: {operation} answered a body that is not JSON ({error}): {:?}",
                String::from_utf8_lossy(&payload)
            )
        });
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from {operation}, got {status} with {answered}"
        );
        answered
    }

    /// One awsQuery call against `signing_name`, signed by `access_key_id`.
    async fn query(
        &self,
        access_key_id: &str,
        signing_name: &str,
        version: &str,
        action: &str,
        parameters: &[(&str, String)],
    ) -> (u16, String) {
        let mut body = format!("Action={action}&Version={version}");
        for (name, value) in parameters {
            body.push('&');
            body.push_str(name);
            body.push('=');
            body.push_str(&form_encode(value));
        }
        let request = http::Request::builder()
            .method("POST")
            .uri("/")
            .header("host", format!("{signing_name}.amazonaws.com"))
            .header("content-type", "application/x-www-form-urlencoded")
            .header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 Credential={access_key_id}/20260101/{API_REGION}/\
                     {signing_name}/aws4_request, SignedHeaders=host, Signature=00"
                ),
            )
            .body(Bytes::from(body))
            .expect("a well-formed awsQuery request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        (status, String::from_utf8_lossy(response.body()).to_string())
    }

    /// One administrative IAM action, which must succeed.
    async fn iam(&self, case: &str, action: &str, parameters: &[(&str, String)]) -> String {
        let (status, body) = self
            .query(ADMIN_KEY, "iam", "2010-05-08", action, parameters)
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the fixture {action} must succeed, got {status} {body}"
        );
        body
    }

    /// Create the IAM user `user_name` with exactly `actions` as its one inline policy, mint a
    /// long-term access key for it, and answer that key id — asserting on the way that
    /// `sts:GetCallerIdentity` reports the user the key was minted for, so every row below is
    /// a principal this emulator really resolves rather than an unknown key.
    async fn principal(&self, case: &str, user_name: &str, actions: &[&str]) -> String {
        let created = self
            .iam(case, "CreateUser", &[("UserName", user_name.to_string())])
            .await;
        let user_arn = element(&created, "Arn");
        self.iam(
            case,
            "PutUserPolicy",
            &[
                ("UserName", user_name.to_string()),
                ("PolicyName", "scoped".to_string()),
                ("PolicyDocument", inline_policy(actions)),
            ],
        )
        .await;
        let minted = self
            .iam(
                case,
                "CreateAccessKey",
                &[("UserName", user_name.to_string())],
            )
            .await;
        // The answer carries a minted secret, so a failure names the member rather than
        // quoting the body.
        let access_key_id = opt_element(&minted, "AccessKeyId")
            .unwrap_or_else(|| panic!("case {case:?}: CreateAccessKey must answer an AccessKeyId"));
        let (status, identity) = self
            .query(
                &access_key_id,
                "sts",
                "2011-06-15",
                "GetCallerIdentity",
                &[],
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from GetCallerIdentity, got {status} {identity}"
        );
        let reported = element(&identity, "Arn");
        assert_eq!(
            reported, user_arn,
            "case {case:?}: the minted key must speak for the user it was minted for, got \
             {reported:?}"
        );
        access_key_id
    }

    /// The PRIMARY alias of this account's registry, as `DescribeRegistries` reports it — the
    /// one place the alias is published, and so the segment every published URI must carry.
    async fn primary_registry_alias(&self, case: &str) -> String {
        let described = self
            .ecr_public(case, ADMIN_KEY, None, "DescribeRegistries", json!({}))
            .await;
        let registry = &described["registries"][0];
        registry["aliases"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default()
            .iter()
            .find(|alias| alias["primaryRegistryAlias"] == json!(true))
            .and_then(|alias| alias["name"].as_str())
            .map(str::to_string)
            .unwrap_or_else(|| {
                panic!(
                    "case {case:?}: expected one alias flagged primaryRegistryAlias, got \
                     {described}"
                )
            })
    }
}

/// An identity-based policy whose one statement Allows exactly `actions` on every resource.
fn inline_policy(actions: &[&str]) -> String {
    let listed = actions
        .iter()
        .map(|action| format!("\"{action}\""))
        .collect::<Vec<_>>()
        .join(",");
    format!(
        "{{\"Version\":\"2012-10-17\",\"Statement\":[{{\"Effect\":\"Allow\",\
         \"Action\":[{listed}],\"Resource\":\"*\"}}]}}"
    )
}

/// The `repositoryUri` a response carries for a repository, or a panic naming the case.
fn published_uri(case: &str, repository: &Value) -> String {
    repository["repositoryUri"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a repositoryUri, got {repository}"))
        .to_string()
}

/// Assert that `uri` is the address `name` is published at — the public-registry name over
/// the zone this emulator announces, the registry's `alias`, then the repository's own name —
/// and that nothing of the request that was answered reached it.
fn assert_published_uri(
    case: &str,
    uri: &str,
    alias: &str,
    name: &str,
    addressed: Option<&str>,
    access_key_id: &str,
) {
    assert_eq!(
        uri,
        format!("{PUBLISHED_AUTHORITY}/{alias}/{name}"),
        "case {case:?}: expected the public-registry name, the registry's alias and the \
         repository's own name, got {uri:?}"
    );
    let (published, _path) = uri
        .split_once('/')
        .unwrap_or_else(|| panic!("case {case:?}: {uri:?} names no path"));
    let zone = published
        .strip_prefix(PUBLIC_REGISTRY_PREFIX)
        .unwrap_or_else(|| {
            panic!("case {case:?}: expected {published:?} to lead with {PUBLIC_REGISTRY_PREFIX:?}")
        });
    assert!(
        !zone.is_empty() && zone.split('.').all(|label| !label.is_empty()),
        "case {case:?}: expected a real DNS zone behind the fixed labels, got {published:?}"
    );
    // Nothing of the socket this process happens to be bound on: a port and an address
    // literal both move with every boot, and a client reads the registry's own name out of
    // this value.
    assert!(
        !published.contains(':'),
        "case {case:?}: a registry's name carries no port, got {published:?}"
    );
    assert!(
        zone.parse::<std::net::IpAddr>().is_err(),
        "case {case:?}: a registry's name is not an address literal, got {published:?}"
    );
    // And nothing of the request that was answered: the endpoint it stated, the Region its
    // credential scope named, the principal it signed as, or the owning account — which is
    // published in `registryId` instead.
    if let Some(addressed) = addressed {
        assert!(
            !uri.contains(addressed),
            "case {case:?}: the endpoint {addressed:?} this call arrived at does not belong in \
             {uri:?}"
        );
    }
    let lowered = uri.to_ascii_lowercase();
    for (label, unwanted) in [
        ("the Region the caller signed for", API_REGION.to_string()),
        (
            "the principal that asked",
            access_key_id.to_ascii_lowercase(),
        ),
        (
            "the owning account",
            engine::EMULATOR_ACCOUNT_ID.to_string(),
        ),
    ] {
        assert!(
            !lowered.contains(&unwanted),
            "case {case:?}: {label} ({unwanted:?}) does not belong in {uri:?}"
        );
    }
}

/// The element of an unfiltered `DescribeRepositories` page that names `name`.
fn listed<'page>(case: &str, page: &'page Value, name: &str) -> &'page Value {
    page["repositories"]
        .as_array()
        .and_then(|repositories| {
            repositories
                .iter()
                .find(|repository| repository["repositoryName"] == json!(name))
        })
        .unwrap_or_else(|| panic!("case {case:?}: expected {name:?} among {page}"))
}

#[tokio::test]
async fn every_principal_is_published_the_same_gallery_address_for_a_repository() {
    let emulator = Emulator::new();
    let alias = emulator.primary_registry_alias("the registry's own alias").await;

    let author = emulator
        .principal("the creating principal", "gallery-author", AUTHOR_GRANTS)
        .await;
    let reader = emulator
        .principal("the reading principal", "gallery-reader", READER_GRANTS)
        .await;

    for name in REPOSITORY_NAMES {
        // The creating principal addresses the endpoint an SDK client sends, as a client
        // using the published endpoint does.
        let case = format!("CreateRepository of {name:?}");
        let created = emulator
            .ecr_public(
                &case,
                &author,
                Some(&sdk_endpoint_host()),
                "CreateRepository",
                json!({"repositoryName": name}),
            )
            .await;
        let published = published_uri(&case, &created["repository"]);
        assert_published_uri(
            &case,
            &published,
            &alias,
            name,
            Some(&sdk_endpoint_host()),
            &author,
        );

        // Every principal, on every endpoint, is published that same address — both through
        // the reader that names the repository and through the page that does not.
        for reading in addressed() {
            for (principal, access_key_id) in [
                ("the reading IAM user", reader.as_str()),
                ("the creating IAM user", author.as_str()),
                ("the account's own credential", ADMIN_KEY),
            ] {
                let case = format!("{principal} reading {name:?} at {}", reading.case);
                let named = emulator
                    .ecr_public(
                        &case,
                        access_key_id,
                        reading.host.as_deref(),
                        "DescribeRepositories",
                        json!({"repositoryNames": [name]}),
                    )
                    .await;
                let read = published_uri(&case, &named["repositories"][0]);
                assert_published_uri(
                    &case,
                    &read,
                    &alias,
                    name,
                    reading.host.as_deref(),
                    access_key_id,
                );
                assert_eq!(
                    read, published,
                    "case {case:?}: expected the address the create published, got {read:?}"
                );

                let page = emulator
                    .ecr_public(
                        &case,
                        access_key_id,
                        reading.host.as_deref(),
                        "DescribeRepositories",
                        json!({}),
                    )
                    .await;
                let paged = published_uri(&case, listed(&case, &page, name));
                assert_eq!(
                    paged, published,
                    "case {case:?}: expected the page to publish the address the create \
                     published, got {paged:?}"
                );
            }
        }
    }
}
