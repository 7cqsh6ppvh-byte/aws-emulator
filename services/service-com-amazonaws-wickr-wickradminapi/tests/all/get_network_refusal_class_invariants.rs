// SPDX-License-Identifier: CC0-1.0

//! The INVARIANTS behind which class a read of one network answers in, over GENERATED
//! path labels rather than a hand-written table, driven over HTTP against one running
//! emulator.
//!
//! The rule under test: a read of one network resolves the `networkId` label against the
//! caller's own account before it reads anything, so which class it answers in follows
//! ONLY from what the store can say about that label — never from the label's digits.
//! Four things a label can be, and the three classes they fall in:
//!
//! * a network this store holds — reported, HTTP 200;
//! * an id this store minted and DELETED — the permission class, the modelled
//!   `ForbiddenError` (`@httpError(403)`, from
//!   `smithy_query(query="operation",operation="GetNetwork")`) with the "gone" sentence:
//!   the resource behind the label is one these credentials may not be shown;
//! * a well-formed id this store cannot PLACE as a network of this account — the
//!   authentication class, the modelled `UnauthorizedError` (`@httpError(401)`), because
//!   the label resolves nowhere in the credential's own scope;
//! * a label outside `NetworkId` (`@length(8, 8)`, `@pattern ^[0-9]{8}$`, from
//!   `smithy_query(query="shape",shape="NetworkId")`) — the permission class,
//!   `ForbiddenError` (403), denied at the boundary in front of the operation.
//!
//! Three further invariants hold over every generated label, and are what a table of
//! fixed rows cannot show:
//!
//! * NON-DISCLOSURE — a refusal states only the fixed sentence for its class and repeats
//!   neither the label it was asked about nor anything about whether a network holds it;
//! * IDEMPOTENCE — asking again answers identically, so a refusal is a function of the
//!   store's placement of the label and of nothing accumulated by asking;
//! * A READ DOES NOT WRITE — after any number of refused reads the networks this store
//!   holds report exactly what they reported before, and the listing of them is
//!   unchanged: a refused label is never minted, never recorded as deleted, and never
//!   removes a network.
//!
//! The labels are drawn by a generator from a fixed seed (printed in every assertion) so
//! the suite runs the same bounded set of cases on every machine and writes nothing to
//! disk. The expectation each case is weighed against is computed from the ids this case
//! itself created, not from the handler, so a label the generator happens to draw equal
//! to a minted id is still judged by what the store can place.
//!
//! Every case goes through the real multi-service router — route resolution, restJson1
//! deserialization, modelled-constraint validation, the handler and response
//! serialization — so what it asserts is the wire behaviour a client sees.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_wickr_wickradminapi::state::{
    ACCESS_DENIED_MESSAGE, NETWORK_GONE_MESSAGE,
};
use smithy_server_runtime::MultiServiceRouter;

/// The status the model declares for `ForbiddenError` — the permission class.
const FORBIDDEN_STATUS: u16 = 403;

/// The status the model declares for `UnauthorizedError` — the authentication class.
const UNAUTHORIZED_STATUS: u16 = 401;

/// How long a `NetworkId` is: `@length(8, 8)` with `@pattern ^[0-9]{8}$`.
const NETWORK_ID_LENGTH: usize = 8;

/// The characters a `NetworkId` is made of, from that pattern — the whole digit space, so
/// a drawn id can carry leading zeros and repeated digits as readily as not.
const ID_DIGITS: &[char] = &['0', '1', '2', '3', '4', '5', '6', '7', '8', '9'];

/// The characters a generated label OUTSIDE `NetworkId` is made of: digits, letters of
/// either case and the two separators a caller is most likely to send. No `/`, so a
/// generated label stays one path segment and cannot reach another route.
const LABEL_CHARACTERS: &[char] = &['0', '5', '9', 'a', 'x', 'Z', '-', '_'];

/// The longest generated label outside `NetworkId`: enough to run either side of the
/// modelled length without making the case about size.
const LABEL_MAX_LENGTH: usize = 12;

/// The seed the cases below are drawn with — the 32 bytes the generator's ChaCha
/// algorithm takes. FIXED, so every machine runs the same cases, and named in every
/// assertion so a failure says which draw produced it.
const SEED: &str = "wickr-getnetwork-refusal-class!!";

/// How many generated cases the property runs over. Bounded: each case stands up its own
/// store and makes a handful of in-process requests, so the suite stays fast.
const CASES: usize = 24;

/// One answer as a client sees it: the status, the `x-amzn-errortype` header restJson1
/// resolves an error shape from, and the parsed body.
struct Answer {
    status: u16,
    error_type: String,
    body: Value,
}

impl Answer {
    /// The `message` member of the body, or `""` when there is none.
    fn message(&self) -> &str {
        self.body["message"].as_str().unwrap_or_default()
    }

    /// The `__type` discriminator of the body, or `""` when there is none.
    fn wire_code(&self) -> &str {
        self.body["__type"].as_str().unwrap_or_default()
    }
}

/// What a read of one label must answer, decided by what the store can say about it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Expected {
    /// The store holds a network under this id: it is reported.
    Reported,
    /// The store minted this id and the network is gone.
    Gone,
    /// The store cannot place this well-formed id as a network of this account.
    Unplaceable,
    /// The label is no `NetworkId` at all.
    OutsideTheShape,
}

impl Expected {
    /// The HTTP status the class answers with.
    fn status(self) -> u16 {
        match self {
            Self::Reported => 200,
            Self::Gone | Self::OutsideTheShape => FORBIDDEN_STATUS,
            Self::Unplaceable => UNAUTHORIZED_STATUS,
        }
    }

    /// The modelled error shape the class answers with, or `""` when it is no refusal.
    fn shape(self) -> &'static str {
        match self {
            Self::Reported => "",
            Self::Gone | Self::OutsideTheShape => "ForbiddenError",
            Self::Unplaceable => "UnauthorizedError",
        }
    }

    /// The fixed sentence this API states for the class, or `""` when it is no refusal.
    fn message(self) -> &'static str {
        match self {
            Self::Reported => "",
            Self::Gone => NETWORK_GONE_MESSAGE,
            Self::Unplaceable | Self::OutsideTheShape => ACCESS_DENIED_MESSAGE,
        }
    }
}

/// One generated case: how many networks the store holds, how many it minted and deleted,
/// and which label the read is asked about.
#[derive(Debug, Clone)]
struct Draw {
    /// Networks this case creates and keeps.
    kept: usize,
    /// Networks this case creates and then deletes.
    doomed: usize,
    /// A well-formed id drawn from the whole `NetworkId` digit space.
    id: String,
    /// A label drawn from outside `NetworkId`.
    label: String,
    /// Which of the four things a label can be this case asks about.
    kind: usize,
    /// Which of the case's own networks it asks about, when `kind` names one.
    index: usize,
}

impl Draw {
    /// The label this case reads, and what the store's own bookkeeping says the answer
    /// must be. A `kind` naming a network this case did not create falls back to the drawn
    /// id, so no case is skipped; a drawn id that collides with a minted one is judged by
    /// membership, not by how it was drawn.
    fn probe(&self, kept: &[String], doomed: &[String]) -> (String, Expected) {
        let chosen = match self.kind {
            1 => kept.get(self.index % kept.len().max(1)).cloned(),
            2 => doomed.get(self.index % doomed.len().max(1)).cloned(),
            3 => Some(self.label.clone()),
            _ => Some(self.id.clone()),
        };
        let label = chosen.unwrap_or_else(|| self.id.clone());
        let expected = if kept.contains(&label) {
            Expected::Reported
        } else if doomed.contains(&label) {
            Expected::Gone
        } else if label.len() == NETWORK_ID_LENGTH && label.chars().all(|c| c.is_ascii_digit()) {
            Expected::Unplaceable
        } else {
            Expected::OutsideTheShape
        };
        (label, expected)
    }
}

/// The cases: a store holding one or two networks, zero to two of them minted and
/// deleted, and a label that is one of the four things a label can be.
fn draw_strategy() -> impl proptest::strategy::Strategy<Value = Draw> {
    use proptest::strategy::Strategy;

    let id = proptest::collection::vec(proptest::sample::select(ID_DIGITS), NETWORK_ID_LENGTH)
        .prop_map(|digits| digits.into_iter().collect::<String>());
    // A label outside `NetworkId`: anything from one to `LABEL_MAX_LENGTH` characters of
    // the set above. One that happens to come out as eight digits is carried past the
    // modelled length so the row stays the class it was drawn for.
    let label = proptest::collection::vec(
        proptest::sample::select(LABEL_CHARACTERS),
        1..=LABEL_MAX_LENGTH,
    )
    .prop_map(|characters| {
        let drawn: String = characters.into_iter().collect();
        if drawn.len() == NETWORK_ID_LENGTH && drawn.chars().all(|c| c.is_ascii_digit()) {
            format!("{drawn}x")
        } else {
            drawn
        }
    });
    (1..=2usize, 0..=2usize, id, label, 0..4usize, 0..3usize).prop_map(
        |(kept, doomed, id, label, kind, index)| Draw {
            kept,
            doomed,
            id,
            label,
            kind,
            index,
        },
    )
}

/// [`CASES`] draws from [`draw_strategy`], taken with [`SEED`]. Nothing is written to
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
            // The count is the loop's below, which draws one value tree per case; what this
            // configuration contributes is that no failure is persisted to disk.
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

/// A fresh emulator holding only this service, over its own engine, so one case's
/// networks are invisible to another's.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // The signature is not the subject here: every request below is an AUTHENTICATED one,
    // and what is under test is how the read classifies the label it carries.
    router.set_request_authentication(false);
    router.register_service(service_com_amazonaws_wickr_wickradminapi::EmulatedService::new(
        engine,
    ));
    router
}

/// One request/response round trip.
async fn call(router: &MultiServiceRouter, method: &str, uri: &str, body: Option<Value>) -> Answer {
    let payload = body
        .map(|value| serde_json::to_vec(&value).expect("serialize the request body"))
        .unwrap_or_default();
    let request = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", "admin.wickr.us-east-1.amazonaws.com")
        // The SigV4 credential scope is how the router picks the service.
        .header(
            "authorization",
            "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260102/us-east-1/wickr/aws4_request, \
             SignedHeaders=host, Signature=00",
        )
        .header("content-type", "application/json")
        .body(bytes::Bytes::from(payload))
        .expect("build the request");

    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let error_type = response
        .headers()
        .get("x-amzn-errortype")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_string();
    let raw = response.into_body();
    let body = if raw.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&raw)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&raw).into_owned()))
    };
    Answer {
        status,
        error_type,
        body,
    }
}

/// Create a network and return its minted id, failing the case if it was refused.
async fn create_network(router: &MultiServiceRouter, case: usize, name: &str) -> String {
    let answer = call(
        router,
        "POST",
        "/networks",
        Some(json!({ "networkName": name, "accessLevel": "STANDARD" })),
    )
    .await;
    assert!(
        (200..300).contains(&answer.status),
        "seed {SEED:?} case {case}: CreateNetwork {name:?} expected a success, got {} with {}",
        answer.status,
        answer.body
    );
    answer.body["networkId"]
        .as_str()
        .unwrap_or_else(|| {
            panic!("seed {SEED:?} case {case}: CreateNetwork {name:?} returned no networkId")
        })
        .to_string()
}

/// Delete a network and check a read of it is no longer served.
///
/// A delete of this service takes effect at once — the record is dropped and the id
/// recorded as deleted in the same call — so the read after it is the check and no wait
/// is involved.
async fn delete_network(router: &MultiServiceRouter, case: usize, network_id: &str) {
    let answer = call(router, "DELETE", &format!("/networks/{network_id}"), None).await;
    assert!(
        (200..300).contains(&answer.status),
        "seed {SEED:?} case {case}: DeleteNetwork expected a success, got {} with {}",
        answer.status,
        answer.body
    );
    let read = call(router, "GET", &format!("/networks/{network_id}"), None).await;
    assert_ne!(
        read.status, 200,
        "seed {SEED:?} case {case}: a deleted network must stop being served, got {}",
        read.body
    );
}

/// The ids `ListNetworks` reports, in the order it reports them.
async fn listed_ids(router: &MultiServiceRouter, case: usize) -> Vec<String> {
    let answer = call(router, "GET", "/networks", None).await;
    assert_eq!(
        answer.status, 200,
        "seed {SEED:?} case {case}: ListNetworks expected 200, got {} with {}",
        answer.status, answer.body
    );
    answer.body["networks"]
        .as_array()
        .unwrap_or_else(|| {
            panic!("seed {SEED:?} case {case}: ListNetworks reported no networks member")
        })
        .iter()
        .map(|network| {
            network["networkId"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        })
        .collect()
}

#[tokio::test]
async fn the_class_of_a_network_read_follows_only_from_what_the_store_can_place() {
    // What each class was drawn as, so a generated set that drifted into one class alone
    // cannot pass this as a property.
    let mut seen_reported = 0_usize;
    let mut seen_gone = 0_usize;
    let mut seen_unplaceable = 0_usize;
    let mut seen_outside = 0_usize;

    for (case, draw) in generated_draws().into_iter().enumerate() {
        let router = emulator();
        let mut kept = Vec::new();
        for which in 0..draw.kept {
            kept.push(create_network(&router, case, &format!("prop-kept-{case}-{which}")).await);
        }
        let mut doomed = Vec::new();
        for which in 0..draw.doomed {
            let id = create_network(&router, case, &format!("prop-gone-{case}-{which}")).await;
            delete_network(&router, case, &id).await;
            doomed.push(id);
        }

        // What a later caller must still see: each held network as it reads now, and the
        // listing of them.
        let mut before = Vec::new();
        for id in &kept {
            before.push(call(&router, "GET", &format!("/networks/{id}"), None).await.body);
        }
        let listed_before = listed_ids(&router, case).await;

        let (label, expected) = draw.probe(&kept, &doomed);
        match expected {
            Expected::Reported => seen_reported += 1,
            Expected::Gone => seen_gone += 1,
            Expected::Unplaceable => seen_unplaceable += 1,
            Expected::OutsideTheShape => seen_outside += 1,
        }

        let answer = call(&router, "GET", &format!("/networks/{label}"), None).await;
        assert_eq!(
            answer.status,
            expected.status(),
            "seed {SEED:?} case {case} ({label:?} is {expected:?}): expected status {}, got {} \
             with {}",
            expected.status(),
            answer.status,
            answer.body
        );
        if expected == Expected::Reported {
            assert_eq!(
                answer.body["networkId"].as_str(),
                Some(label.as_str()),
                "seed {SEED:?} case {case} ({label:?} is {expected:?}): expected the network \
                 back, got {}",
                answer.body
            );
        } else {
            assert_eq!(
                answer.wire_code(),
                expected.shape(),
                "seed {SEED:?} case {case} ({label:?} is {expected:?}): expected the modelled {} \
                 in the body, got {}",
                expected.shape(),
                answer.body
            );
            assert_eq!(
                answer.error_type,
                expected.shape(),
                "seed {SEED:?} case {case} ({label:?} is {expected:?}): expected x-amzn-errortype \
                 {}, got {:?}",
                expected.shape(),
                answer.error_type
            );
            assert_eq!(
                answer.message(),
                expected.message(),
                "seed {SEED:?} case {case} ({label:?} is {expected:?}): expected the fixed \
                 sentence {:?}, got {:?}",
                expected.message(),
                answer.message()
            );
            // Non-disclosure: a refusal body carries the error shape restJson1 resolves
            // the modelled error from and the fixed sentence, and NOTHING else — so it
            // can say nothing about the label it was asked about, nor about whether a
            // network holds it.
            let members: Vec<&String> = answer
                .body
                .as_object()
                .unwrap_or_else(|| {
                    panic!(
                        "seed {SEED:?} case {case} ({label:?} is {expected:?}): expected a \
                         modelled error body, got {}",
                        answer.body
                    )
                })
                .keys()
                .collect();
            assert!(
                members
                    .iter()
                    .all(|member| member.as_str() == "__type" || member.as_str() == "message"),
                "seed {SEED:?} case {case} ({label:?} is {expected:?}): a refusal must disclose \
                 nothing beyond its shape and its fixed sentence, got {members:?} in {}",
                answer.body
            );
        }

        // Idempotence: the same question answers the same way, so nothing about the
        // answer accumulates from having asked.
        let again = call(&router, "GET", &format!("/networks/{label}"), None).await;
        assert_eq!(
            (again.status, &again.body),
            (answer.status, &answer.body),
            "seed {SEED:?} case {case} ({label:?} is {expected:?}): asking again answered {} with \
             {} after {} with {}",
            again.status,
            again.body,
            answer.status,
            answer.body
        );

        // A read does not write: a refused label is neither minted nor recorded as
        // deleted, and the networks this store holds report exactly what they did.
        for (which, id) in kept.iter().enumerate() {
            let after = call(&router, "GET", &format!("/networks/{id}"), None).await;
            assert_eq!(
                after.status, 200,
                "seed {SEED:?} case {case} ({label:?} is {expected:?}): the network {id} this \
                 store holds must still be reported, got {} with {}",
                after.status, after.body
            );
            assert_eq!(
                after.body, before[which],
                "seed {SEED:?} case {case} ({label:?} is {expected:?}): the network {id} read \
                 back as {} after having read {:?}, was {}",
                after.body, label, before[which]
            );
        }
        assert_eq!(
            listed_ids(&router, case).await,
            listed_before,
            "seed {SEED:?} case {case} ({label:?} is {expected:?}): reading a label must not \
             change the listing of networks"
        );
        for id in &doomed {
            let after = call(&router, "GET", &format!("/networks/{id}"), None).await;
            assert_eq!(
                after.status,
                FORBIDDEN_STATUS,
                "seed {SEED:?} case {case} ({label:?} is {expected:?}): the deleted network {id} \
                 must stay in the permission class, got {} with {}",
                after.status,
                after.body
            );
        }
    }

    // The generated set has to reach every class, or the property above says nothing
    // about the ones it missed.
    for (class, count) in [
        ("a network the store holds", seen_reported),
        ("a network the store deleted", seen_gone),
        ("an id the store cannot place", seen_unplaceable),
        ("a label outside the modelled shape", seen_outside),
    ] {
        assert!(
            count > 0,
            "seed {SEED:?}: the {CASES} generated cases must cover {class}, got {count}"
        );
    }
}
