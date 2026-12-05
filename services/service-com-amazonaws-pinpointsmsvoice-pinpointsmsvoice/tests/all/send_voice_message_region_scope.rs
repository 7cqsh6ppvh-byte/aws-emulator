// SPDX-License-Identifier: CC0-1.0

//! What a recorded send says about the region it was sent in, driven end to end over the real
//! `restJson1` router.
//!
//! RULE: a configuration set name is the identity of a set only together with a region, so a
//! record of something a request did with such a name carries the region the request was signed
//! for — the one region that name is resolved in — and never stands for a name of no region in
//! particular. For `SendVoiceMessage` that means the stored send names the region of its own
//! request, so a send signed for one region is not read back as a send of another, and the set
//! the record names is looked for in that region's partition and nowhere else, whether or not
//! the region holds a set of that name.
//!
//! The region a request is signed for is the one in its SigV4 credential scope, which is what
//! an SDK client puts there from its own configured region; a request carrying no scope is
//! served in the one default region (`state::DEFAULT_REGION`), so that is a row here too.
//!
//! The rows differ along what the rule generalises over: the region signed for (across the
//! `us-`, `eu-`, `ap-`, `ca-` and `sa-` naming styles and a request with no scope at all), the
//! region the named set was created in (the same one, another one, none at all), the name
//! itself, and how many sends each region made.

use std::collections::BTreeMap;
use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_pinpointsmsvoice_pinpointsmsvoice::state::DEFAULT_REGION;
use service_com_amazonaws_pinpointsmsvoice_pinpointsmsvoice::{
    ComAmazonawsPinpointsmsvoicePinpointsmsvoiceState, EmulatedService,
};

/// Regions to sign the sends of this suite for, across the naming styles of several
/// partitions, because the rule is about the region a request is signed for and not about any
/// one region's name.
fn regions() -> Vec<&'static str> {
    vec![
        "us-east-1",
        "eu-west-1",
        "ap-southeast-2",
        "ca-central-1",
        "sa-east-1",
    ]
}

/// Configuration set names to drive the rule over: the shape of the name is irrelevant to the
/// region rule, so the rows walk the classes `WordCharactersWithDelimiters` admits.
fn set_names() -> Vec<&'static str> {
    vec!["demo-set", "Set_1", "sets.with.dots", "a"]
}

/// One HTTP answer: the status and the parsed JSON body (`Value::Null` when empty).
struct Answer {
    status: u16,
    body: Value,
}

impl Answer {
    /// The `MessageId` the answer reports, or the empty string when it reports none.
    fn message_id(&self) -> String {
        self.body
            .get("MessageId")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned()
    }

    /// The `__type` discriminator of a `restJson1` error envelope, or `""` on a success.
    fn error_code(&self) -> &str {
        self.body
            .get("__type")
            .and_then(Value::as_str)
            .unwrap_or_default()
    }
}

/// One recorded send, as this suite reads it back off the store.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Recorded {
    message_id: String,
    region: String,
    configuration_set_name: Option<String>,
}

/// The emulator under test, over the one shared engine the suite also reads state from (the
/// record of a sent message is observable only there).
struct Harness {
    router: MultiServiceRouter,
    engine: Arc<engine::InMemoryEngine>,
}

impl Harness {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // Unsigned requests: signature verification is the framework's own concern and is
        // covered where it lives. The credential scope each call below carries is what names
        // the region, exactly as a signed request's does.
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(Arc::clone(&engine)));
        // The account holds the entitlement this API's resource-scoped actions need, so a send
        // reaches the record rather than the authorization refusal
        // (`legacy_surface_authorization.rs` owns that half).
        engine
            .state::<ComAmazonawsPinpointsmsvoicePinpointsmsvoiceState>()
            .lock()
            .legacy_surface_entitled = true;
        Self { router, engine }
    }

    /// Dispatch one request, signed for `region` when `region` is `Some` and carrying no
    /// credential scope at all when it is `None`.
    async fn call(
        &self,
        region: Option<&str>,
        method: &str,
        path: &str,
        body: Option<Value>,
    ) -> Answer {
        let payload = body.map_or_else(bytes::Bytes::new, |value| {
            bytes::Bytes::from(value.to_string())
        });
        let host = region.unwrap_or(DEFAULT_REGION);
        let mut request = http::Request::builder()
            .method(method)
            .uri(format!("https://sms-voice.{host}.amazonaws.com{path}"))
            .header("content-type", "application/json");
        if let Some(region) = region {
            request = request.header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 \
                     Credential=AKIDEXAMPLE/20260101/{region}/sms-voice/aws4_request, \
                     SignedHeaders=host, Signature=00"
                ),
            );
        }
        let response = self
            .router
            .dispatch(request.body(payload).expect("the test request must build"))
            .await;
        let status = response.status().as_u16();
        let raw = response.into_body();
        let body = if raw.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&raw).unwrap_or(Value::Null)
        };
        Answer { status, body }
    }

    async fn create_set(&self, region: Option<&str>, name: &str) -> Answer {
        self.call(
            region,
            "POST",
            "/v1/sms-voice/configuration-sets",
            Some(json!({ "ConfigurationSetName": name })),
        )
        .await
    }

    async fn get_destinations(&self, region: Option<&str>, set: &str) -> Answer {
        self.call(
            region,
            "GET",
            &format!("/v1/sms-voice/configuration-sets/{set}/event-destinations"),
            None,
        )
        .await
    }

    /// `SendVoiceMessage` naming `set` where it names one, signed for `region`.
    async fn send_voice(&self, region: Option<&str>, set: Option<&str>, to: &str) -> Answer {
        let mut body = json!({
            "DestinationPhoneNumber": to,
            "Content": { "PlainTextMessage": { "Text": "a call" } },
        });
        if let Some(set) = set {
            body["ConfigurationSetName"] = Value::String(set.to_string());
        }
        self.call(region, "POST", "/v1/sms-voice/voice/message", Some(body))
            .await
    }

    /// Every recorded send of the store, oldest first.
    fn recorded(&self) -> Vec<Recorded> {
        self.engine
            .state::<ComAmazonawsPinpointsmsvoicePinpointsmsvoiceState>()
            .lock()
            .sent_messages
            .iter()
            .map(|message| Recorded {
                message_id: message.message_id.clone(),
                region: message.region.clone(),
                configuration_set_name: message.configuration_set_name.clone(),
            })
            .collect()
    }

    /// The recorded sends of `region` only, oldest first, as the store itself reports them.
    fn recorded_in(&self, region: &str) -> Vec<Recorded> {
        self.engine
            .state::<ComAmazonawsPinpointsmsvoicePinpointsmsvoiceState>()
            .lock()
            .sent_messages_in(region)
            .map(|message| Recorded {
                message_id: message.message_id.clone(),
                region: message.region.clone(),
                configuration_set_name: message.configuration_set_name.clone(),
            })
            .collect()
    }

    /// Whether `region`'s partition holds a configuration set named `name`.
    fn holds_set(&self, region: &str, name: &str) -> bool {
        self.engine
            .state::<ComAmazonawsPinpointsmsvoicePinpointsmsvoiceState>()
            .lock()
            .region(region)
            .configuration_sets
            .contains_key(name)
    }
}

/// RULE: the recorded send names the region its request was signed for, whichever region that
/// is and whether or not the send named a configuration set.
#[tokio::test]
async fn a_recorded_send_names_the_region_its_request_was_signed_for() {
    // The last row signs for no region at all, which is served in the one default region.
    let signed_for: Vec<Option<&str>> = regions()
        .into_iter()
        .map(Some)
        .chain(std::iter::once(None))
        .collect();

    for region in signed_for {
        for named_set in [Some("demo-set"), None] {
            let case = format!("signed for {region:?} naming {named_set:?}");
            let harness = Harness::new();
            let expected_region = region.unwrap_or(DEFAULT_REGION).to_string();
            if let Some(set) = named_set {
                assert_eq!(
                    harness.create_set(region, set).await.status,
                    200,
                    "case {case:?}: the create must answer 200"
                );
            }

            let sent = harness.send_voice(region, named_set, "+14255550199").await;
            assert_eq!(
                sent.status, 200,
                "case {case:?}: a served send answers 200, got {} {}",
                sent.status, sent.body
            );

            let recorded = harness.recorded();
            assert_eq!(
                recorded,
                vec![Recorded {
                    message_id: sent.message_id(),
                    region: expected_region.clone(),
                    configuration_set_name: named_set.map(ToString::to_string),
                }],
                "case {case:?}: the record must name the signed region and what was sent, got \
                 {recorded:?}"
            );
        }
    }
}

/// RULE: a record belongs to the region on it, so each region reads back its own sends and no
/// other region's — however many sends each made and in whatever order they were made.
#[tokio::test]
async fn each_region_reads_back_only_its_own_sends() {
    let harness = Harness::new();
    let regions = regions();
    // Deliberately interleaved, and the row counts differ per region, so a reader that ignored
    // the region on a record would report another region's sends or the wrong count.
    let mut expected: BTreeMap<&str, Vec<Recorded>> = BTreeMap::new();
    let mut order: Vec<&str> = Vec::new();
    for round in 0..3 {
        for (index, region) in regions.iter().enumerate() {
            // The last region sends once, the first on every round: counts that differ.
            if round > index {
                continue;
            }
            order.push(region);
            let sent = harness
                .send_voice(Some(region), Some("demo-set"), &format!("+1425555019{round}"))
                .await;
            assert_eq!(
                sent.status, 200,
                "case \"{region} round {round}\": a served send answers 200, got {} {}",
                sent.status, sent.body
            );
            expected.entry(region).or_default().push(Recorded {
                message_id: sent.message_id(),
                region: (*region).to_string(),
                configuration_set_name: Some("demo-set".to_string()),
            });
        }
    }

    for region in &regions {
        let read = harness.recorded_in(region);
        assert_eq!(
            read,
            expected.get(region).cloned().unwrap_or_default(),
            "case {region:?}: a region reads back its own sends, oldest first, got {read:?}"
        );
    }

    // A region that sent nothing reads back nothing, and the account-wide log still holds
    // every send there was.
    let silent = harness.recorded_in("eu-central-1");
    assert!(
        silent.is_empty(),
        "case \"eu-central-1\": a region that sent nothing reads back nothing, got {silent:?}"
    );
    assert_eq!(
        harness.recorded().len(),
        order.len(),
        "the account-wide log must hold every send, got {:?}",
        harness.recorded()
    );
}

/// RULE: the configuration set a record names is the set of the record's own region, so the
/// name resolves in that region's partition and nowhere else — a set of the same name in
/// another region is another set, and a region holding none resolves the recorded name to
/// nothing, exactly as the operations that address a set by name do.
#[tokio::test]
async fn a_recorded_set_name_resolves_in_the_records_own_region() {
    for name in set_names() {
        let mut pairs = regions();
        pairs.rotate_left(1);
        for (signed_for, created_in) in regions().into_iter().zip(pairs) {
            let case = format!("{name} created in {created_in}, sent from {signed_for}");
            let harness = Harness::new();
            assert_eq!(
                harness.create_set(Some(created_in), name).await.status,
                200,
                "case {case:?}: the create must answer 200"
            );

            let sent = harness
                .send_voice(Some(signed_for), Some(name), "+14255550199")
                .await;
            assert_eq!(
                sent.status, 200,
                "case {case:?}: a served send answers 200, got {} {}",
                sent.status, sent.body
            );

            let recorded = harness.recorded();
            let record = recorded
                .first()
                .unwrap_or_else(|| panic!("case {case:?}: the send must be recorded"));
            assert_eq!(
                (record.region.as_str(), record.configuration_set_name.as_deref()),
                (signed_for, Some(name)),
                "case {case:?}: the record must name the sending region and the name sent, got \
                 {record:?}"
            );

            // The record's own region is where its name is looked for: nothing resolves there,
            // while the region that created the set still holds it.
            assert!(
                !harness.holds_set(&record.region, name),
                "case {case:?}: the sending region holds no set of that name"
            );
            assert!(
                harness.holds_set(created_in, name),
                "case {case:?}: the creating region must still hold its set"
            );
            // And the API reads the same name the same way from the record's region.
            let addressed = harness.get_destinations(Some(&record.region), name).await;
            assert_eq!(
                addressed.status, 404,
                "case {case:?}: addressing the name from the sending region answers 404, got {} \
                 {}",
                addressed.status, addressed.body
            );
            assert_eq!(
                addressed.error_code(),
                "NotFoundException",
                "case {case:?}: expected NotFoundException, got {}",
                addressed.body
            );
            assert_eq!(
                harness.get_destinations(Some(created_in), name).await.status,
                200,
                "case {case:?}: the creating region must still address its own set"
            );

            // The other half of the rule: the same send signed for the creating region records
            // a name that DOES resolve in the record's region.
            let same_region = harness
                .send_voice(Some(created_in), Some(name), "+14255550199")
                .await;
            assert_eq!(
                same_region.status, 200,
                "case {case:?}: the same-region send answers 200, got {} {}",
                same_region.status, same_region.body
            );
            let records = harness.recorded();
            let latest = records
                .last()
                .unwrap_or_else(|| panic!("case {case:?}: the second send must be recorded"));
            assert_eq!(
                (latest.region.as_str(), latest.configuration_set_name.as_deref()),
                (created_in, Some(name)),
                "case {case:?}: the same-region record must name that region, got {latest:?}"
            );
            assert!(
                harness.holds_set(&latest.region, name),
                "case {case:?}: the recorded name must resolve in the record's own region"
            );
        }
    }
}
