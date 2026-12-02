// SPDX-License-Identifier: CC0-1.0

//! The SIGNATURE on the snapshot download URL `GetDeployablePatchSnapshotForInstance` hands
//! out.
//!
//! RULE: the address this service announces for a patch snapshot is a PRESIGNED one, and the
//! plane that serves it honours exactly what was signed — a fetch presenting the signature
//! this endpoint minted, inside the window it minted it for, reaches the plane and is
//! answered by it, while a fetch presenting no credential at all, a signature over another
//! address, a rewritten signature or a window that has closed is refused by the front door
//! before the plane sees it. That is what the object this plane stands in for is served under
//! on the real service: `SnapshotDownloadUrl` is "a pre-signed Amazon Simple Storage Service
//! (Amazon S3) URL", and S3 verifies a presigned URL's signature and its expiry on every
//! fetch.
//!
//! The rows differ along what the rule generalises over: which part of the signed address a
//! fetch presents differently (nothing, the path, the signature, the window) and whether the
//! front door is verifying signatures at all — the control being the router every other suite
//! of this crate drives, which has request authentication off, where the same unsigned fetch
//! reaches the plane and is answered the object it does not hold.
//!
//! Nothing here is a value of one run: the address is built by this service's own reading of
//! the snapshot object path, and the signature by the emulator's own signer under the
//! credentials the front door hands out.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use emulator_server::request_authentication::{presign_url, PresignTarget, VendedCredentials};
use service_com_amazonaws_ssm_amazonssm::{state, EmulatedService};
use smithy_server_runtime::MultiServiceRouter;

/// The Region the address below is signed for, and the Region its bucket names.
const REGION: &str = "us-east-1";

/// The endpoint the address is signed over, which is the host a fetch of it presents.
const ENDPOINT_HOST: &str = "ssm.us-east-1.amazonaws.com";

/// This service's signing name, which the credential scope of a signature it verifies names.
const SIGNING_NAME: &str = "ssm";

/// The node the addressed snapshot was taken for: the form the modelled `InstanceId` pattern
/// admits (`^(^i-(\w{8}|\w{17})$)|(^mi-\w{17}$)$`).
const NODE: &str = "i-0123456789abcdef0";

/// The snapshot's own id: the 36-character UUID form the modelled `SnapshotId` requires.
const SNAPSHOT: &str = "11111111-2222-3333-4444-555555555555";

/// A key component of the form this endpoint mints for a snapshot object
/// (`state::patch_snapshots::mint_object_key`, a UUID). No snapshot is held under it, which
/// is what makes a fetch that PASSES verification answerable by the plane and no more: the
/// object it does not hold.
const OBJECT_KEY: &str = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";

/// A second key component, so an address can be signed for one object and presented for
/// another.
const OTHER_OBJECT_KEY: &str = "bbbbbbbb-cccc-dddd-eeee-ffffffffffff";

/// The window a presigned address below is signed for. Generous: what a row tests is which
/// address was signed, not how fast the host runs.
const WINDOW: Duration = Duration::from_secs(900);

/// One emulator serving Systems Manager, with request authentication as `verifying` says.
fn router(verifying: bool) -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(verifying);
    router.register_service(EmulatedService::new(engine));
    router
}

/// The credentials that router's front door hands out, which are the ones a presigned address
/// it verifies is signed with.
fn vended(router: &MultiServiceRouter) -> (String, String) {
    router
        .vended_credentials()
        .into_iter()
        .find_map(|credential| match credential {
            VendedCredentials::AwsAccessKey {
                access_key_id,
                secret_access_key,
            } => Some((access_key_id, secret_access_key)),
            _ => None,
        })
        .expect("a verifying front door hands out an access key")
}

/// The path the snapshot object of `object_key` is addressed at, as this service lays it out.
fn snapshot_path(object_key: &str) -> String {
    state::patch_snapshots::snapshot_object_path(REGION, NODE, SNAPSHOT, object_key)
}

/// The presigned address of `path`, signed at `signed_at` for [`WINDOW`] with `credentials`.
fn presigned(path: &str, credentials: &(String, String), signed_at: SystemTime) -> String {
    presign_url(
        &PresignTarget {
            endpoint: &format!("https://{ENDPOINT_HOST}"),
            method: "GET",
            signing_name: SIGNING_NAME,
            region: REGION,
            path,
            query: &[],
            headers: &[],
        },
        &credentials.0,
        &credentials.1,
        signed_at,
        WINDOW.as_secs(),
    )
    .expect("the snapshot address signs")
}

/// Follow `uri` the way a client follows an announced URL: no credential of its own beyond
/// what the address carries, and the host the address names.
async fn fetch(router: &MultiServiceRouter, uri: &str) -> (u16, String) {
    let request = ::http::Request::builder()
        .method("GET")
        .uri(uri)
        .header("host", ENDPOINT_HOST)
        .body(bytes::Bytes::new())
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let body = String::from_utf8_lossy(&response.into_body()).to_string();
    (status, body)
}

/// `signature` with one hex digit rewritten: still a SHA-256 signature's shape, and not the
/// signature of this address.
fn flipped(signature: &str) -> String {
    signature
        .chars()
        .enumerate()
        .map(|(at, digit)| match (at, digit) {
            (0, '0') => '1',
            (0, _) => '0',
            (_, digit) => digit,
        })
        .collect()
}

/// The value query field `name` carries in `uri`.
fn field(uri: &str, name: &str) -> String {
    uri.split_once('?')
        .map(|(_path, query)| query)
        .unwrap_or_default()
        .split('&')
        .filter_map(|pair| pair.split_once('='))
        .find_map(|(carried, value)| (carried == name).then(|| value.to_string()))
        .unwrap_or_default()
}

/// `uri` with query field `name` set to `value`, every other pair left byte-identical.
fn with_field(uri: &str, name: &str, value: &str) -> String {
    let (path, query) = uri.split_once('?').expect("a presigned address has a query");
    let rewritten: Vec<String> = query
        .split('&')
        .map(|pair| match pair.split_once('=') {
            Some((carried, _)) if carried == name => format!("{carried}={value}"),
            _ => pair.to_string(),
        })
        .collect();
    format!("{path}?{}", rewritten.join("&"))
}

/// A verifying front door serves the snapshot plane only to the address it signed.
///
/// The rows differ along which part of the signed address the fetch presents differently.
/// The one that is HONOURED reaches the plane, which answers for the object it does not hold
/// — the proof that verification passed and the request was dispatched, rather than refused
/// ahead of it.
#[tokio::test]
async fn a_snapshot_fetch_is_served_only_under_the_signature_this_endpoint_minted() {
    let router = router(true);
    let credentials = vended(&router);
    let path = snapshot_path(OBJECT_KEY);
    let announced = presigned(&path, &credentials, SystemTime::now());

    // (case, the address presented, the status it is answered with)
    let rows: Vec<(&str, String, u16)> = vec![
        ("the address as signed", announced.clone(), 404),
        ("no credential at all", format!("https://{ENDPOINT_HOST}{path}"), 403),
        (
            "this signature over another object's address",
            announced.replace(OBJECT_KEY, OTHER_OBJECT_KEY),
            403,
        ),
        (
            "one digit of the signature rewritten",
            with_field(
                &announced,
                "X-Amz-Signature",
                &flipped(&field(&announced, "X-Amz-Signature")),
            ),
            403,
        ),
        (
            "the window rewritten after signing",
            with_field(&announced, "X-Amz-Expires", "60"),
            403,
        ),
        (
            "an address whose window has closed",
            presigned(
                &path,
                &credentials,
                SystemTime::now() - WINDOW - Duration::from_secs(60),
            ),
            403,
        ),
    ];

    for (case, presented, expected) in rows {
        let (status, body) = fetch(&router, &presented).await;
        assert_eq!(
            status, expected,
            "case {case:?}: expected HTTP {expected}, got {status} with {body:?}"
        );
        assert!(
            !body.contains("snapshotId"),
            "case {case:?}: no answer here may carry a snapshot document, got {body:?}"
        );
    }
}

/// The control: the claim and the routing of that plane are unchanged, so where the front
/// door verifies nothing, the same unsigned fetch reaches the plane and is answered the
/// object it does not hold.
///
/// It is the router every other suite of this crate drives, which is why the refusals above
/// are the verification's and not a request this service stopped claiming.
#[tokio::test]
async fn an_unverified_front_door_routes_the_same_fetch_to_the_snapshot_plane() {
    let router = router(false);
    let path = snapshot_path(OBJECT_KEY);
    let (status, body) = fetch(&router, &format!("https://{ENDPOINT_HOST}{path}")).await;
    assert_eq!(
        status, 404,
        "the plane answers for the object it does not hold, got {status} with {body:?}"
    );
    assert!(
        body.contains("NoSuchKey"),
        "the plane's own answer names the key it holds none for, got {body:?}"
    );
}
