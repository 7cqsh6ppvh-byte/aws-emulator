// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the REGION a domain's segment membership event stream belongs to:
//! `AssociateStreamForSegments`, `GetStreamForSegments` and
//! `DisassociateStreamForSegments`.
//!
//! The rule under test: the association is a configuration OF the domain, and a domain is a
//! regional resource, so an association exists only in the Region the domain it was made
//! under lives in. A request of this surface signed for any other Region reaches no such
//! domain — `ResourceNotFoundException` (404) naming the domain, with nothing stored and
//! nothing changed — and the same name in two Regions is two domains, each holding its own
//! association: associating, reading, disassociating and re-associating in one Region leaves
//! every other Region's record exactly as it was.
//!
//! The rows differ along what the rule generalises over: the Region a request is signed for
//! (the one the domain lives in, three others, in both directions), which operation of the
//! surface is called, and which destination and role each Region's own association names.
//!
//! The requests are built here rather than through this crate's shared harness because what
//! they vary is the Region the SigV4 credential scope names, which that harness fixes — the
//! same reason `tests/all/region_scoped_domains.rs` builds its own.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_customerprofiles_customerprofiles_20200815::state::{
    SEGMENT_STREAM_STATE_RUNNING, SEGMENT_STREAM_STATE_STOPPED,
};
use service_com_amazonaws_customerprofiles_customerprofiles_20200815::EmulatedService;

/// The Region the domain under test is created in.
const REGION: &str = "us-east-1";

/// The domain name every row addresses. Within the model's `name` constraints —
/// @length(1..64), pattern "^[a-zA-Z0-9_-]+$".
const DOMAIN: &str = "stream_region_dom";

/// One emulator behind the real router, reachable from any Region: a single shared engine, so
/// every request in a test observes the same state.
struct Emulator {
    router: MultiServiceRouter,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // The signature itself is not under test; the credential scope is what routes a
        // request to this service and carries the Region it was signed for.
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(engine));
        Self { router }
    }

    /// One request signed for `region`.
    async fn send(
        &self,
        region: &str,
        method: &str,
        path: &str,
        body: Option<Value>,
    ) -> (u16, Value) {
        let payload = match &body {
            Some(value) => bytes::Bytes::from(serde_json::to_vec(value).expect("serialize body")),
            None => bytes::Bytes::new(),
        };
        let authorization = format!(
            "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{region}/profile/aws4_request, \
             SignedHeaders=host, Signature=0"
        );
        let request = http::Request::builder()
            .method(method)
            .uri(format!("https://profile.{region}.amazonaws.com{path}"))
            .header("authorization", authorization)
            .header("content-type", "application/json")
            .body(payload)
            .expect("build request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let value = if response.body().is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(response.body()).unwrap_or(Value::Null)
        };
        (status, value)
    }

    /// `CreateDomain` in `region`, asserting it succeeded.
    async fn create_domain(&self, region: &str, domain: &str) {
        let (status, body) = self
            .send(
                region,
                "POST",
                &format!("/domains/{domain}"),
                Some(json!({ "DefaultExpirationDays": 90 })),
            )
            .await;
        assert_eq!(
            status, 200,
            "CreateDomain {domain:?} in {region}: expected 200, got {status} {body:?}"
        );
    }

    /// `AssociateStreamForSegments`: `POST /domains/{DomainName}/segment-streams`.
    async fn associate(
        &self,
        region: &str,
        domain: &str,
        destination: &str,
        role: &str,
    ) -> (u16, Value) {
        self.send(
            region,
            "POST",
            &format!("/domains/{domain}/segment-streams"),
            Some(json!({ "DestinationArn": destination, "DestinationRoleArn": role })),
        )
        .await
    }

    /// `GetStreamForSegments`: `GET /domains/{DomainName}/segment-streams`.
    async fn get(&self, region: &str, domain: &str) -> (u16, Value) {
        self.send(region, "GET", &format!("/domains/{domain}/segment-streams"), None)
            .await
    }

    /// `DisassociateStreamForSegments`: `DELETE /domains/{DomainName}/segment-streams`.
    async fn disassociate(&self, region: &str, domain: &str) -> (u16, Value) {
        self.send(
            region,
            "DELETE",
            &format!("/domains/{domain}/segment-streams"),
            None,
        )
        .await
    }
}

/// The wire error code restJson1 carries in the body's `__type` discriminator.
fn error_code(body: &Value) -> &str {
    body.get("__type").and_then(Value::as_str).unwrap_or("")
}

/// The `Message` member of a modelled error body.
fn error_message(body: &Value) -> &str {
    body.get("Message")
        .or_else(|| body.get("message"))
        .and_then(Value::as_str)
        .unwrap_or("")
}

/// The Regions other than [`REGION`] every refusal row is signed for: another Region of the
/// same partition, one on another continent, and one of another partition.
const OTHER_REGIONS: [&str; 3] = ["eu-west-1", "ap-south-1", "cn-north-1"];

/// RULE: a domain is a regional resource, so its segment event stream is configured and read
/// only through the Region the domain lives in — every operation of the surface signed for
/// another Region answers `ResourceNotFoundException` (404) for the domain, stores nothing
/// and changes nothing.
#[tokio::test]
async fn a_segment_stream_is_reachable_only_from_the_region_its_domain_lives_in() {
    let emulator = Emulator::new();
    emulator.create_domain(REGION, DOMAIN).await;

    let destination = "arn:aws:kinesis:us-east-1:000000000000:stream/segment-events";
    let role = "arn:aws:iam::000000000000:role/CustomerProfilesSegmentStream";
    let expected_message = format!("Domain with name {DOMAIN} could not be found");

    // Before any association: every operation signed for another Region reports the DOMAIN as
    // absent there, rather than reporting an absent stream of a domain it can see.
    for region in OTHER_REGIONS {
        for (operation, (status, refused)) in [
            (
                "AssociateStreamForSegments",
                emulator
                    .associate(region, DOMAIN, destination, role)
                    .await,
            ),
            ("GetStreamForSegments", emulator.get(region, DOMAIN).await),
            (
                "DisassociateStreamForSegments",
                emulator.disassociate(region, DOMAIN).await,
            ),
        ] {
            assert_eq!(
                (status, error_code(&refused), error_message(&refused)),
                (404, "ResourceNotFoundException", expected_message.as_str()),
                "case {region} {operation}: expected 404 ResourceNotFoundException \
                 {expected_message:?}, got {status} {refused:?}"
            );
        }
    }

    // The association made in the domain's own Region is served and reads back there.
    let (status, body) = emulator
        .associate(REGION, DOMAIN, destination, role)
        .await;
    assert_eq!(
        status, 200,
        "case {REGION}: expected AssociateStreamForSegments 200, got {status} {body:?}"
    );
    let (status, running) = emulator.get(REGION, DOMAIN).await;
    assert_eq!(
        (
            status,
            running.get("DestinationArn").and_then(Value::as_str),
            running.get("DestinationRoleArn").and_then(Value::as_str),
            running.get("State").and_then(Value::as_str)
        ),
        (
            200,
            Some(destination),
            Some(role),
            Some(SEGMENT_STREAM_STATE_RUNNING)
        ),
        "case {REGION}: expected the stored association readable, got {status} {running:?}"
    );

    // None of the other Regions can see it, and none of them can change it: an association
    // or a disassociation signed for another Region is refused and the record stays as it is.
    for region in OTHER_REGIONS {
        for (operation, (status, refused)) in [
            (
                "GetStreamForSegments",
                emulator.get(region, DOMAIN).await,
            ),
            (
                "AssociateStreamForSegments",
                emulator
                    .associate(
                        region,
                        DOMAIN,
                        "arn:aws:kinesis:eu-west-1:000000000000:stream/elsewhere",
                        "arn:aws:iam::000000000000:role/elsewhere",
                    )
                    .await,
            ),
            (
                "DisassociateStreamForSegments",
                emulator.disassociate(region, DOMAIN).await,
            ),
        ] {
            assert_eq!(
                (status, error_code(&refused), error_message(&refused)),
                (404, "ResourceNotFoundException", expected_message.as_str()),
                "case {region} {operation}: expected 404 ResourceNotFoundException \
                 {expected_message:?}, got {status} {refused:?}"
            );
        }
        let (status, after) = emulator.get(REGION, DOMAIN).await;
        assert_eq!(
            (status, &after),
            (200, &running),
            "case {region}: a request signed for another Region must leave the association \
             in {REGION} untouched"
        );
    }
}

/// RULE: a `DomainName` is unique within one Region only, so the same name in two Regions is
/// two domains, each holding its own association: what is associated, read, stopped and
/// re-associated in one Region is invisible to every other.
#[tokio::test]
async fn the_same_domain_name_in_two_regions_holds_two_independent_segment_streams() {
    let emulator = Emulator::new();

    // (the Region, the destination and the role that Region's own association names) — the
    // rows differ in the Region, the partition the destination lives in, and the form of the
    // role's path.
    let rows: [(&str, &str, &str); 3] = [
        (
            REGION,
            "arn:aws:kinesis:us-east-1:000000000000:stream/here",
            "arn:aws:iam::000000000000:role/here",
        ),
        (
            "eu-west-1",
            "arn:aws:kinesis:eu-west-1:123456789012:stream/there-2",
            "arn:aws:iam::123456789012:role/service-role/there",
        ),
        (
            "cn-north-1",
            "arn:aws-cn:kinesis:cn-north-1:210987654321:stream/far",
            "arn:aws:iam::210987654321:role/far",
        ),
    ];

    for (region, destination, role) in rows {
        emulator.create_domain(region, DOMAIN).await;
        let (status, body) = emulator
            .associate(region, DOMAIN, destination, role)
            .await;
        assert_eq!(
            status, 200,
            "case {region}: expected AssociateStreamForSegments 200, got {status} {body:?}"
        );
    }

    // Each Region answers from its own record, never from another's.
    for (region, destination, role) in rows {
        let (status, read) = emulator.get(region, DOMAIN).await;
        assert_eq!(
            (
                status,
                read.get("DomainName").and_then(Value::as_str),
                read.get("DestinationArn").and_then(Value::as_str),
                read.get("DestinationRoleArn").and_then(Value::as_str),
                read.get("State").and_then(Value::as_str)
            ),
            (
                200,
                Some(DOMAIN),
                Some(destination),
                Some(role),
                Some(SEGMENT_STREAM_STATE_RUNNING)
            ),
            "case {region}: expected that Region's own association, got {status} {read:?}"
        );
    }

    // Stopping one Region's stream stops that one only.
    let (stopped_region, stopped_destination, stopped_role) = rows[1];
    let (status, body) = emulator.disassociate(stopped_region, DOMAIN).await;
    assert_eq!(
        status, 200,
        "case {stopped_region}: expected DisassociateStreamForSegments 200, got {status} \
         {body:?}"
    );
    for (region, destination, _) in rows {
        let expected_state = if region == stopped_region {
            SEGMENT_STREAM_STATE_STOPPED
        } else {
            SEGMENT_STREAM_STATE_RUNNING
        };
        let (status, read) = emulator.get(region, DOMAIN).await;
        assert_eq!(
            (
                status,
                read.get("State").and_then(Value::as_str),
                read.get("DestinationArn").and_then(Value::as_str)
            ),
            (200, Some(expected_state), Some(destination)),
            "case {region}: expected State {expected_state:?} with its own destination, got \
             {status} {read:?}"
        );
    }

    // The stopped Region takes a new association, which replaces ITS record and no other's —
    // and the Regions still publishing keep refusing a second association, since each of them
    // holds one that is still publishing.
    let replacement = "arn:aws:kinesis:eu-west-1:123456789012:stream/after-stop";
    let (status, body) = emulator
        .associate(stopped_region, DOMAIN, replacement, stopped_role)
        .await;
    assert_eq!(
        status, 200,
        "case {stopped_region}: expected an association after the stop to answer 200, got \
         {status} {body:?}"
    );
    let (status, replaced) = emulator.get(stopped_region, DOMAIN).await;
    assert_eq!(
        (
            status,
            replaced.get("DestinationArn").and_then(Value::as_str),
            replaced.get("State").and_then(Value::as_str),
            replaced.get("DisassociatedAt")
        ),
        (
            200,
            Some(replacement),
            Some(SEGMENT_STREAM_STATE_RUNNING),
            None
        ),
        "case {stopped_region}: expected the stopped record replaced, got {status} \
         {replaced:?}"
    );
    assert_ne!(
        replaced.get("DestinationArn").and_then(Value::as_str),
        Some(stopped_destination),
        "case {stopped_region}: expected the previous destination replaced, got {replaced:?}"
    );
    for (region, destination, role) in rows {
        if region == stopped_region {
            continue;
        }
        let (status, refused) = emulator
            .associate(region, DOMAIN, replacement, role)
            .await;
        assert_eq!(
            (status, error_code(&refused), error_message(&refused)),
            (
                400,
                "BadRequestException",
                "Domain already has an active stream association"
            ),
            "case {region}: expected the publishing association to refuse a second one, got \
             {status} {refused:?}"
        );
        let (status, read) = emulator.get(region, DOMAIN).await;
        assert_eq!(
            (
                status,
                read.get("DestinationArn").and_then(Value::as_str),
                read.get("State").and_then(Value::as_str)
            ),
            (200, Some(destination), Some(SEGMENT_STREAM_STATE_RUNNING)),
            "case {region}: expected its own association untouched, got {status} {read:?}"
        );
    }

    // The association goes with the domain it belongs to: deleting one Region's domain leaves
    // every other Region's association standing.
    let (status, body) = emulator
        .send(stopped_region, "DELETE", &format!("/domains/{DOMAIN}"), None)
        .await;
    assert_eq!(
        status, 200,
        "case {stopped_region}: expected DeleteDomain 200, got {status} {body:?}"
    );
    let (status, gone) = emulator.get(stopped_region, DOMAIN).await;
    let expected_message = format!("Domain with name {DOMAIN} could not be found");
    assert_eq!(
        (status, error_code(&gone), error_message(&gone)),
        (404, "ResourceNotFoundException", expected_message.as_str()),
        "case {stopped_region}: expected the deleted domain to hold nothing, got {status} \
         {gone:?}"
    );
    for (region, destination, _) in rows {
        if region == stopped_region {
            continue;
        }
        let (status, read) = emulator.get(region, DOMAIN).await;
        assert_eq!(
            (status, read.get("DestinationArn").and_then(Value::as_str)),
            (200, Some(destination)),
            "case {region}: expected its association to survive another Region's delete, got \
             {status} {read:?}"
        );
    }
}
