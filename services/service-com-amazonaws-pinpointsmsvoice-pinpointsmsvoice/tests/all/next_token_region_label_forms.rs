// SPDX-License-Identifier: CC0-1.0

//! A `ListConfigurationSets` `NextToken` names a position in the listing of the region it
//! was issued for, whatever TEXT that region label carries — driven end to end over the
//! real `restJson1` router.
//!
//! RULE: a continuation token carries, inside the bytes its issuing store authenticates,
//! the identity of the ONE sequence it names a position in, and those fields are composed
//! so no field's own content can be read as the boundary between them — so a token issued
//! for one listing names no position in any other, whatever request text that identity was
//! built from.
//!
//! The region a request is signed for is such request text: this service reads it out of
//! the SigV4 credential scope and partitions its configuration sets by it exactly as
//! signed, and the framework's parser of that scope admits any non-empty field — including
//! one carrying the `:` a cursor's own layout joins fields with. So the suites below drive
//! the rule over a TABLE of region-label pairs whose labels differ in how they carry that
//! separator (inside the label, at its end, more than once, not at all, and a pair where
//! one plain label is a prefix of the other), each with the issuing region's own listing as
//! the positive control: the token still has to RESUME there.
//!
//! Every request here addresses ONE endpoint host and names its region only in the
//! credential scope, which is what an SDK client does and what this service reads; a label
//! carrying a `:` cannot be spelt in a host at all.
//!
//! The answer reader and the refusal sentence are the sibling `next_token_authentication`
//! suite's, so both suites hold the service to ONE sentence.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_pinpointsmsvoice_pinpointsmsvoice::{
    ComAmazonawsPinpointsmsvoicePinpointsmsvoiceState, EmulatedService,
};

use crate::next_token_authentication::{Answer, INVALID_NEXT_TOKEN};

/// The configuration sets every suite here stores in each region's partition, in listing
/// order. Three names, so a page of one leaves something behind twice.
const STORED_SETS: &[&str] = &["set-a", "set-b", "set-c"];

/// Pairs of DIFFERENT region labels: the first issues a `NextToken`, the second replays it.
///
/// The rows differ in what the rule generalises over — the TEXT of the label that names
/// which listing a cursor belongs to — rather than in which regions are picked: a label
/// carrying the separator a cursor's layout joins its fields with (in the middle, twice, and
/// at the very end), both orders of such a label against the plain label it extends, a pair
/// where one plain label is a prefix of the other, and a pair of plain labels, which is the
/// case every region-scoped listing is normally driven over.
fn region_pairs() -> Vec<(&'static str, &'static str)> {
    vec![
        ("us-east-1:x", "us-east-1"),
        ("us-east-1", "us-east-1:x"),
        ("eu-west-1:a:b", "eu-west-1"),
        ("eu-west-1", "eu-west-1:a:b"),
        ("ap-southeast-2:", "ap-southeast-2"),
        ("ca-central-1", "ca-central-10"),
        ("sa-east-1", "eu-central-1"),
    ]
}

/// The emulator under test: the service mounted on the production router over one engine.
struct Harness {
    router: MultiServiceRouter,
}

impl Harness {
    /// A fresh emulator holding [`STORED_SETS`] in each of `regions`, each set created over
    /// the wire by a request signed for that region.
    async fn with_stored_sets(regions: &[&str]) -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // Unsigned requests: signature verification is the framework's own concern and is
        // covered where it lives. The credential scope each call carries is what names the
        // region, exactly as a signed request's does.
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(Arc::clone(&engine)));
        // These suites are about what the operations DO, so the account holds the
        // entitlement this API's resource-scoped actions need; the entitlement itself is
        // pinned in `legacy_surface_authorization.rs`.
        engine
            .state::<ComAmazonawsPinpointsmsvoicePinpointsmsvoiceState>()
            .lock()
            .legacy_surface_entitled = true;
        let harness = Self { router };
        for region in regions {
            for name in STORED_SETS {
                let answer = harness.create_set(region, name).await;
                assert_eq!(
                    answer.status, 200,
                    "case {name:?} in region {region:?}: creating the set must answer 200, \
                     got {} {}",
                    answer.status, answer.body
                );
            }
        }
        harness
    }

    /// Send one request signed for `region` and read the answer back.
    async fn call(&self, region: &str, method: &str, path: &str, body: Option<Value>) -> Answer {
        let payload = body.map_or_else(bytes::Bytes::new, |value| {
            bytes::Bytes::from(value.to_string())
        });
        let request = http::Request::builder()
            .method(method)
            // One endpoint host for every row: the region travels in the credential scope,
            // which is where this service reads it from.
            .uri(format!("https://sms-voice.us-east-1.amazonaws.com{path}"))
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
}

/// Every stored name, as a listing reports them.
fn every_stored_set() -> Vec<String> {
    STORED_SETS.iter().map(|name| (*name).to_string()).collect()
}

/// The `NextToken` the first page of `region`'s listing hands back, that page having been
/// checked to be the first name of the collection.
async fn first_page_token(harness: &Harness, region: &str, case: &str) -> String {
    let answer = harness.list_sets(region, "?PageSize=1").await;
    assert_eq!(
        answer.status, 200,
        "case {case:?}: the first page of {region:?} must answer 200, got {} {}",
        answer.status, answer.body
    );
    let page = answer.listed();
    assert_eq!(
        page,
        vec![STORED_SETS[0].to_string()],
        "case {case:?}: the first page of {region:?} must carry the first name, got {page:?}"
    );
    answer.next_token().unwrap_or_else(|| {
        panic!("case {case:?}: the first page of {region:?} must carry a NextToken")
    })
}

/// RULE: a `NextToken` names a position in the listing of the region it was issued for, so
/// another region's listing refuses it (HTTP 400 `BadRequestException`) — however the two
/// region labels are spelt, and in particular when one label carries the separator the
/// cursor's own layout joins its fields with.
#[tokio::test]
async fn a_next_token_is_honoured_only_by_the_region_it_was_issued_for() {
    for (issued_in, replayed_in) in region_pairs() {
        let case = format!("token issued in {issued_in:?}, replayed in {replayed_in:?}");
        let harness = Harness::with_stored_sets(&[issued_in, replayed_in]).await;

        let token = first_page_token(&harness, issued_in, &case).await;

        // The positive control: the region that was handed the token resumes exactly after
        // the page it ended, so the fields the cursor carries still READ for its own
        // listing whatever the label holds.
        let resumed = harness
            .list_sets(issued_in, &format!("?NextToken={token}"))
            .await;
        assert_eq!(
            resumed.status, 200,
            "case {case:?}: the issuing region must resume with its own token, got {} {}",
            resumed.status, resumed.body
        );
        assert_eq!(
            resumed.listed(),
            vec![STORED_SETS[1].to_string(), STORED_SETS[2].to_string()],
            "case {case:?}: the issuing region must resume after the first page, got {:?}",
            resumed.listed()
        );

        // The other region's listing is another listing, so the token names no position in
        // it — not a position it reads out of a field boundary that fell somewhere else.
        let replayed = harness
            .list_sets(replayed_in, &format!("?NextToken={token}"))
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
            "case {case:?}: expected the unusable-parameter sentence, got {:?}",
            replayed.message()
        );
        assert!(
            replayed.listed().is_empty(),
            "case {case:?}: a refusal must carry no page, got {:?}",
            replayed.listed()
        );

        // That refusal moved nothing: the replaying region still answers its whole
        // collection from the beginning, and its OWN token resumes its own listing.
        let whole = harness.list_sets(replayed_in, "").await;
        assert_eq!(
            whole.listed(),
            every_stored_set(),
            "case {case:?}: the replaying region must still list every name, got {:?}",
            whole.listed()
        );
        let own_token = first_page_token(&harness, replayed_in, &case).await;
        let own_resumed = harness
            .list_sets(replayed_in, &format!("?NextToken={own_token}"))
            .await;
        assert_eq!(
            own_resumed.listed(),
            vec![STORED_SETS[1].to_string(), STORED_SETS[2].to_string()],
            "case {case:?}: the replaying region must resume with its own token, got {:?}",
            own_resumed.listed()
        );
        // Two listings, two positions: the tokens are not the same value either.
        assert_ne!(
            own_token, token,
            "case {case:?}: two regions' cursors must not be one token, got {own_token:?}"
        );
    }
}

/// RULE: what an issued `NextToken` carries of the listing it belongs to is a fixed-width
/// stand-in, so the SIZE of a token this service hands out is a property of the service and
/// not of the request text the listing's identity was built from — a region label of any
/// length is answered with a token of the same size, and each label's token still names only
/// its own listing.
#[tokio::test]
async fn an_issued_tokens_size_does_not_grow_with_the_region_label() {
    // Labels of growing length, spanning a plain region name, one carrying the cursor
    // layout's separator, and labels far longer than any region AWS names — the request
    // text the framework's credential-scope parser admits is bounded by nothing else.
    let long = format!("eu-west-1:{}", "x".repeat(200));
    let longest = "r".repeat(1_000);
    let labels: Vec<&str> = vec!["us-east-1", "us-east-1:x", long.as_str(), longest.as_str()];

    let mut issued: Vec<(&str, String)> = Vec::new();
    for label in &labels {
        let case = format!("a region label of {} characters", label.chars().count());
        let harness = Harness::with_stored_sets(&[label]).await;
        let token = first_page_token(&harness, label, &case).await;

        // The token works for its own listing, so what is compared below is the size of a
        // WORKING cursor.
        let resumed = harness
            .list_sets(label, &format!("?NextToken={token}"))
            .await;
        assert_eq!(
            resumed.listed(),
            vec![STORED_SETS[1].to_string(), STORED_SETS[2].to_string()],
            "case {case:?}: the region must resume after its first page, got {:?}",
            resumed.listed()
        );
        issued.push((label, token));
    }

    let (first_label, first_token) = issued
        .first()
        .cloned()
        .expect("the table drives at least one region label");
    for (label, token) in &issued {
        let case = format!("a region label of {} characters", label.chars().count());
        assert_eq!(
            token.len(),
            first_token.len(),
            "case {case:?}: expected a token of {} characters, as the label of {} characters \
             got, but got {} characters",
            first_token.len(),
            first_label.chars().count(),
            token.len()
        );
    }
}
