// SPDX-License-Identifier: CC0-1.0

//! A configuration set belongs to the region its request was signed for, driven end to end
//! over the real `restJson1` router.
//!
//! RULE: every configuration set of this API is a resource of the region the request that
//! created it was signed for, so a request signed for another region neither lists it nor
//! resolves its name — the same name there names another set, which a create in that region
//! stores rather than conflicting with. The suites below assert that over a TABLE of region
//! pairs, with a same-region row for the other half of each rule (the name that does
//! conflict, the listing that does report the set, the address that does resolve).
//!
//! The region each request is signed for is the one in its SigV4 credential scope, which is
//! what an SDK client puts there from its own configured region.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_pinpointsmsvoice_pinpointsmsvoice::{
    ComAmazonawsPinpointsmsvoicePinpointsmsvoiceState, EmulatedService,
};

/// The sentence this service words for a `NextToken` its validation cannot use; the member
/// name is the wire spelling, as pinned in `parameter_refusal_wording.rs`.
const INVALID_NEXT_TOKEN: &str = "The following parameter is null, empty or invalid: ['nextToken']";

/// Pairs of DIFFERENT regions to drive each rule over.
///
/// The rows differ in the regions themselves, in both orders and across partitions'
/// naming styles (`us-`, `eu-`, `ap-`, `ca-`, `sa-`), because the rule is about the region
/// a request is signed for and not about any one region's name.
fn region_pairs() -> Vec<(&'static str, &'static str)> {
    vec![
        ("us-east-1", "eu-west-1"),
        ("eu-central-1", "ap-southeast-2"),
        ("us-west-2", "us-east-1"),
        ("ap-northeast-1", "ca-central-1"),
        ("sa-east-1", "eu-west-3"),
    ]
}

/// Configuration set names to drive each rule over: the shape of the name is irrelevant to
/// the region rule, so the rows walk the classes `WordCharactersWithDelimiters` admits.
fn set_names() -> Vec<&'static str> {
    vec!["demo-set", "Set_1", "sets.with.dots", "a"]
}

/// One HTTP answer: the status and the parsed JSON body (`Value::Null` when empty).
struct Answer {
    status: u16,
    body: Value,
}

impl Answer {
    /// The `__type` discriminator of a `restJson1` error envelope, or `""` on a success.
    fn error_code(&self) -> &str {
        self.body
            .get("__type")
            .and_then(Value::as_str)
            .unwrap_or_default()
    }

    /// The `Message` the refusal carries, read under the wire spelling this service words
    /// its detail with (as pinned in `refusal_detail_member.rs`).
    fn message(&self) -> &str {
        self.body
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or_default()
    }

    /// The `ConfigurationSets` member of a successful listing.
    fn listed(&self) -> Vec<String> {
        self.body
            .get("ConfigurationSets")
            .and_then(Value::as_array)
            .map(|names| {
                names
                    .iter()
                    .map(|name| name.as_str().unwrap_or_default().to_string())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The `NextToken` the listing handed back, if any.
    fn next_token(&self) -> Option<String> {
        self.body
            .get("NextToken")
            .and_then(Value::as_str)
            .map(str::to_string)
    }

    /// The `Name`s of the event destinations a `GetConfigurationSetEventDestinations`
    /// answer reports.
    fn destination_names(&self) -> Vec<String> {
        self.body
            .get("EventDestinations")
            .and_then(Value::as_array)
            .map(|destinations| {
                destinations
                    .iter()
                    .map(|destination| {
                        destination
                            .get("Name")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string()
                    })
                    .collect()
            })
            .unwrap_or_default()
    }
}

/// The emulator under test: the service mounted on the production router over one engine.
struct Harness {
    router: MultiServiceRouter,
}

impl Harness {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // Unsigned requests: signature verification is the framework's own concern and is
        // covered where it lives. The credential scope each call below carries is what
        // names the region, exactly as a signed request's does.
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(Arc::clone(&engine)));
        // These suites are about what the operations DO, so the account holds the
        // entitlement this API's resource-scoped actions need; the entitlement itself is
        // pinned in `legacy_surface_authorization.rs`.
        engine
            .state::<ComAmazonawsPinpointsmsvoicePinpointsmsvoiceState>()
            .lock()
            .legacy_surface_entitled = true;
        Self { router }
    }

    /// Send one request signed for `region` and read the answer back.
    async fn call(&self, region: &str, method: &str, path: &str, body: Option<Value>) -> Answer {
        let payload = body.map_or_else(bytes::Bytes::new, |value| {
            bytes::Bytes::from(value.to_string())
        });
        let request = http::Request::builder()
            .method(method)
            .uri(format!("https://sms-voice.{region}.amazonaws.com{path}"))
            .header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 \
                     Credential=AKIDEXAMPLE/20260101/{region}/sms-voice/aws4_request, \
                     SignedHeaders=host, Signature=00"
                ),
            )
            .header("content-type", "application/json")
            .body(payload)
            .expect("the test request must build");

        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let raw = response.into_body();
        let body = if raw.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&raw).unwrap_or(Value::Null)
        };
        Answer { status, body }
    }

    async fn create_set(&self, region: &str, name: &str) -> Answer {
        self.call(
            region,
            "POST",
            "/v1/sms-voice/configuration-sets",
            Some(json!({ "ConfigurationSetName": name })),
        )
        .await
    }

    async fn list_sets(&self, region: &str, query: &str) -> Answer {
        self.call(
            region,
            "GET",
            &format!("/v1/sms-voice/configuration-sets{query}"),
            None,
        )
        .await
    }

    async fn delete_set(&self, region: &str, name: &str) -> Answer {
        self.call(
            region,
            "DELETE",
            &format!("/v1/sms-voice/configuration-sets/{name}"),
            None,
        )
        .await
    }

    async fn create_destination(&self, region: &str, set: &str, name: &str) -> Answer {
        self.call(
            region,
            "POST",
            &format!("/v1/sms-voice/configuration-sets/{set}/event-destinations"),
            Some(json!({
                "EventDestinationName": name,
                "EventDestination": { "Enabled": true },
            })),
        )
        .await
    }

    async fn update_destination(&self, region: &str, set: &str, name: &str) -> Answer {
        self.call(
            region,
            "PUT",
            &format!("/v1/sms-voice/configuration-sets/{set}/event-destinations/{name}"),
            Some(json!({ "EventDestination": { "Enabled": false } })),
        )
        .await
    }

    async fn delete_destination(&self, region: &str, set: &str, name: &str) -> Answer {
        self.call(
            region,
            "DELETE",
            &format!("/v1/sms-voice/configuration-sets/{set}/event-destinations/{name}"),
            None,
        )
        .await
    }

    async fn get_destinations(&self, region: &str, set: &str) -> Answer {
        self.call(
            region,
            "GET",
            &format!("/v1/sms-voice/configuration-sets/{set}/event-destinations"),
            None,
        )
        .await
    }
}

/// RULE: `ListConfigurationSets` reports the sets of the region the request was signed for
/// and no others, so a set created in one region is absent from every other region's
/// listing.
#[tokio::test]
async fn a_set_is_listed_only_in_the_region_it_was_created_in() {
    for (created_in, other) in region_pairs() {
        for name in set_names() {
            let case = format!("{name} created in {created_in}, listed in {other}");
            let harness = Harness::new();
            let created = harness.create_set(created_in, name).await;
            assert_eq!(
                created.status, 200,
                "case {case:?}: the create must answer 200, got {} {}",
                created.status, created.body
            );

            let own = harness.list_sets(created_in, "").await;
            assert_eq!(
                own.listed(),
                vec![name.to_string()],
                "case {case:?}: the creating region must list the set, got {}",
                own.body
            );

            let elsewhere = harness.list_sets(other, "").await;
            assert_eq!(
                elsewhere.status, 200,
                "case {case:?}: the other region's listing must answer 200, got {} {}",
                elsewhere.status, elsewhere.body
            );
            assert!(
                elsewhere.listed().is_empty(),
                "case {case:?}: the other region must list no set, got {:?}",
                elsewhere.listed()
            );
        }
    }
}

/// RULE: each region's listing reports its own sets only, so two regions holding different
/// sets report different lists and neither reports the other's.
#[tokio::test]
async fn each_region_lists_its_own_sets() {
    for (first, second) in region_pairs() {
        let case = format!("{first} and {second}");
        let harness = Harness::new();
        // Deliberately not in listing order, and the names of one region sort both before
        // and after the other's, so a store that ignored the region would interleave them.
        for (region, name) in [
            (first, "beta"),
            (second, "alpha"),
            (first, "zeta"),
            (second, "omega"),
        ] {
            let created = harness.create_set(region, name).await;
            assert_eq!(
                created.status, 200,
                "case {case:?}: creating {name} in {region} must answer 200, got {} {}",
                created.status, created.body
            );
        }

        let first_listing = harness.list_sets(first, "").await;
        assert_eq!(
            first_listing.listed(),
            vec!["beta".to_string(), "zeta".to_string()],
            "case {case:?}: {first} must list only its own sets, got {}",
            first_listing.body
        );
        let second_listing = harness.list_sets(second, "").await;
        assert_eq!(
            second_listing.listed(),
            vec!["alpha".to_string(), "omega".to_string()],
            "case {case:?}: {second} must list only its own sets, got {}",
            second_listing.body
        );
    }
}

/// RULE: a configuration set name is unique within an account AND REGION, so the same name
/// is created once per region — a second create in the SAME region conflicts
/// (`AlreadyExistsException`, HTTP 409), one in another region stores another set.
#[tokio::test]
async fn the_same_name_is_created_once_per_region() {
    for (created_in, other) in region_pairs() {
        for name in set_names() {
            let case = format!("{name} in {created_in} then {other}");
            let harness = Harness::new();
            assert_eq!(
                harness.create_set(created_in, name).await.status,
                200,
                "case {case:?}: the first create must answer 200"
            );

            // The other half of the rule: the same region, the same name, a conflict.
            let repeated = harness.create_set(created_in, name).await;
            assert_eq!(
                repeated.status, 409,
                "case {case:?}: a second create in the same region must answer 409, got {} {}",
                repeated.status, repeated.body
            );
            assert_eq!(
                repeated.error_code(),
                "AlreadyExistsException",
                "case {case:?}: expected AlreadyExistsException, got {}",
                repeated.body
            );
            assert_eq!(
                repeated.message(),
                format!("configuration set {name} already exists"),
                "case {case:?}: unexpected conflict sentence, got {}",
                repeated.body
            );

            // Another region: the name names another set, so it is created there.
            let elsewhere = harness.create_set(other, name).await;
            assert_eq!(
                elsewhere.status, 200,
                "case {case:?}: the same name in another region must answer 200, got {} {}",
                elsewhere.status, elsewhere.body
            );
            for region in [created_in, other] {
                let listing = harness.list_sets(region, "").await;
                assert_eq!(
                    listing.listed(),
                    vec![name.to_string()],
                    "case {case:?}: {region} must list its own set, got {}",
                    listing.body
                );
            }
        }
    }
}

/// RULE: every operation that addresses a configuration set by name resolves that name in
/// the region the request was signed for, so a name stored in another region resolves to
/// nothing — the modelled `NotFoundException` (HTTP 404) an unknown name gets.
#[tokio::test]
async fn a_set_is_addressed_only_from_the_region_it_was_created_in() {
    const SET: &str = "demo-set";
    const DESTINATION: &str = "events";

    for (created_in, other) in region_pairs() {
        let case = format!("{SET} created in {created_in}, addressed from {other}");
        let harness = Harness::new();
        assert_eq!(
            harness.create_set(created_in, SET).await.status,
            200,
            "case {case:?}: the create must answer 200"
        );
        assert_eq!(
            harness
                .create_destination(created_in, SET, DESTINATION)
                .await
                .status,
            200,
            "case {case:?}: attaching the destination in the owning region must answer 200"
        );

        // Every operation whose path names the set, reached from the other region: each
        // one is answered for the step of the address that could not be taken, which is
        // the set itself.
        let refused = [
            ("GetConfigurationSetEventDestinations", harness.get_destinations(other, SET).await),
            (
                "CreateConfigurationSetEventDestination",
                harness.create_destination(other, SET, "another").await,
            ),
            (
                "UpdateConfigurationSetEventDestination",
                harness.update_destination(other, SET, DESTINATION).await,
            ),
            (
                "DeleteConfigurationSetEventDestination",
                harness.delete_destination(other, SET, DESTINATION).await,
            ),
            ("DeleteConfigurationSet", harness.delete_set(other, SET).await),
        ];
        for (operation, answer) in refused {
            assert_eq!(
                answer.status, 404,
                "case {case:?}: {operation} from the other region must answer 404, got {} {}",
                answer.status, answer.body
            );
            assert_eq!(
                answer.error_code(),
                "NotFoundException",
                "case {case:?}: {operation} expected NotFoundException, got {}",
                answer.body
            );
            assert_eq!(
                answer.message(),
                format!("configuration set {SET} does not exist"),
                "case {case:?}: {operation} unexpected sentence, got {}",
                answer.body
            );
        }

        // None of those refusals touched the set: it is still there, with the destination
        // it was created with, and the owning region's own delete still succeeds.
        let read = harness.get_destinations(created_in, SET).await;
        assert_eq!(
            read.destination_names(),
            vec![DESTINATION.to_string()],
            "case {case:?}: the owning region must still report the destination, got {}",
            read.body
        );
        let deleted = harness.delete_set(created_in, SET).await;
        assert_eq!(
            deleted.status, 200,
            "case {case:?}: the owning region's delete must answer 200, got {} {}",
            deleted.status, deleted.body
        );
        let listing = harness.list_sets(created_in, "").await;
        assert!(
            listing.listed().is_empty(),
            "case {case:?}: the deleted set must be gone, got {:?}",
            listing.listed()
        );
    }
}

/// RULE: a `NextToken` names a position in the listing of the region it was issued for, so
/// the region that was handed one resumes with it while any other region's listing cannot
/// use it (`BadRequestException`, HTTP 400).
#[tokio::test]
async fn a_continuation_token_resumes_only_the_listing_of_its_own_region() {
    // Enough sets in each region that a page of two leaves something behind.
    let stored = ["set-a", "set-b", "set-c", "set-d"];

    for (issued_in, other) in region_pairs() {
        let case = format!("token issued in {issued_in}, replayed in {other}");
        let harness = Harness::new();
        for region in [issued_in, other] {
            for name in stored {
                assert_eq!(
                    harness.create_set(region, name).await.status,
                    200,
                    "case {case:?}: creating {name} in {region} must answer 200"
                );
            }
        }

        let first_page = harness.list_sets(issued_in, "?PageSize=2").await;
        assert_eq!(
            first_page.listed(),
            vec!["set-a".to_string(), "set-b".to_string()],
            "case {case:?}: the first page must carry the first two names, got {}",
            first_page.body
        );
        let token = first_page
            .next_token()
            .unwrap_or_else(|| panic!("case {case:?}: the first page must carry a NextToken"));

        // The region that was handed the token resumes exactly after that page.
        let resumed = harness
            .list_sets(issued_in, &format!("?NextToken={token}"))
            .await;
        assert_eq!(
            resumed.listed(),
            vec!["set-c".to_string(), "set-d".to_string()],
            "case {case:?}: the issuing region must resume after the first page, got {}",
            resumed.body
        );

        // Any other region's listing is another listing, so the token names no position
        // in it.
        let replayed = harness
            .list_sets(other, &format!("?NextToken={token}"))
            .await;
        assert_eq!(
            replayed.status, 400,
            "case {case:?}: another region must not honour the token, got {} {}",
            replayed.status, replayed.body
        );
        assert_eq!(
            replayed.error_code(),
            "BadRequestException",
            "case {case:?}: expected BadRequestException, got {}",
            replayed.body
        );
        assert_eq!(
            replayed.message(),
            INVALID_NEXT_TOKEN,
            "case {case:?}: unexpected refusal sentence, got {}",
            replayed.body
        );
    }
}

/// RULE: an event destination belongs to the set that owns it, which belongs to one region,
/// so the same destination name in the same-named set of another region is another
/// destination: creating it there is no conflict and each region reads back its own.
#[tokio::test]
async fn an_event_destination_belongs_to_its_own_regions_set() {
    const SET: &str = "demo-set";

    for (first, second) in region_pairs() {
        let case = format!("{first} and {second}");
        let harness = Harness::new();
        for region in [first, second] {
            assert_eq!(
                harness.create_set(region, SET).await.status,
                200,
                "case {case:?}: creating the set in {region} must answer 200"
            );
        }

        // The same destination name in each region's set: the second is not a conflict.
        for region in [first, second] {
            let attached = harness.create_destination(region, SET, "events").await;
            assert_eq!(
                attached.status, 200,
                "case {case:?}: attaching in {region} must answer 200, got {} {}",
                attached.status, attached.body
            );
        }
        // One further destination in the second region only, so the two sets differ.
        assert_eq!(
            harness.create_destination(second, SET, "audit").await.status,
            200,
            "case {case:?}: attaching the second destination in {second} must answer 200"
        );

        let first_read = harness.get_destinations(first, SET).await;
        assert_eq!(
            first_read.destination_names(),
            vec!["events".to_string()],
            "case {case:?}: {first} must report only its own destination, got {}",
            first_read.body
        );
        let second_read = harness.get_destinations(second, SET).await;
        assert_eq!(
            second_read.destination_names(),
            vec!["audit".to_string(), "events".to_string()],
            "case {case:?}: {second} must report only its own destinations, got {}",
            second_read.body
        );

        // Deleting one region's destination leaves the other region's in place.
        let removed = harness.delete_destination(first, SET, "events").await;
        assert_eq!(
            removed.status, 200,
            "case {case:?}: deleting in {first} must answer 200, got {} {}",
            removed.status, removed.body
        );
        assert!(
            harness
                .get_destinations(first, SET)
                .await
                .destination_names()
                .is_empty(),
            "case {case:?}: {first} must report no destination after its delete"
        );
        assert_eq!(
            harness.get_destinations(second, SET).await.destination_names(),
            vec!["audit".to_string(), "events".to_string()],
            "case {case:?}: {second} must be untouched by {first}'s delete"
        );
    }
}

/// RULE: a request that carries no credential scope names no region, so it is served in one
/// fixed region — the same one every such request is served in, which is what makes an
/// unsigned client's own creates and reads agree with each other.
#[tokio::test]
async fn a_request_with_no_credential_scope_is_served_in_one_fixed_region() {
    let harness = Harness::new();
    // No authorization header at all: the scope is what names the region.
    let unsigned = |method: &'static str, path: String, body: Option<Value>| {
        let payload = body.map_or_else(bytes::Bytes::new, |value| {
            bytes::Bytes::from(value.to_string())
        });
        http::Request::builder()
            .method(method)
            .uri(format!("https://sms-voice.us-east-1.amazonaws.com{path}"))
            .header("content-type", "application/json")
            .body(payload)
            .expect("the test request must build")
    };

    let created = harness
        .router
        .dispatch(unsigned(
            "POST",
            "/v1/sms-voice/configuration-sets".to_string(),
            Some(json!({ "ConfigurationSetName": "unsigned-set" })),
        ))
        .await;
    assert_eq!(
        created.status().as_u16(),
        200,
        "case \"unsigned create\": expected 200, got {}",
        created.status()
    );

    let listed = harness
        .router
        .dispatch(unsigned(
            "GET",
            "/v1/sms-voice/configuration-sets".to_string(),
            None,
        ))
        .await;
    let raw = listed.into_body();
    let body: Value = serde_json::from_slice(&raw).unwrap_or(Value::Null);
    let answer = Answer { status: 200, body };
    assert_eq!(
        answer.listed(),
        vec!["unsigned-set".to_string()],
        "case \"unsigned listing\": an unsigned read must see the unsigned create, got {}",
        answer.body
    );

    // And it is one region's listing like any other: a region a caller DOES sign for and
    // that nothing was stored in reports nothing.
    let elsewhere = harness.list_sets("eu-west-1", "").await;
    assert!(
        elsewhere.listed().is_empty(),
        "case \"another region\": expected no set, got {:?}",
        elsewhere.listed()
    );
}
