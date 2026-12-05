// SPDX-License-Identifier: CC0-1.0

//! Where a buffered outbound request's id comes from: ONE counter the STORE holds per
//! buffer, driven end to end through both of ConnectCampaignsV2's batch operations.
//!
//! The service states that rule in one place — the sequence counters its store struct
//! holds, and the minters beside them — and both request buffers draw from it. What the
//! rule says is observable from the wire and from the records the calls wrote:
//!
//! * an id is minted from the STORE's counter, never from a campaign's own, so no two
//!   requests share an id however they are spread over campaigns, regions and the two
//!   buffers, and a second campaign's first request does not get the id the first
//!   campaign's first request was given;
//! * the record a buffer keeps carries exactly the id the batch answered with, so the
//!   stored dial request and the response cannot disagree about it;
//! * the numbering belongs to the store and not to a buffer, so a campaign whose buffer
//!   went away with it restarts nothing: ids minted after the delete are none of the
//!   ids minted before it.
//!
//! It is cross-service because the campaigns these batches are taken into exist only
//! through Amazon Connect's own instance registry: the fixture moves each instance
//! through BOTH stores — registered with Connect, onboarded to Campaigns — so every
//! batch below is answered by a handler that found its campaign.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_connect_amazonconnectservice::state as connect_state;
use service_com_amazonaws_connectcampaignsv2_amazonconnectcampaignservicev2::state as campaigns_state;
use smithy_server_runtime::MultiServiceRouter;

/// How long the fixture waits for the clock-owed onboarding job to settle before giving
/// up: generous, because the wait is on the job's reported status and not on a span of
/// the clock.
const SETTLE_DEADLINE: Duration = Duration::from_secs(60);

/// The instant every request below expires at — far enough ahead that no case here is
/// about expiry.
const FAR_FUTURE: &str = "2099-01-01T00:00:00Z";

/// The store this service keeps its campaigns and their request buffers in.
type CampaignsStore =
    campaigns_state::ComAmazonawsConnectcampaignsv2Amazonconnectcampaignservicev2State;

/// The router under test together with the engine both services share.
struct Harness {
    router: MultiServiceRouter,
    engine: Arc<engine::InMemoryEngine>,
}

/// Amazon Connect and ConnectCampaignsV2 mounted on ONE engine, as the assembled
/// emulator mounts them, over a fresh store.
fn harness() -> Harness {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // Signature verification is the core's concern; the authorization header below is a
    // routing signal only.
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_connect_amazonconnectservice::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_connectcampaignsv2_amazonconnectcampaignservicev2::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    Harness { router, engine }
}

/// Drive one ConnectCampaignsV2 request, signed for `region`, and answer its status and
/// parsed body (`Value::Null` for an empty body; a `Value::Null` request body sends no
/// body at all).
async fn call(
    harness: &Harness,
    region: &str,
    method: &str,
    path: &str,
    body: &Value,
) -> (u16, Value) {
    let payload = if body.is_null() {
        Bytes::new()
    } else {
        Bytes::from(serde_json::to_vec(body).expect("a test body always serializes"))
    };
    let built = http::Request::builder()
        .method(method)
        .uri(format!("http://localhost{path}"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{region}/connect-campaigns/\
                 aws4_request, SignedHeaders=host, Signature=0123456789abcdef"
            ),
        )
        .header("content-type", "application/json")
        .body(payload)
        .expect("a well-formed test request");
    let response = harness.router.dispatch(built).await;
    let status = response.status().as_u16();
    let bytes = response.into_body();
    let parsed = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// Onboard `instance` in `region` and return once its clock-owed job reports SUCCEEDED,
/// so the instance really is a campaign target.
///
/// The instance is first given to Amazon Connect's OWN registry inside the shared
/// engine, the registry every Campaigns instance gate is resolved against.
async fn onboard(harness: &Harness, region: &str, instance: &str) {
    assert!(
        connect_state::register_instance(&*harness.engine, region, instance),
        "instance {instance:?} in {region}: Amazon Connect's registry took no record"
    );
    let (status, body) = call(
        harness,
        region,
        "PUT",
        &format!("/v2/connect-instance/{instance}/onboarding"),
        &json!({"encryptionConfig": {"enabled": false}}),
    )
    .await;
    assert_eq!(
        status, 200,
        "instance {instance} in {region}: expected the onboarding job to start, got {status} \
         {body}"
    );
    // The wait is on the job's reported STATUS, not on a span of the clock: it is read
    // again until it has settled, under a deadline generous enough for a loaded host.
    let deadline = Instant::now() + campaigns_state::ONBOARDING_JOB_DURATION + SETTLE_DEADLINE;
    loop {
        let (status, body) = call(
            harness,
            region,
            "GET",
            &format!("/v2/connect-instance/{instance}/onboarding"),
            &Value::Null,
        )
        .await;
        let reported = body
            .pointer("/connectInstanceOnboardingJobStatus/status")
            .and_then(Value::as_str);
        if status == 200 && reported == Some(campaigns_state::ONBOARDING_STATUS_SUCCEEDED) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "instance {instance} in {region}: the onboarding job never reported SUCCEEDED, last \
             answer {status} {body}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// A campaign on `instance`, minted through the API that owns one and started, so it is
/// `Running` and takes a batch. Returns the minted id.
async fn running_campaign(harness: &Harness, region: &str, instance: &str, name: &str) -> String {
    let (status, created) = call(
        harness,
        region,
        "PUT",
        "/v2/campaigns",
        &json!({
            "name": name,
            "connectInstanceId": instance,
            // `outboundMode` and `defaultOutboundConfig` are both required.
            "channelSubtypeConfig": {"telephony": {
                "outboundMode": {"agentless": {}},
                "defaultOutboundConfig": {"connectContactFlowId": "flow-0001"},
            }},
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "campaign {name:?} in {region}: expected the create to be served, got {status} {created}"
    );
    let id = created["id"]
        .as_str()
        .expect("a minted campaign id")
        .to_string();
    let (status, started) = call(
        harness,
        region,
        "POST",
        &format!("/v2/campaigns/{id}/start"),
        &Value::Null,
    )
    .await;
    assert_eq!(
        status, 200,
        "campaign {name:?} in {region}: expected the start to be served, got {status} {started}"
    );
    id
}

/// One telephony dial request under `token`: the members `OutboundRequest` requires.
fn dial_request(token: &str) -> Value {
    json!({
        "clientToken": token,
        "expirationTime": FAR_FUTURE,
        "channelSubtypeParameters": {"telephony": {
            "destinationPhoneNumber": "+15555550100",
            "attributes": {},
        }},
    })
}

/// One profile outbound request under `token`: `clientToken` and `profileId` are the
/// members `ProfileOutboundRequest` requires, and the profile named is within
/// `ProfileId`'s modelled `^[a-f0-9]{32}$` pattern.
fn profile_request(token: &str) -> Value {
    json!({
        "clientToken": token,
        "profileId": "0123456789abcdef0123456789abcdef",
        "expirationTime": FAR_FUTURE,
    })
}

/// The id the dial buffer's record under `token` carries, or `None` when that region's
/// store holds no such campaign or the campaign no such request.
fn stored_dial_id(
    engine: &engine::InMemoryEngine,
    region: &str,
    campaign: &str,
    token: &str,
) -> Option<String> {
    engine
        .state::<CampaignsStore>()
        .lock()
        .campaign(region, campaign)
        .and_then(|stored| stored.outbound_requests.get(token))
        .map(|request| request.id.clone())
}

/// The id the profile buffer's record under `token` carries, read as
/// [`stored_dial_id`] reads the dial buffer's.
fn stored_profile_id(
    engine: &engine::InMemoryEngine,
    region: &str,
    campaign: &str,
    token: &str,
) -> Option<String> {
    engine
        .state::<CampaignsStore>()
        .lock()
        .campaign(region, campaign)
        .and_then(|stored| stored.profile_outbound_requests.get(token))
        .map(|request| request.id.clone())
}

/// One of the two request buffers a campaign holds, with the operation that fills it.
struct Buffer {
    operation: &'static str,
    /// The path suffix the model binds that operation to under `/v2/campaigns/{id}`.
    suffix: &'static str,
    /// The list member the batch carries its requests in.
    member: &'static str,
    /// One well-formed request of that buffer's own shape, under a client token.
    request: fn(&str) -> Value,
    /// The id the record that buffer stored under a client token carries.
    stored_id: fn(&engine::InMemoryEngine, &str, &str, &str) -> Option<String>,
}

/// Both buffers, each with the batch operation that mints ids into it.
const BUFFERS: &[Buffer] = &[
    Buffer {
        operation: "PutOutboundRequestBatch",
        suffix: "outbound-requests",
        member: "outboundRequests",
        request: dial_request,
        stored_id: stored_dial_id,
    },
    Buffer {
        operation: "PutProfileOutboundRequestBatch",
        suffix: "profile-outbound-requests",
        member: "profileOutboundRequests",
        request: profile_request,
        stored_id: stored_profile_id,
    },
];

/// Submit a batch of one request per token in `tokens` to `campaign` through `buffer`'s
/// operation, asserting every one of them was taken, and answer the id each was given,
/// keyed by its client token.
async fn take_all(
    harness: &Harness,
    region: &str,
    campaign: &str,
    buffer: &Buffer,
    tokens: &[String],
    case: &str,
) -> BTreeMap<String, String> {
    let requests: Vec<Value> = tokens
        .iter()
        .map(|token| (buffer.request)(token))
        .collect();
    let (status, body) = call(
        harness,
        region,
        "PUT",
        &format!("/v2/campaigns/{campaign}/{}", buffer.suffix),
        &json!({buffer.member: requests}),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the batch to be taken, got {status} {body}"
    );
    assert_eq!(
        body.get("failedRequests").and_then(Value::as_array),
        Some(&Vec::new()),
        "case {case:?}: every request of the batch is submittable, got {body}"
    );
    let taken: BTreeMap<String, String> = body
        .get("successfulRequests")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("case {case:?}: expected a successfulRequests list, got {body}"))
        .iter()
        .map(|entry| {
            (
                entry
                    .get("clientToken")
                    .and_then(Value::as_str)
                    .unwrap_or("<absent>")
                    .to_string(),
                entry
                    .get("id")
                    .and_then(Value::as_str)
                    .unwrap_or("<absent>")
                    .to_string(),
            )
        })
        .collect();
    assert_eq!(
        taken.len(),
        tokens.len(),
        "case {case:?}: expected one answered request per client token, got {body}"
    );
    taken
}

/// Record `id` as minted for `case`, asserting no id the store minted before it is the
/// same text — the whole of "one counter, held by the store".
fn record_minted(minted: &mut BTreeMap<String, String>, case: &str, id: &str) {
    if let Some(earlier) = minted.get(id) {
        panic!(
            "case {case:?}: an id is minted from the store's own counter, so no two requests \
             share one — but {id:?} was already given to {earlier:?}"
        );
    }
    minted.insert(id.to_string(), case.to_string());
}

/// Both batch operations mint a buffered request's id from the STORE's own counter: over
/// a table spanning the two buffers, two regions, two campaigns in each and batches of
/// three different sizes, no two requests are given the same id, and each buffer's
/// record carries exactly the id its batch answered with.
#[tokio::test]
async fn both_request_buffers_mint_ids_from_the_stores_own_counter() {
    let harness = harness();
    // Two regions, each with its own onboarded instance: the counters are the STORE's,
    // so a campaign reached through another region's endpoint draws from the same one.
    let regions = ["us-east-1", "eu-west-1"];
    let mut campaigns: Vec<(String, &str, String)> = Vec::new();
    for region in regions {
        let instance = format!("buffered-ids-{region}");
        onboard(&harness, region, &instance).await;
        for name in ["first", "second"] {
            let id = running_campaign(
                &harness,
                region,
                &instance,
                &format!("{name}-campaign-in-{region}"),
            )
            .await;
            campaigns.push((format!("the {name} campaign in {region}"), region, id));
        }
    }

    // The rows differ in how many ids one call mints as well as in which campaign and
    // which region takes them.
    let batch_sizes = [1usize, 3, 2];
    let mut minted: BTreeMap<String, String> = BTreeMap::new();

    for buffer in BUFFERS {
        for (index, (campaign_case, region, campaign)) in campaigns.iter().enumerate() {
            let size = batch_sizes[index % batch_sizes.len()];
            let tokens: Vec<String> = (0..size)
                .map(|row| format!("{}-{index}-{row}", buffer.member))
                .collect();
            let case = format!("{} on {campaign_case}", buffer.operation);
            let answered = take_all(&harness, region, campaign, buffer, &tokens, &case).await;

            for token in &tokens {
                let answered_id = answered.get(token).unwrap_or_else(|| {
                    panic!("case {case:?}: expected {token:?} among the taken requests")
                });
                let stored = (buffer.stored_id)(&harness.engine, region, campaign, token)
                    .unwrap_or_else(|| {
                        panic!(
                            "case {case:?}: expected the buffer to hold a record under {token:?}"
                        )
                    });
                assert_eq!(
                    &stored, answered_id,
                    "case {case:?}: the record must carry the id the batch answered with for \
                     {token:?}, got {stored:?}"
                );
                record_minted(
                    &mut minted,
                    &format!("{case}, client token {token:?}"),
                    answered_id,
                );
            }
        }
    }

    let per_buffer: usize = (0..campaigns.len())
        .map(|index| batch_sizes[index % batch_sizes.len()])
        .sum();
    let total = BUFFERS.len() * per_buffer;
    assert_eq!(
        minted.len(),
        total,
        "expected one distinct id per taken request, got {minted:?}"
    );
}

/// The numbering belongs to the STORE and not to a campaign's buffer: a campaign that
/// buffered requests and was then deleted — buffer and all — leaves the counter where it
/// was, so the next campaign's requests are given ids none of the deleted campaign's
/// requests held.
#[tokio::test]
async fn a_deleted_campaigns_buffer_restarts_no_numbering() {
    let harness = harness();
    let region = "ap-south-1";
    let instance = "buffered-ids-after-a-delete";
    onboard(&harness, region, instance).await;

    let gone = running_campaign(&harness, region, instance, "campaign-that-goes").await;
    let mut before: Vec<(String, String)> = Vec::new();
    for buffer in BUFFERS {
        let tokens = vec![format!("{}-before-0", buffer.member)];
        let case = format!("{} on the campaign that is then deleted", buffer.operation);
        let answered = take_all(&harness, region, &gone, buffer, &tokens, &case).await;
        for token in &tokens {
            before.push((
                case.clone(),
                answered
                    .get(token)
                    .expect("an answered request carries its id")
                    .clone(),
            ));
        }
    }

    let (status, body) = call(
        &harness,
        region,
        "DELETE",
        &format!("/v2/campaigns/{gone}"),
        &Value::Null,
    )
    .await;
    assert_eq!(
        status, 200,
        "expected the campaign and its buffers to be deleted, got {status} {body}"
    );

    let fresh = running_campaign(&harness, region, instance, "campaign-that-follows").await;
    for buffer in BUFFERS {
        let tokens = vec![format!("{}-after-0", buffer.member)];
        let case = format!("{} on the campaign created after the delete", buffer.operation);
        let answered = take_all(&harness, region, &fresh, buffer, &tokens, &case).await;
        for token in &tokens {
            let id = answered
                .get(token)
                .expect("an answered request carries its id");
            for (earlier_case, earlier_id) in &before {
                assert_ne!(
                    id, earlier_id,
                    "case {case:?}: the counter is the store's, so an id the deleted campaign's \
                     request held ({earlier_case:?}) is never minted again, got {id:?}"
                );
            }
        }
    }
}
