// SPDX-License-Identifier: CC0-1.0

//! The upload target an address-list import job publishes, end to end over the wire.
//!
//! Every assertion here goes through the real request path — `MultiServiceRouter::dispatch`
//! with `awsJson1_0` bodies, `POST /` and `X-Amz-Target: MailManagerSvc.<Operation>` for the
//! modelled operations, and a plain `PUT` of the published URL for the input file — so what
//! it pins is the emulator's HTTP behaviour, not an internal helper.
//!
//! RULE: an operation that hands back a URL for the caller to write to later answers a
//! PRE-SIGNED `https` URL on the endpoint this emulator is reached on: the path addresses the
//! object the write lands in, and the query carries the SigV4 presigning parameters
//! (`X-Amz-Algorithm`, `X-Amz-Credential`, `X-Amz-Date`, `X-Amz-Expires`,
//! `X-Amz-SignedHeaders`, `X-Amz-Signature`), so a client that reads the signature or the
//! expiry off the URL, or that checks a URL is pre-signed before using it, can proceed. The
//! host, the object the path addresses, the expiry and the signature are per-environment and
//! per-run values; the presence of the presigning query is the requirement.
//! `CreateAddressListImportJobResponse$PreSignedUrl` is the member this service publishes one
//! through (`smithy_query(query="operation",operation="CreateAddressListImportJob")`:
//! required, `@sensitive`).
//!
//! The table spans what that generalises over: both `ImportDataType` values the model
//! declares, several `JobName` shapes, more than one address list, and the regions a request
//! may be signed for — the locator is signed for the region the request carried, which is
//! the credential scope a client reads back off it.
//!
//! Nothing here waits for a clock, and nothing asserts on one: the only instant it reads is
//! the `X-Amz-Expires` the locator declares, which is a property of the URL rather than of
//! how fast the host runs.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_mailmanager_mailmanagersvc::state::IMPORT_JOB_UPLOAD_PLANE;
use service_com_amazonaws_mailmanager_mailmanagersvc::EmulatedService;
use smithy_server_runtime::{EndpointUrl, MultiServiceRouter};

/// The host the emulator of this test publishes its URLs on. A served emulator names its
/// data port here; a test names its own, so what the locator carries is the base the
/// emulator was told it is reached on.
const HOST: &str = "mail-manager.localhost:9297";

/// The signing name this service's requests carry, and so the service field of the
/// credential scope its locators are signed under
/// (`smithy_query(query="service_info")`: `sigv4Name` `ses`).
const SIGNING_NAME: &str = "ses";

/// The presigning query parameters a SigV4 pre-signed URL carries. AWS documents these as
/// the query string of a presigned request (`X-Amz-Algorithm`, `X-Amz-Credential`,
/// `X-Amz-Date`, `X-Amz-Expires`, `X-Amz-SignedHeaders`, `X-Amz-Signature`).
const PRESIGNING_PARAMETERS: [&str; 6] = [
    "X-Amz-Algorithm",
    "X-Amz-Credential",
    "X-Amz-Date",
    "X-Amz-Expires",
    "X-Amz-SignedHeaders",
    "X-Amz-Signature",
];

/// One emulator holding one MailManager service on one shared engine, reached on [`HOST`].
struct Harness {
    router: MultiServiceRouter,
}

impl Harness {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // The signature itself is not under test here, and the fixed test credential below
        // is not this process's signing key.
        router.set_request_authentication(false);
        // The base URL this emulator is reached on, which every URL it hands out names.
        router.set_url_base(
            EndpointUrl::parse(&format!("https://{HOST}")).expect("the test base URL parses"),
        );
        router.register_service(EmulatedService::new(engine));
        Self { router }
    }

    /// Call one operation signed for `region` and return `(http status, parsed body)`.
    async fn call_in(&self, region: &str, operation: &str, body: Value) -> (u16, Value) {
        let request = http::Request::builder()
            .method("POST")
            .uri("/")
            .header("host", HOST)
            .header("content-type", "application/x-amz-json-1.0")
            .header("x-amz-target", format!("MailManagerSvc.{operation}"))
            // A signed SDK request routes by its SigV4 credential scope, whose 4th field is
            // this service's signing name and whose 3rd is the region.
            .header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 \
                     Credential=AKIDEXAMPLE/20261021/{region}/{SIGNING_NAME}/aws4_request, \
                     SignedHeaders=host;x-amz-target, Signature=0000"
                ),
            )
            .body(bytes::Bytes::from(
                serde_json::to_vec(&body).expect("the request body serializes"),
            ))
            .expect("a valid HTTP request");

        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let parsed = if response.body().is_empty() {
            json!({})
        } else {
            serde_json::from_slice(response.body()).unwrap_or(Value::Null)
        };
        (status, parsed)
    }

    /// Create an address list and return its `AddressListId`.
    async fn create_address_list(&self, region: &str, name: &str) -> String {
        let (status, out) = self
            .call_in(region, "CreateAddressList", json!({ "AddressListName": name }))
            .await;
        assert_eq!(
            status, 200,
            "case {name:?}: expected CreateAddressList to answer 200, got {status} {out:?}"
        );
        out["AddressListId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {name:?}: no AddressListId in {out:?}"))
            .to_string()
    }

    /// `PUT` `file` to a published upload URL, exactly as a client follows a pre-signed one:
    /// the URL as it was handed out, presigning query and all.
    async fn follow(&self, url: &str, file: Vec<u8>) -> u16 {
        let path = url
            .split_once(HOST)
            .map(|(_, rest)| rest.to_string())
            .unwrap_or_else(|| panic!("the upload URL {url:?} must name the endpoint {HOST:?}"));
        let request = http::Request::builder()
            .method("PUT")
            .uri(&path)
            .header("host", HOST)
            .header("content-type", "text/csv")
            .body(bytes::Bytes::from(file))
            .expect("a valid HTTP request");
        self.router.dispatch(request).await.status().as_u16()
    }
}

/// The query of `url` as `(name, value)` pairs, as a client reads them.
fn query_of(url: &str) -> Vec<(String, String)> {
    let Some((_, query)) = url.split_once('?') else {
        return Vec::new();
    };
    query
        .split('&')
        .filter_map(|field| field.split_once('='))
        .map(|(name, value)| (name.to_string(), value.to_string()))
        .collect()
}

/// Every published upload target is a pre-signed URL on this emulator's own endpoint,
/// carrying the presigning query a client reads its signature and expiry from.
#[tokio::test]
async fn the_published_upload_target_is_a_presigned_url() {
    let harness = Harness::new();

    // Rows: the input formats the model declares, names across `JobName`'s pattern, two
    // address lists, and the regions the request is signed for.
    let rows: [(&str, &str, &str); 5] = [
        ("csv in eu-west-1", "CSV", "eu-west-1"),
        ("json in eu-west-1", "JSON", "eu-west-1"),
        ("csv in us-east-1", "CSV", "us-east-1"),
        ("json in ap-south-1", "JSON", "ap-south-1"),
        ("csv in us-gov-west-1", "CSV", "us-gov-west-1"),
    ];
    // Names across `JobName`'s modelled pattern `^[a-zA-Z0-9_.-]+$` and both its length
    // bounds (`smithy_query(query="shape",shape="JobName")`: length 1..255).
    let names: [String; 5] = [
        "import.job".to_string(),
        "import_job-2".to_string(),
        "j".to_string(),
        "0123456789".to_string(),
        "n".repeat(255),
    ];

    let mut locators: Vec<String> = Vec::new();
    for (index, (case, data_type, region)) in rows.into_iter().enumerate() {
        let address_list_id = harness
            .create_address_list(region, &format!("presign.list-{index}"))
            .await;
        let name = &names[index % names.len()];
        let (status, out) = harness
            .call_in(
                region,
                "CreateAddressListImportJob",
                json!({
                    "AddressListId": &address_list_id,
                    "Name": name,
                    "ImportDataFormat": { "ImportDataType": data_type },
                }),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected CreateAddressListImportJob to answer 200, got {status} \
             {out:?}"
        );
        let url = out["PreSignedUrl"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no PreSignedUrl in {out:?}"))
            .to_string();

        // The locator is an https URL on the endpoint this emulator publishes, addressing
        // this job's own upload object under this service's upload plane.
        let prefix = format!("https://{HOST}/_aws/{IMPORT_JOB_UPLOAD_PLANE}/");
        assert!(
            url.starts_with(&prefix),
            "case {case:?}: the locator must address {prefix:?}, got {url:?}"
        );
        let (path, _) = url.split_once('?').unwrap_or((url.as_str(), ""));
        let token = path.strip_prefix(&prefix).unwrap_or_default();
        assert!(
            token.len() > 2 && !token.contains('/'),
            "case {case:?}: the locator must address one upload object, got {url:?}"
        );

        // ...and it carries the presigning query, which is what makes it pre-signed.
        let query = query_of(&url);
        for parameter in PRESIGNING_PARAMETERS {
            let value = query
                .iter()
                .find(|(name, _)| name == parameter)
                .map(|(_, value)| value.as_str());
            assert!(
                value.is_some_and(|value| !value.is_empty()),
                "case {case:?}: the locator must carry a non-empty {parameter}, got {url:?}"
            );
        }
        let field = |parameter: &str| {
            query
                .iter()
                .find(|(name, _)| name == parameter)
                .map(|(_, value)| value.clone())
                .unwrap_or_default()
        };
        // The credential scope names the region the request was signed for and the service
        // the URL belongs to, percent-encoded as a query value.
        let credential = field("X-Amz-Credential");
        assert!(
            credential.contains(region) && credential.contains(SIGNING_NAME),
            "case {case:?}: X-Amz-Credential must scope the signature to {region}/\
             {SIGNING_NAME}, got {credential:?}"
        );
        assert_eq!(
            field("X-Amz-Algorithm"),
            "AWS4-HMAC-SHA256",
            "case {case:?}: unexpected signing algorithm, got {url:?}"
        );
        // The validity the service declares for this locator, in whole seconds, read off the
        // URL rather than off any clock.
        assert_eq!(
            field("X-Amz-Expires"),
            "3600",
            "case {case:?}: unexpected declared validity, got {url:?}"
        );
        let signature = field("X-Amz-Signature");
        assert!(
            signature.len() == 64 && signature.chars().all(|c| c.is_ascii_hexdigit()),
            "case {case:?}: X-Amz-Signature must be a SigV4 signature, got {signature:?}"
        );

        // The locator is REALLY SERVED: following it writes the input file.
        let status = harness.follow(&url, b"alice@example.com\n".to_vec()).await;
        assert_eq!(
            status, 200,
            "case {case:?}: a PUT of the input file to {url:?} must be accepted, got {status}"
        );

        // The job reports the target it was created with.
        let (status, read) = harness
            .call_in(
                region,
                "GetAddressListImportJob",
                json!({ "JobId": out["JobId"].as_str().unwrap_or_default() }),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected GetAddressListImportJob to answer 200, got {status} \
             {read:?}"
        );
        assert_eq!(
            read["PreSignedUrl"].as_str(),
            Some(url.as_str()),
            "case {case:?}: the job must report the locator it was created with, got {read:?}"
        );

        locators.push(url);
    }

    // No two jobs share a locator: each addresses its own upload object, and each signature
    // is over that object's own path.
    for (index, locator) in locators.iter().enumerate() {
        for (other_index, other) in locators.iter().enumerate() {
            assert!(
                index == other_index || locator != other,
                "two jobs must not share one locator, got {locator:?} twice"
            );
        }
    }
}
