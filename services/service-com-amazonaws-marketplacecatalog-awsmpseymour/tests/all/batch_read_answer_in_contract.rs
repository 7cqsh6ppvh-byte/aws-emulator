// SPDX-License-Identifier: CC0-1.0

//! What a batch entity read may report, over GENERATED entity ids rather than a
//! hand-written table, driven over HTTP against one running emulator.
//!
//! The rule under test: every value this operation REPORTS is one the shape that reports
//! it can hold. Both members of its answer are maps whose KEY targets `EntityId` —
//! `@length(min: 1, max: 255)` with `@pattern("^[a-zA-Z0-9][.a-zA-Z0-9/-]+[a-zA-Z0-9]$")`
//! (`smithy_query(query="shape", shape="Errors,EntityDetails,EntityId")`) — and an entry
//! is reported under the id it asked for, so:
//!
//! * a batch every entry of which is inside that shape answers 200, and every key of
//!   either map is inside the shape AND one of the ids the call asked for;
//! * a batch carrying an entry OUTSIDE it is refused with the modelled
//!   `ValidationException` (422), in the sentence a single read of that id answers, and
//!   reports no entry at all — a value no key of the answer could be is never echoed
//!   back under one;
//! * a refused batch changes nothing: the entity the catalog holds reads back exactly as
//!   it did before, through the same batch read.
//!
//! The ids are drawn by a generator from a fixed seed (printed in every assertion) so the
//! suite runs the same bounded set of cases on every machine and writes nothing to disk.
//! What each case is weighed against is computed by matching the drawn id against the
//! modelled `@pattern` and `@length` — written out below as the model states them, so an
//! implementation judging ids by a rule of its own cannot make this suite pass.
//!
//! Every case goes through the real router — routing, deserialization, the handler, the
//! persisted state and serialization — so what it asserts is the wire behaviour a client
//! sees.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use regex::Regex;
use serde_json::{json, Value};
use service_com_amazonaws_marketplacecatalog_awsmpseymour::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The catalog every operation's `Catalog` member documents as its fixed value.
const CATALOG: &str = "AWSMarketplace";

/// A SigV4 credential scope naming this service's signing name (`aws-marketplace`), which
/// is what routes a request here.
const SIGNED_FOR_EU_WEST_1: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDEXAMPLE/20260101/eu-west-1/aws-marketplace/aws4_request, \
     SignedHeaders=host, Signature=abc";

/// The syntax the model states for an `EntityId`, verbatim — the shape both map keys of
/// this operation's answer target, and the string a refusal quotes.
const ENTITY_ID_PATTERN: &str = "^[a-zA-Z0-9][.a-zA-Z0-9/-]+[a-zA-Z0-9]$";

/// How long an `EntityId` may be: that shape's `@length(min: 1, max: 255)`.
const ENTITY_ID_MAX: usize = 255;

/// The largest `EntityRequestList` the model accepts: `@length(min: 1, max: 20)`.
const ENTITY_REQUEST_LIST_MAX: usize = 20;

/// The characters an `EntityId` may begin or end with, from the pattern's `[a-zA-Z0-9]`:
/// a spread of the digit and letter classes rather than all 62, so a drawn id stays short
/// to read while still mixing the classes.
const ID_EDGE: &[char] = &['0', '7', 'a', 'q', 'A', 'Z'];

/// The characters an `EntityId` may carry between its first and last, from the pattern's
/// `[.a-zA-Z0-9/-]`.
const ID_MIDDLE: &[char] = &['0', '9', 'a', 'z', 'B', '.', '/', '-'];

/// Characters the pattern admits nowhere in an entity id — each one outside
/// `[.a-zA-Z0-9/-]`, so a drawn id carrying one is no entity id at all.
const OUTSIDE_THE_PATTERN: &[char] = &['_', ' ', '!', '#', '@', '*', ':', '\t'];

/// The seed the cases below are drawn with — the 32 bytes the generator's ChaCha
/// algorithm takes. FIXED, so every machine runs the same cases, and named in every
/// assertion so a failure says which draw produced it.
const SEED: &str = "mpcatalog-batch-answer-contract!";

/// How many generated batches the property runs over. Bounded: each case is one
/// in-process request against one already-standing emulator.
const CASES: usize = 40;

/// How long this suite waits for a change set to end its run before it gives up: far more
/// than the spans the implementation publishes, so a loaded machine is not a failure.
const RUN_DEADLINE: Duration = Duration::from_secs(60);

/// How long this suite waits between two reads of the change set it is waiting on.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// What the emulator answered: the HTTP status and the JSON body.
struct Answer {
    status: u16,
    body: Value,
}

impl Answer {
    /// The wire error code (`__type`), or the empty string on a success.
    fn error_code(&self) -> &str {
        let raw = self.body["__type"].as_str().unwrap_or_default();
        raw.rsplit('#').next().unwrap_or(raw)
    }

    /// The string at `pointer`, or the empty string.
    fn text(&self, pointer: &str) -> String {
        self.body
            .pointer(pointer)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }

    /// The fault this answer carries: every error of this service spells it `Message`.
    fn message(&self) -> String {
        self.text("/Message")
    }

    /// The JSON object at `pointer` as a map, or an empty one when the member is absent.
    fn map(&self, pointer: &str) -> serde_json::Map<String, Value> {
        self.body
            .pointer(pointer)
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default()
    }
}

/// One emulator: a router carrying only this service, over one shared engine.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(engine));
    router
}

async fn call(router: &MultiServiceRouter, method: &str, uri: &str, body: Option<Value>) -> Answer {
    let payload = body.map(|value| value.to_string()).unwrap_or_default();
    let mut builder = ::http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", "catalog.marketplace.eu-west-1.amazonaws.com")
        .header("authorization", SIGNED_FOR_EU_WEST_1);
    if !payload.is_empty() {
        builder = builder.header("content-type", "application/json");
    }
    let request = builder
        .body(Bytes::from(payload))
        .expect("the test request is well formed");

    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let bytes = response.into_body();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or_else(|error| {
            panic!(
                "{method} {uri} answered a body that is not JSON ({error}): {:?}",
                String::from_utf8_lossy(&bytes)
            )
        })
    };
    Answer { status, body }
}

/// The batch read of `entity_ids`, every entry naming the one catalog this service has.
async fn batch_read(router: &MultiServiceRouter, entity_ids: &[String]) -> Answer {
    let entries: Vec<Value> = entity_ids
        .iter()
        .map(|entity_id| json!({"Catalog": CATALOG, "EntityId": entity_id}))
        .collect();
    call(
        router,
        "POST",
        "/BatchDescribeEntities",
        Some(json!({"EntityRequestList": entries})),
    )
    .await
}

/// Create one entity through a change set, wait for that change set's run to END (polled,
/// never slept for a fixed time) and answer the id the catalog ends up holding.
async fn created_entity(router: &MultiServiceRouter) -> String {
    let started = call(
        router,
        "POST",
        "/StartChangeSet",
        Some(json!({
            "Catalog": CATALOG,
            "ChangeSet": [{
                "ChangeType": "CreateProduct",
                "Entity": {"Type": "AmiProduct@1.0"},
                "Details": json!({"ProductTitle": "batch-answer-contract"}).to_string(),
            }],
        })),
    )
    .await;
    assert_eq!(
        started.status, 200,
        "StartChangeSet must answer 200, got {} with {:?}",
        started.status, started.body
    );
    let change_set_id = started.text("/ChangeSetId");

    let deadline = Instant::now() + RUN_DEADLINE;
    loop {
        let described = call(
            router,
            "GET",
            &format!("/DescribeChangeSet?catalog={CATALOG}&changeSetId={change_set_id}"),
            None,
        )
        .await;
        let status = described.text("/Status");
        if status == "SUCCEEDED" {
            break;
        }
        assert!(
            matches!(status.as_str(), "PREPARING" | "APPLYING"),
            "the change set must succeed, got status {status:?} with {:?}",
            described.body
        );
        assert!(
            Instant::now() < deadline,
            "change set {change_set_id} never ended its run, last status {status:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }

    let listed = call(
        router,
        "POST",
        "/ListEntities",
        Some(json!({"Catalog": CATALOG, "EntityType": "AmiProduct"})),
    )
    .await;
    listed
        .body
        .pointer("/EntitySummaryList/0/EntityId")
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| {
            panic!(
                "the applied change set must leave a readable entity, got {:?}",
                listed.body
            )
        })
}

/// Which of the three things an asked-for id can be, for one entry of a drawn batch.
#[derive(Debug, Clone)]
enum Asked {
    /// The entity this suite created: an id the catalog HOLDS.
    Held,
    /// An id inside the published syntax that the catalog does not hold.
    Inside(String),
    /// An id outside the published syntax: no entity id at all.
    Outside(String),
}

/// How a drawn id is taken outside the published syntax, each way a distinct class the
/// pattern or the length excludes.
#[derive(Debug, Clone, Copy)]
enum Broken {
    /// A character the pattern admits nowhere, in the middle.
    CharacterInside,
    /// The same character first — where even the middle class would not admit it.
    CharacterFirst,
    /// A `-`, `.` or `/` first: inside the middle class, outside the edge class.
    SeparatorFirst,
    /// The same, last.
    SeparatorLast,
    /// Shorter than the three characters the pattern's two edges and middle require.
    TooShort,
    /// Past the modelled `@length`.
    TooLong,
    /// Empty: the `@length(min: 1)` excludes it and so does the pattern.
    Empty,
}

/// One drawn batch: the ids it asks for, in order.
#[derive(Debug, Clone)]
struct Draw {
    asked: Vec<Asked>,
}

impl Draw {
    /// The ids this batch sends, with `held` standing in for the entity the catalog holds.
    fn entity_ids(&self, held: &str) -> Vec<String> {
        self.asked
            .iter()
            .map(|asked| match asked {
                Asked::Held => held.to_string(),
                Asked::Inside(id) | Asked::Outside(id) => id.clone(),
            })
            .collect()
    }
}

/// An id inside the published syntax: an edge character, one to `ENTITY_ID_MAX - 2`
/// middle characters, and an edge character.
fn inside_the_syntax() -> impl proptest::strategy::Strategy<Value = String> {
    use proptest::strategy::Strategy;

    (
        proptest::sample::select(ID_EDGE),
        proptest::collection::vec(proptest::sample::select(ID_MIDDLE), 1..=ENTITY_ID_MAX - 2),
        proptest::sample::select(ID_EDGE),
    )
        .prop_map(|(first, middle, last)| {
            let middle: String = middle.into_iter().collect();
            format!("{first}{middle}{last}")
        })
}

/// An id OUTSIDE the published syntax: one inside it, broken one of the seven ways a
/// caller's id can fall outside the shape that keys the answer.
fn outside_the_syntax() -> impl proptest::strategy::Strategy<Value = String> {
    use proptest::strategy::Strategy;

    let broken = proptest::sample::select(&[
        Broken::CharacterInside,
        Broken::CharacterFirst,
        Broken::SeparatorFirst,
        Broken::SeparatorLast,
        Broken::TooShort,
        Broken::TooLong,
        Broken::Empty,
    ][..]);
    (
        inside_the_syntax(),
        broken,
        proptest::sample::select(OUTSIDE_THE_PATTERN),
        proptest::sample::select(&['-', '.', '/'][..]),
        ENTITY_ID_MAX + 1..=ENTITY_ID_MAX * 4,
        1..=2usize,
    )
        .prop_map(|(inside, broken, foreign, separator, long, short)| match broken {
            Broken::CharacterInside => {
                let middle = inside.chars().count() / 2;
                let head: String = inside.chars().take(middle).collect();
                let tail: String = inside.chars().skip(middle).collect();
                format!("{head}{foreign}{tail}")
            }
            Broken::CharacterFirst => format!("{foreign}{inside}"),
            Broken::SeparatorFirst => format!("{separator}{inside}"),
            Broken::SeparatorLast => format!("{inside}{separator}"),
            Broken::TooShort => inside.chars().take(short).collect(),
            Broken::TooLong => {
                let padding: String = "a".repeat(long.saturating_sub(2));
                format!("a{padding}a")
            }
            Broken::Empty => String::new(),
        })
}

/// One drawn batch: one to twenty entries, each the entity the catalog holds, an id inside
/// the published syntax, or an id outside it.
fn draw_strategy() -> impl proptest::strategy::Strategy<Value = Draw> {
    use proptest::strategy::Strategy;

    let asked = proptest::prop_oneof![
        2 => proptest::strategy::Just(Asked::Held),
        3 => inside_the_syntax().prop_map(Asked::Inside),
        1 => outside_the_syntax().prop_map(Asked::Outside),
    ];
    proptest::collection::vec(asked, 1..=ENTITY_REQUEST_LIST_MAX)
        .prop_map(|asked| Draw { asked })
}

/// [`CASES`] batches drawn from [`draw_strategy`] with [`SEED`]. Nothing is written to
/// disk: failure persistence is off and the drawn cases are plain values.
fn generated_draws() -> Vec<Draw> {
    use proptest::strategy::{Strategy, ValueTree};
    use proptest::test_runner::{Config, RngAlgorithm, TestRng, TestRunner};

    assert_eq!(
        SEED.len(),
        32,
        "the generator's seed is 32 bytes, got {}",
        SEED.len()
    );
    let mut runner = TestRunner::new_with_rng(
        Config {
            // The count is the caller's; what this configuration contributes is that no
            // failure is persisted to disk.
            failure_persistence: None,
            ..Config::default()
        },
        TestRng::from_seed(RngAlgorithm::ChaCha, SEED.as_bytes()),
    );
    let strategy = draw_strategy();
    (0..CASES)
        .map(|case| {
            strategy
                .new_tree(&mut runner)
                .unwrap_or_else(|error| {
                    panic!("seed {SEED:?}: case {case} could not be generated: {error}")
                })
                .current()
        })
        .collect()
}

/// Whether `value` is a value the `EntityId` shape can hold: inside its modelled
/// `@length` and matching its modelled `@pattern`, both as the model states them.
fn admits(pattern: &Regex, value: &str) -> bool {
    value.chars().count() <= ENTITY_ID_MAX && pattern.is_match(value)
}

/// RULE: a batch read reports every entry under the id it asked for, and the key that
/// reports it is an `EntityId` — so a batch of ids that shape admits answers 200 with
/// every key inside the shape, and a batch carrying one it does not is refused with the
/// modelled `ValidationException` instead of answering a key no `EntityId` can be.
#[tokio::test]
async fn every_value_a_batch_read_reports_is_one_its_own_shape_admits() {
    let router = emulator();
    let held = created_entity(&router).await;
    let pattern = Regex::new(ENTITY_ID_PATTERN).expect("the modelled pattern is a regex");
    assert!(
        admits(&pattern, &held),
        "seed {SEED:?}: the id the catalog minted must itself be an EntityId, got \
         {held:?}"
    );

    // What the held entity reads back as before any refused call, for the no-write
    // invariant below.
    let before = batch_read(&router, std::slice::from_ref(&held))
        .await
        .map("/EntityDetails");

    // Both answers the rule names have to be reached, or the property asserted only one
    // of them.
    let mut served = 0usize;
    let mut refused = 0usize;

    for (index, draw) in generated_draws().into_iter().enumerate() {
        let asked = draw.entity_ids(&held);
        let case = format!(
            "seed {SEED:?} case {index}: {} entries, {:?}",
            asked.len(),
            draw.asked
        );
        // The first entry the key's own shape cannot hold, in request order.
        let refused_by = asked.iter().find(|id| !admits(&pattern, id)).cloned();
        let answer = batch_read(&router, &asked).await;

        if let Some(outside) = refused_by {
            refused += 1;
            assert_eq!(
                (answer.status, answer.error_code()),
                (422, "ValidationException"),
                "case {case:?}: an entry outside the EntityId shape must be refused for \
                 the call, got {} {:?} with {:?}",
                answer.status,
                answer.error_code(),
                answer.body
            );
            assert_eq!(
                answer.message(),
                format!(
                    "[Requested entity id '{outside}' is invalid. It should match with \
                     {ENTITY_ID_PATTERN}.]"
                ),
                "case {case:?}: the refusal names the id and the syntax it had to \
                 satisfy, got {:?}",
                answer.message()
            );
            assert!(
                answer.body.pointer("/Errors").is_none()
                    && answer.body.pointer("/EntityDetails").is_none(),
                "case {case:?}: a refused call reports no entry at all, got {:?}",
                answer.body
            );

            // A READ DOES NOT WRITE: the entity the catalog holds reads back unchanged
            // through the same operation after the refusal.
            let after = batch_read(&router, std::slice::from_ref(&held))
                .await
                .map("/EntityDetails");
            assert_eq!(
                after, before,
                "case {case:?}: a refused batch read must leave the catalog as it was, \
                 got {after:?}"
            );
            continue;
        }

        assert_eq!(
            answer.status, 200,
            "case {case:?}: a batch of ids the answer can key must be served, got {} \
             with {:?}",
            answer.status, answer.body
        );
        served += 1;
        let details = answer.map("/EntityDetails");
        let errors = answer.map("/Errors");
        let requested: BTreeSet<String> = asked.iter().cloned().collect();
        let reported: BTreeSet<String> = details.keys().chain(errors.keys()).cloned().collect();
        assert_eq!(
            reported, requested,
            "case {case:?}: every entry is reported exactly once, under the id it asked \
             for, got {:?}",
            answer.body
        );
        for key in &reported {
            let length = key.chars().count();
            assert!(
                admits(&pattern, key),
                "case {case:?}: a reported key must be a value the EntityId that types it \
                 admits — inside {ENTITY_ID_MAX} characters and matching \
                 {ENTITY_ID_PATTERN} — got {length} characters: {key:?}"
            );
            assert!(
                !(details.contains_key(key) && errors.contains_key(key)),
                "case {case:?}: an entry is reported in one map, not both, got {key:?} in \
                 {:?}",
                answer.body
            );
        }
        assert_eq!(
            details.keys().cloned().collect::<Vec<String>>(),
            if requested.contains(&held) {
                vec![held.clone()]
            } else {
                Vec::new()
            },
            "case {case:?}: EntityDetails holds exactly the entities the catalog has, got \
             {:?}",
            answer.body
        );
        for (key, detail) in &errors {
            assert_eq!(
                detail["ErrorCode"].as_str().unwrap_or_default(),
                "ResourceNotFoundException",
                "case {case:?}: an id the answer can key but the catalog does not hold is \
                 reported missing, got {detail:?}"
            );
            assert_eq!(
                detail["ErrorMessage"].as_str().unwrap_or_default(),
                format!("Requested entity '{key}' does not exist."),
                "case {case:?}: the entry's message must be built from the request, got \
                 {detail:?}"
            );
        }
    }

    assert!(
        served > 0 && refused > 0,
        "seed {SEED:?}: the draws must reach both answers of the rule, got {served} \
         served and {refused} refused out of {CASES}"
    );
}
