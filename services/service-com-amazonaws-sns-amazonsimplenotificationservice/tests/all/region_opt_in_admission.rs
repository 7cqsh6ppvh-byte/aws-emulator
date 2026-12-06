// SPDX-License-Identifier: CC0-1.0

//! The Region OPT-IN admission ahead of every Amazon SNS call, driven end to end over the
//! wire: every request below is an awsQuery HTTP request dispatched through the router the
//! emulator serves in production.
//!
//! RULE: an account reaches a Region only once that Region is turned on for it — the Regions
//! AWS turns on for every account, plus the opt-in Regions the account has enabled through
//! the Account API. A request addressed to a Region the account has NOT turned on is REFUSED,
//! with the status, code and sentence AWS answers a credential that is not valid where it was
//! presented with; it is never served, and in particular never answered with an empty result,
//! because an empty result is byte-identical to what an available, empty Region answers and a
//! client sweeping the partition's Regions would read a Region it cannot use as one it can.
//! Which Regions are on for the account is the ACCOUNT API's own state (`EnableRegion` /
//! `DisableRegion`), so a Region enabled through it serves this service's calls from then on,
//! and one disabled again stops serving them.
//!
//! The rows differ along what the rule generalises over:
//!
//! * WHICH Region — four opt-in Regions from four geographies, four Regions enabled by
//!   default, and Region codes that carry no opt-in status at all (three other partitions',
//!   and a well-formed code naming no published Region), none of them the Region the issue
//!   this suite was written for cited;
//! * WHICH field of the endpoint names the Region — the SigV4 credential scope, and the
//!   regional endpoint host a request carrying no credential addressed — because the rule is
//!   about the endpoint a request reached rather than about one header;
//! * WHICH action the request names — an account-wide listing, a read that names a topic, a
//!   control-plane MUTATION, a publish and a subscription listing — because the admission is
//!   ahead of all of them;
//! * and the account's own opt-in STATE: a Region never opted into, one enabled through the
//!   Account API, and one disabled again.
//!
//! What the rule is about is a CLIENT's request at a regional front door, so the in-process
//! hop one emulated service makes into this one — a template's topic really created by another
//! service's provisioning, say — is not held to it; the last test here pins both halves of
//! that, since nothing a client sends can present itself as such a hop.
//!
//! The Region catalogue below is written out here, with its source named, rather than
//! imported from either crate, so a wrong catalogue in the implementation cannot make these
//! assertions pass.

use std::sync::Arc;
use std::time::{Duration, Instant};

use service_com_amazonaws_sns_amazonsimplenotificationservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

use super::topics_subscriptions_publish::{percent_encode, Answer};

/// Regions the AWS General Reference's Region table and the Account Management guide
/// ("Specify which AWS Regions your account can use") mark as needing an opt-in: an account
/// starts with them disabled. Four rows from four geographies, and none of them the Region
/// the issue this suite was written for cited.
const OPT_IN_REGIONS: [&str; 4] = ["ap-east-1", "eu-central-2", "il-central-1", "me-south-1"];

/// Regions the same source marks enabled by default, so every account reaches them without
/// opting in. Four rows from four geographies.
const DEFAULT_ENABLED_REGIONS: [&str; 4] =
    ["us-east-1", "eu-west-3", "ap-northeast-3", "sa-east-1"];

/// Region codes that carry no opt-in status for this account at all: Regions of the GovCloud,
/// China and isolated partitions (an account of the commercial partition reaches none of
/// them, and no opt-in is published for them), and a well-formed code naming no published
/// Region. The admission answers what AWS publishes about Regions rather than reading
/// authorization out of caller-controlled endpoint text, so these are served.
const UNPUBLISHED_REGIONS: [&str; 4] = ["us-gov-west-1", "cn-north-1", "us-iso-east-1", "zz-central-9"];

/// The Region a row opts in and out of again, which is an opt-in Region of the catalogue
/// above that no other test here enables.
const OPTED_IN_REGION: &str = "ap-southeast-4";

/// The code AWS answers a request addressed to a Region the account has not turned on with:
/// the credential presented is not valid at the endpoint it reached, which this API's
/// awsQuery front door spells this way. Recorded evidence: a `ListTopics` addressed to a
/// Region the account has not opted into is answered `403` with this code.
const INVALID_CLIENT_TOKEN_ID: &str = "InvalidClientTokenId";

/// The sentence that refusal carries, as AWS words it — fixed text, naming nothing of the
/// request.
const INVALID_TOKEN_SENTENCE: &str = "The security token included in the request is invalid.";

/// The status it carries.
const FORBIDDEN: u16 = 403;

/// How long a row waits for the account's opt-in state to take effect on this service before
/// calling the admission broken. Generous slack over the Account API's own transition span,
/// which this suite deliberately does not import: a row polls for the OBSERVED answer to
/// change rather than for a duration it was told, so a loaded machine is not a failure.
const SETTLE_DEADLINE: Duration = Duration::from_secs(30);

/// How long a row waits between polls.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// Which field of its endpoint a request names its Region in — one variant per reading this
/// service takes of that question.
#[derive(Debug, Clone, Copy)]
enum Addressed {
    /// `Authorization: AWS4-HMAC-SHA256 Credential=…/<region>/sns/aws4_request, …`, with the
    /// host naming no Region of its own.
    SignedScope,
    /// `Host: sns.<region>.amazonaws.com`, with no credential at all — how a caller that
    /// presents none states the Region it addressed.
    RegionalHost,
}

/// Every field the rows span.
const ADDRESSINGS: [Addressed; 2] = [Addressed::SignedScope, Addressed::RegionalHost];

/// One Amazon SNS endpoint of this emulator, holding SNS and the Account API over ONE shared
/// engine — the way `core/router` mounts them. The Account API is what turns a Region on for
/// the account, and this service reads that state, so a suite about the admission needs both.
struct Endpoint {
    router: MultiServiceRouter,
}

impl Endpoint {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(Arc::clone(&engine)));
        router.register_service(service_com_amazonaws_account_account::EmulatedService::new(
            engine,
        ));
        Self { router }
    }

    /// Call `action` addressed to `region` through `addressed`, answering what the endpoint
    /// answered.
    async fn call(
        &self,
        addressed: Addressed,
        region: &str,
        action: &str,
        params: &[(&str, &str)],
    ) -> Answer {
        self.called(addressed, region, action, params, false).await
    }

    /// The same call, made as the IN-PROCESS hop one emulated service makes into this one:
    /// the chain-depth extension the framework stamps on every callback is what marks it, and
    /// an external request carries none of it.
    async fn called_in_process(&self, region: &str, action: &str, params: &[(&str, &str)]) -> Answer {
        self.called(Addressed::SignedScope, region, action, params, true)
            .await
    }

    async fn called(
        &self,
        addressed: Addressed,
        region: &str,
        action: &str,
        params: &[(&str, &str)],
        in_process: bool,
    ) -> Answer {
        let mut body = format!("Action={action}&Version=2010-03-31");
        for (name, value) in params {
            body.push('&');
            body.push_str(name);
            body.push('=');
            body.push_str(&percent_encode(value));
        }
        let builder = ::http::Request::builder()
            .method("POST")
            .uri("https://sns.amazonaws.com/")
            .header("content-type", "application/x-www-form-urlencoded");
        let builder = match addressed {
            Addressed::SignedScope => builder.header("host", "sns.amazonaws.com").header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 Credential=AKIDTESTTESTTESTTEST/20260101/{region}/sns/\
                     aws4_request, SignedHeaders=host, Signature=0000"
                ),
            ),
            Addressed::RegionalHost => {
                builder.header("host", format!("sns.{region}.amazonaws.com"))
            }
        };
        let builder = if in_process {
            builder.extension(::smithy_server_runtime::CallbackRecursionDepth(1))
        } else {
            builder
        };
        let request = builder
            .body(bytes::Bytes::from(body))
            .expect("the test request is well formed");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let request_id_header = response
            .headers()
            .get("x-amzn-requestid")
            .and_then(|value| value.to_str().ok())
            .map(str::to_string);
        Answer {
            status,
            body: String::from_utf8_lossy(response.body()).to_string(),
            request_id_header,
        }
    }

    /// Make one ACCOUNT API call (`restJson1`, one URI per operation), answering its HTTP
    /// status and body. The credential scope names that service, which is what routes it
    /// there.
    async fn account_call(&self, uri: &str, region_name: &str) -> (u16, String) {
        let request = ::http::Request::builder()
            .method("POST")
            .uri(uri)
            .header("host", "account.us-east-1.amazonaws.com")
            .header("content-type", "application/json")
            .header(
                "authorization",
                "AWS4-HMAC-SHA256 Credential=AKIDTESTTESTTESTTEST/20260101/us-east-1/account/\
                 aws4_request, SignedHeaders=host, Signature=0000",
            )
            .body(bytes::Bytes::from(format!(
                r#"{{"RegionName":"{region_name}"}}"#
            )))
            .expect("the test request is well formed");
        let response = self.router.dispatch(request).await;
        (
            response.status().as_u16(),
            String::from_utf8_lossy(response.body()).to_string(),
        )
    }
}

/// The actions a row presents to a Region, and the parameters each carries: an account-wide
/// listing (the one the issue cited), a read that names a topic, a control-plane MUTATION, a
/// publish and a topic's subscription listing — so the admission is shown to land ahead of
/// each class rather than only ahead of one listing.
fn calls(region: &str) -> Vec<(&'static str, Vec<(String, String)>)> {
    let topic = topic_arn(region, TOPIC);
    vec![
        ("ListTopics", vec![]),
        (
            "GetTopicAttributes",
            vec![("TopicArn".to_string(), topic.clone())],
        ),
        ("CreateTopic", vec![("Name".to_string(), TOPIC.to_string())]),
        (
            "Publish",
            vec![
                ("TopicArn".to_string(), topic.clone()),
                ("Message".to_string(), "hello".to_string()),
            ],
        ),
        (
            "ListSubscriptionsByTopic",
            vec![("TopicArn".to_string(), topic)],
        ),
    ]
}

/// The topic every row names. The rule is about the Region a request addresses, so nothing
/// else about the topic varies.
const TOPIC: &str = "region-opt-in-admission";

/// The ARN Amazon SNS mints for a topic of this account in `region`.
fn topic_arn(region: &str, name: &str) -> String {
    format!(
        "arn:aws:sns:{region}:{}:{name}",
        ::engine::emulator_account_id()
    )
}

/// Borrow a parameter list as the call harness takes it.
fn as_params(params: &[(String, String)]) -> Vec<(&str, &str)> {
    params
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect()
}

/// Assert that `answer` is the refusal a Region the account has not turned on answers with:
/// the status, the code and the sentence, which are the whole answer.
fn assert_refused(case: &str, answer: &Answer) {
    let message = answer.element("Message").unwrap_or_default();
    assert_eq!(
        (answer.status, answer.code().as_str(), message.as_str()),
        (FORBIDDEN, INVALID_CLIENT_TOKEN_ID, INVALID_TOKEN_SENTENCE),
        "case {case}: expected {FORBIDDEN} {INVALID_CLIENT_TOKEN_ID} with AWS's own sentence, \
         got {} with {:?}",
        answer.status,
        answer.body
    );
}

/// Every call addressed to a Region the account has not opted into is refused — and refused
/// the same way whichever field of the endpoint names that Region.
#[tokio::test]
async fn a_region_the_account_has_not_opted_into_refuses_every_call() {
    let endpoint = Endpoint::new();

    for region in OPT_IN_REGIONS {
        for addressed in ADDRESSINGS {
            for (action, params) in calls(region) {
                let answer = endpoint
                    .call(addressed, region, action, &as_params(&params))
                    .await;
                let case = format!("{action} in {region} addressed by {addressed:?}");
                assert_refused(&case, &answer);
                // ...and nothing a client could read as the answer of an available Region:
                // no listing, and no resource minted by the refused create.
                for element in ["Topics", "TopicArn", "Subscriptions", "MessageId"] {
                    assert!(
                        answer.element(element).is_none(),
                        "case {case}: a Region the account cannot use must not answer a \
                         <{element}> a client could read as an available Region, got {:?}",
                        answer.body
                    );
                }
            }
        }
    }
}

/// A Region the account CAN use serves those calls: the Regions AWS turns on by default, and
/// the Region codes no opt-in is published for at all. The create is read back where it was
/// made, which is what a Region being open means.
#[tokio::test]
async fn a_region_the_account_can_use_serves_its_calls() {
    let endpoint = Endpoint::new();

    for region in DEFAULT_ENABLED_REGIONS.iter().chain(&UNPUBLISHED_REGIONS) {
        for addressed in ADDRESSINGS {
            let answer = endpoint.call(addressed, region, "ListTopics", &[]).await;
            assert_eq!(
                answer.status, 200,
                "case ListTopics in {region} addressed by {addressed:?}: a Region this account \
                 can use serves its calls, got {} with {:?}",
                answer.status, answer.body
            );
        }
        assert_round_trip(&endpoint, region).await;
    }
}

/// Enabling an opt-in Region through the ACCOUNT API opens it for this service, and disabling
/// it again closes it — the admission reads the account's own opt-in state rather than a copy
/// of a catalogue.
#[tokio::test]
async fn enabling_a_region_through_the_account_api_opens_it_for_this_service() {
    let endpoint = Endpoint::new();

    // Before any opt-in: refused, and the refused create mints nothing.
    let created = endpoint
        .call(
            Addressed::SignedScope,
            OPTED_IN_REGION,
            "CreateTopic",
            &[("Name", TOPIC)],
        )
        .await;
    assert_refused(
        &format!("CreateTopic in {OPTED_IN_REGION} before the opt-in"),
        &created,
    );

    // The opt-in itself, made through the API that owns it.
    let (status, body) = endpoint.account_call("/enableRegion", OPTED_IN_REGION).await;
    assert_eq!(
        status, 200,
        "case EnableRegion {OPTED_IN_REGION}: the opt-in must be accepted, got {status} with \
         {body:?}"
    );

    // The opt-in completes on the Account API's own schedule, so the row polls for the answer
    // to change rather than waiting out a span it was told.
    let listed = poll_until_served(&endpoint, "after the opt-in", OPTED_IN_REGION).await;
    assert!(
        listed.element("TopicArn").is_none(),
        "case ListTopics in {OPTED_IN_REGION} after the opt-in: the Region a refused create \
         addressed holds nothing, got {:?}",
        listed.body
    );

    // An open Region serves the whole surface: the topic is created there and read back from
    // there.
    assert_round_trip(&endpoint, OPTED_IN_REGION).await;

    // Disabling it again closes the Region: the endpoint stops serving this account.
    let (status, body) = endpoint
        .account_call("/disableRegion", OPTED_IN_REGION)
        .await;
    assert_eq!(
        status, 200,
        "case DisableRegion {OPTED_IN_REGION}: the opt-out must be accepted, got {status} with \
         {body:?}"
    );
    let refused = poll_until_refused(&endpoint, OPTED_IN_REGION).await;
    assert_refused(
        &format!("ListTopics in {OPTED_IN_REGION} after the opt-out"),
        &refused,
    );
}

/// The IN-PROCESS hop one emulated service makes into this one is not a client's request at a
/// regional front door, so it is not held to the account's Region opt-in — while the very same
/// call made by a client in the same Region is. Both halves, over every opt-in Region of the
/// table, because the second is what keeps the first from being a way around the admission:
/// the marker is the chain-depth extension the framework stamps on a callback, which a client's
/// request carries none of.
#[tokio::test]
async fn the_in_process_hop_of_another_service_is_not_held_to_the_opt_in() {
    let endpoint = Endpoint::new();

    for region in OPT_IN_REGIONS {
        let name = format!("{TOPIC}-provisioned");
        let created = endpoint
            .called_in_process(region, "CreateTopic", &[("Name", name.as_str())])
            .await;
        assert_eq!(
            (created.status, created.element("TopicArn")),
            (200, Some(topic_arn(region, &name))),
            "case CreateTopic in {region} as the in-process hop: expected it served, got {} \
             with {:?}",
            created.status,
            created.body
        );
        let listed = endpoint
            .called_in_process(region, "ListTopics", &[])
            .await;
        assert!(
            listed.status == 200 && listed.elements("TopicArn").contains(&topic_arn(region, &name)),
            "case ListTopics in {region} as the in-process hop: the topic is read back where it \
             was created, got {} with {:?}",
            listed.status,
            listed.body
        );
        // The same two calls from a CLIENT are refused all the same.
        for action in ["CreateTopic", "ListTopics"] {
            let answer = endpoint
                .call(Addressed::SignedScope, region, action, &[("Name", name.as_str())])
                .await;
            assert_refused(
                &format!("{action} in {region} from a client"),
                &answer,
            );
        }
    }
}

/// Create a topic in `region` and read it back from there: the create is served, mints the
/// ARN of that Region, and the listing of that Region reports it.
async fn assert_round_trip(endpoint: &Endpoint, region: &str) {
    let name = format!("{TOPIC}-roundtrip");
    let created = endpoint
        .call(
            Addressed::SignedScope,
            region,
            "CreateTopic",
            &[("Name", name.as_str())],
        )
        .await;
    assert_eq!(
        (created.status, created.element("TopicArn")),
        (200, Some(topic_arn(region, &name))),
        "case CreateTopic in {region}: an open Region creates the topic, got {} with {:?}",
        created.status,
        created.body
    );
    let listed = endpoint
        .call(Addressed::SignedScope, region, "ListTopics", &[])
        .await;
    assert!(
        listed.status == 200 && listed.elements("TopicArn").contains(&topic_arn(region, &name)),
        "case ListTopics in {region} after the create: the topic is read back where it was \
         created, got {} with {:?}",
        listed.status,
        listed.body
    );
}

/// Poll `ListTopics` in `region` until it is SERVED, answering what it answered then.
///
/// The condition, not a duration: a Region whose opt-in has not settled yet is still refused,
/// so the row looks again until the Region serves it or the generous [`SETTLE_DEADLINE`]
/// passes.
async fn poll_until_served(endpoint: &Endpoint, case: &str, region: &str) -> Answer {
    let started = Instant::now();
    let mut last = String::new();
    while started.elapsed() < SETTLE_DEADLINE {
        let answer = endpoint
            .call(Addressed::SignedScope, region, "ListTopics", &[])
            .await;
        if answer.status == 200 {
            return answer;
        }
        last = answer.body;
        tokio::time::sleep(POLL_INTERVAL).await;
    }
    panic!(
        "case {case}: {region} never served ListTopics within {SETTLE_DEADLINE:?}, last {last:?}"
    )
}

/// Poll `ListTopics` in `region` until it is REFUSED as a Region the account cannot use,
/// answering that refusal — the mirror of [`poll_until_served`] for an opt-out that has to
/// settle.
async fn poll_until_refused(endpoint: &Endpoint, region: &str) -> Answer {
    let started = Instant::now();
    let mut last = String::new();
    while started.elapsed() < SETTLE_DEADLINE {
        let answer = endpoint
            .call(Addressed::SignedScope, region, "ListTopics", &[])
            .await;
        if answer.code() == INVALID_CLIENT_TOKEN_ID {
            return answer;
        }
        last = answer.body;
        tokio::time::sleep(POLL_INTERVAL).await;
    }
    panic!(
        "case the opt-out of {region}: it never stopped serving ListTopics within \
         {SETTLE_DEADLINE:?}, last {last:?}"
    )
}
