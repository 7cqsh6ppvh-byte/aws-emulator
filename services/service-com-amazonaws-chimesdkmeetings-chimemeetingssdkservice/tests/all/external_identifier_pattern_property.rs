// SPDX-License-Identifier: CC0-1.0

//! The documented character class of this service's caller-supplied external identifiers,
//! asserted as an INVARIANT over generated values rather than as a list of hand-picked
//! ones.
//!
//! `CreateMeetingRequest$ExternalMeetingId` and `CreateAttendeeRequest$ExternalUserId`
//! carry the same two-sentence paragraph in their member documentation
//! (`smithy_query(query="doc",shape="CreateMeetingRequest",member="ExternalMeetingId")` ->
//! "Pattern: `[-_&@+=,(){}\[\]\/«».:|'\"#a-zA-Z0-9À-ÿ\s]*`" … "Values that begin with
//! `aws:` are reserved. You can't configure a value that uses this prefix. Case
//! insensitive."). Neither `ExternalMeetingId` nor `ExternalUserId` carries a Smithy
//! `@pattern` trait (`smithy_query(query="shape",shape="ExternalMeetingId")` reports
//! `string, length 2..64, sensitive`), so nothing before a handler applies the class and
//! the handlers' own judgement is the whole of it.
//!
//! The invariant every operation that TAKES one of those identifiers has to satisfy, for a
//! value inside the modelled `@length(2..64)`:
//!
//! * a value whose every character the class lists, and that does not begin with the
//!   reserved prefix, is admitted and read back unchanged through the operation that reads
//!   the resource it was stored on;
//! * any other value is refused with the modelled `BadRequestException` (HTTP 400) naming
//!   the input member it was supplied under, and nothing is created for it.
//!
//! The generated values vary along everything that invariant divides on: which characters
//! the value is made of (listed and excluded ones mixed in one value), how many there are,
//! WHERE an excluded character sits, whether the value enters the reserved namespace and in
//! which casing of the prefix. The expected verdict of each case is computed here from the
//! class as the documentation writes it — never from the crate under test — so a case
//! cannot drift with the implementation, and the closing assertion requires the generated
//! set to span all three verdicts so a degenerate draw cannot pass this as a property.
//!
//! Every case drives the real wire path (`MultiServiceRouter::dispatch` over a restJson1
//! request signed for the `chime` signing name), so what is asserted is what an AWS SDK
//! client would see.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_chimesdkmeetings_chimemeetingssdkservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// A SigV4 `Authorization` header whose credential scope names the `chime` signing name
/// this service publishes (`OPERATIONS.md`, `## Wire protocol`); the scope is how the
/// router picks the claiming service.
const SIGNED_FOR_CHIME: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDTESTCHIME/20260101/us-east-1/chime/aws4_request, \
     SignedHeaders=host;x-amz-date, Signature=0000";

/// The character class the model documents on both identifiers, copied verbatim from the
/// member documentation quoted in this module's header.
const DOCUMENTED_PATTERN: &str = r##"[-_&@+=,(){}\[\]\/«».:|'"#a-zA-Z0-9À-ÿ\s]*"##;

/// The prefix the same paragraph reserves, as the documentation writes it.
const RESERVED_PREFIX: &str = "aws:";

/// Characters the documented class LISTS, one of each group it names: the punctuation it
/// writes literally (its escapes `\[`, `\]` and `\/` standing for the brackets and the
/// slash), the two guillemets, ASCII letters and digits, both ends of the `À-ÿ` range and a
/// code point inside it, and `\s` whitespace.
const ADMITTED_CHARACTERS: &[char] = &[
    '-', '_', '&', '@', '+', '=', ',', '(', ')', '{', '}', '[', ']', '/', '«', '»', '.', ':', '|',
    '\'', '"', '#', 'a', 'Z', '7', 'À', 'ÿ', 'é', ' ', '\t',
];

/// Characters the documented class does NOT list: ASCII punctuation absent from it, and the
/// code points immediately outside and far beyond the `À-ÿ` range it names.
const EXCLUDED_CHARACTERS: &[char] = &[
    '$', ';', '*', '\\', '%', '?', '<', '>', '!', '~', '^', '`', '¿', 'Ā', '€', '温',
];

/// The casings a generated value may enter the reserved namespace in — the documentation
/// states the prefix is matched "Case insensitive.", so the spelling must not matter.
const RESERVED_SPELLINGS: &[&str] = &["aws:", "AWS:", "Aws:", "aWs:"];

/// The seed the cases below are drawn with — the 32 bytes the generator's ChaCha algorithm
/// takes. FIXED, so the suite runs the same cases on every machine, and named in every
/// assertion so a failure says which draw produced it.
const GENERATOR_SEED: &str = "chime-external-identifier-class!";

/// How many generated identifiers the property runs over. Bounded: each case is a handful
/// of in-process requests, so the suite stays fast.
const GENERATED_CASES: usize = 48;

/// The input member of `CreateMeeting`/`CreateMeetingWithAttendees` the rules are
/// documented on.
const EXTERNAL_MEETING_ID: &str = "ExternalMeetingId";

/// The input member of `CreateAttendee` the same rules are documented on.
const EXTERNAL_USER_ID: &str = "ExternalUserId";

/// One response, reduced to what a client branches on.
#[derive(Debug)]
struct Reply {
    status: u16,
    error_code: Option<String>,
    body: Value,
}

impl Reply {
    fn text(&self, name: &str) -> Option<&str> {
        self.body.get(name).and_then(Value::as_str)
    }

    fn list(&self, name: &str) -> Vec<Value> {
        self.body
            .get(name)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    }
}

/// The emulator under test: ONE shared engine with this service mounted on it, reached the
/// way the production router reaches it.
struct Emulator {
    router: MultiServiceRouter,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(engine));
        Self { router }
    }

    async fn call(&self, method: &str, path: &str, body: Option<&Value>) -> Reply {
        let payload = body.map_or_else(Vec::new, |value| {
            serde_json::to_vec(value).expect("a request body serializes")
        });
        let request = http::Request::builder()
            .method(method)
            .uri(format!("https://meetings-chime.us-east-1.amazonaws.com{path}"))
            .header("authorization", SIGNED_FOR_CHIME)
            .header("content-type", "application/json")
            .body(bytes::Bytes::from(payload))
            .expect("a well-formed request");

        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let header_code = response
            .headers()
            .get("x-amzn-errortype")
            .and_then(|value| value.to_str().ok())
            .map(str::to_string);
        let bytes = response.into_body();
        let body = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap_or(Value::Null)
        };
        // restJson1 carries the wire error code in `x-amzn-errortype`; fall back to the
        // body's `__type` so a missing header never reads as "no error code".
        let error_code = header_code.or_else(|| {
            body.get("__type")
                .and_then(Value::as_str)
                .map(|wire| wire.rsplit('#').next().unwrap_or(wire).to_string())
        });
        Reply {
            status,
            error_code,
            body,
        }
    }

    async fn create_meeting(&self, token: &str, external_meeting_id: &str) -> Reply {
        self.call(
            "POST",
            "/meetings",
            Some(&json!({
                "ClientRequestToken": token,
                "MediaRegion": "us-east-1",
                "ExternalMeetingId": external_meeting_id,
            })),
        )
        .await
    }

    async fn create_meeting_with_attendees(
        &self,
        token: &str,
        external_meeting_id: &str,
        external_user_ids: &[&str],
    ) -> Reply {
        let items: Vec<Value> = external_user_ids
            .iter()
            .map(|user| json!({ "ExternalUserId": user }))
            .collect();
        self.call(
            "POST",
            "/meetings?operation=create-attendees",
            Some(&json!({
                "ClientRequestToken": token,
                "MediaRegion": "us-east-1",
                "ExternalMeetingId": external_meeting_id,
                "Attendees": items,
            })),
        )
        .await
    }

    async fn create_attendee(&self, meeting_id: &str, external_user_id: &str) -> Reply {
        self.call(
            "POST",
            &format!("/meetings/{meeting_id}/attendees"),
            Some(&json!({ "ExternalUserId": external_user_id })),
        )
        .await
    }

    async fn get_meeting(&self, meeting_id: &str) -> Reply {
        self.call("GET", &format!("/meetings/{meeting_id}"), None)
            .await
    }

    async fn get_attendee(&self, meeting_id: &str, attendee_id: &str) -> Reply {
        self.call(
            "GET",
            &format!("/meetings/{meeting_id}/attendees/{attendee_id}"),
            None,
        )
        .await
    }

    async fn list_attendees(&self, meeting_id: &str) -> Vec<Value> {
        let reply = self
            .call("GET", &format!("/meetings/{meeting_id}/attendees"), None)
            .await;
        assert_eq!(
            reply.status, 200,
            "ListAttendees({meeting_id}): expected 200, got {} with {:?}",
            reply.status, reply.body
        );
        reply.list("Attendees")
    }

    /// Create a meeting with an identifier made only of listed characters and answer its
    /// minted `MeetingId`.
    async fn control_meeting(&self, token: &str) -> String {
        let reply = self.create_meeting(token, &format!("ext-{token}")).await;
        assert_eq!(
            reply.status, 200,
            "CreateMeeting {token:?}: expected the control meeting admitted, got {} with {:?}",
            reply.status, reply.body
        );
        reply.body["Meeting"]["MeetingId"]
            .as_str()
            .unwrap_or_else(|| panic!("CreateMeeting {token:?} returned no MeetingId"))
            .to_string()
    }
}

/// How a request carrying a character the documented class excludes in `member` is refused,
/// as this service words it: fixed text apart from the input member it names and the
/// documented class it quotes. The VALUE is not in it — both members are `@sensitive`.
fn pattern_message(member: &str) -> String {
    format!("Validation error for {member}, value must match the pattern '{DOCUMENTED_PATTERN}'.")
}

/// How a request whose value enters the reserved namespace under `member` is refused: fixed
/// text apart from the member, and the prefix as the documentation writes it rather than as
/// the request spelled it.
fn reserved_prefix_message(member: &str) -> String {
    format!("Validation error for {member}, prefix '{RESERVED_PREFIX}' is reserved.")
}

/// What the documented paragraph says about `value`: `None` when every character of it is
/// one the class lists and it does not enter the reserved namespace, or the refusal
/// sentence the request earns under `member`.
///
/// Written out from the documentation, not read from the crate under test. The two
/// sentences are weighed in the order the documentation states them — the class first, the
/// reserved prefix second — so a value that breaks both is reported as the class breach it
/// also is.
fn expected_refusal(member: &str, value: &str) -> Option<String> {
    if !value.chars().all(is_listed_character) {
        return Some(pattern_message(member));
    }
    if value
        .get(..RESERVED_PREFIX.len())
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(RESERVED_PREFIX))
    {
        return Some(reserved_prefix_message(member));
    }
    None
}

/// Whether the documented class lists `candidate`: its literal punctuation, the two
/// guillemets, ASCII letters and digits, the `À-ÿ` range, and `\s`, whose Unicode
/// definition is [`char::is_whitespace`]. The class is CLOSED — a character it does not
/// list is not listed.
fn is_listed_character(candidate: char) -> bool {
    matches!(candidate,
        '-' | '_' | '&' | '@' | '+' | '=' | ',' | '(' | ')' | '{' | '}' | '[' | ']' | '/'
            | '«' | '»' | '.' | ':' | '|' | '\'' | '"' | '#'
            | 'a'..='z'
            | 'A'..='Z'
            | '0'..='9'
            | 'À'..='ÿ'
    ) || candidate.is_whitespace()
}

/// Identifiers drawn from [`ADMITTED_CHARACTERS`] and [`EXCLUDED_CHARACTERS`]: two to
/// sixteen characters, each three times more likely to be a listed one than an excluded
/// one — so a value may carry none, one or several excluded characters, anywhere in it —
/// optionally prefixed with one spelling of the reserved prefix. Every value stays inside
/// the modelled `@length(2..64)`, so what decides a case is the paragraph and not the
/// length.
fn identifier_strategy() -> impl proptest::strategy::Strategy<Value = String> {
    use proptest::strategy::Strategy;

    let character = proptest::prop_oneof![
        3 => proptest::sample::select(ADMITTED_CHARACTERS),
        1 => proptest::sample::select(EXCLUDED_CHARACTERS),
    ];
    let body = proptest::collection::vec(character, 2..=16)
        .prop_map(|characters| characters.into_iter().collect::<String>());
    let prefix = proptest::option::of(proptest::sample::select(RESERVED_SPELLINGS));
    (body, prefix).prop_map(|(body, prefix)| match prefix {
        None => body,
        Some(prefix) => format!("{prefix}{body}"),
    })
}

/// [`GENERATED_CASES`] identifiers from [`identifier_strategy`], drawn with
/// [`GENERATOR_SEED`]. Nothing is written to disk: failure persistence is off and the
/// generated cases are values.
fn generated_identifiers() -> Vec<String> {
    use proptest::strategy::{Strategy, ValueTree};
    use proptest::test_runner::{Config, RngAlgorithm, TestRng, TestRunner};

    assert_eq!(
        GENERATOR_SEED.len(),
        32,
        "the generator's seed is 32 bytes, got {}",
        GENERATOR_SEED.len()
    );
    let mut runner = TestRunner::new_with_rng(
        Config {
            cases: GENERATED_CASES as u32,
            failure_persistence: None,
            ..Config::default()
        },
        TestRng::from_seed(RngAlgorithm::ChaCha, GENERATOR_SEED.as_bytes()),
    );
    let strategy = identifier_strategy();
    (0..GENERATED_CASES)
        .map(|case| {
            strategy
                .new_tree(&mut runner)
                .unwrap_or_else(|error| {
                    panic!("seed {GENERATOR_SEED:?}: case {case} could not be generated: {error}")
                })
                .current()
        })
        .collect()
}

/// How many of each verdict the generated set produced, so a draw that landed in one class
/// alone cannot pass this as a property.
#[derive(Debug, Default)]
struct Verdicts {
    admitted: usize,
    outside_the_class: usize,
    reserved: usize,
}

#[tokio::test]
async fn a_generated_external_meeting_id_is_admitted_exactly_when_the_documented_class_lists_it() {
    let mut verdicts = Verdicts::default();

    for (case, value) in generated_identifiers().into_iter().enumerate() {
        // A fresh store per case, so what each generated value is answered with cannot
        // depend on an earlier value's meeting.
        let emulator = Emulator::new();
        let token = format!("tok-meeting-{case}");
        let expected = expected_refusal(EXTERNAL_MEETING_ID, &value);
        let reply = emulator.create_meeting(&token, &value).await;

        match expected.as_deref() {
            Some(message) => {
                assert_eq!(
                    (
                        reply.status,
                        reply.error_code.as_deref(),
                        reply.text("Message")
                    ),
                    (400, Some("BadRequestException"), Some(message)),
                    "seed {GENERATOR_SEED:?} case {case} (CreateMeeting {value:?}): expected the \
                     modelled 400 naming the member, got {} {:?} with {:?}",
                    reply.status,
                    reply.error_code,
                    reply.body
                );
                assert!(
                    reply.body.get("Meeting").is_none(),
                    "seed {GENERATOR_SEED:?} case {case} ({value:?}): a refused create must mint \
                     no meeting, got {:?}",
                    reply.body
                );
                // The refused create left no idempotency record either: the same token
                // still mints a meeting once the identifier is corrected.
                let corrected = emulator
                    .create_meeting(&token, &format!("ext-corrected-{case}"))
                    .await;
                assert_eq!(
                    (corrected.status, corrected.error_code.as_deref()),
                    (200, None),
                    "seed {GENERATOR_SEED:?} case {case} ({value:?}): expected the corrected \
                     create served, got {} {:?} with {:?}",
                    corrected.status,
                    corrected.error_code,
                    corrected.body
                );
                if message == pattern_message(EXTERNAL_MEETING_ID) {
                    verdicts.outside_the_class += 1;
                } else {
                    verdicts.reserved += 1;
                }
            }
            None => {
                assert_eq!(
                    (reply.status, reply.error_code.as_deref()),
                    (200, None),
                    "seed {GENERATOR_SEED:?} case {case} (CreateMeeting {value:?}): expected it \
                     admitted, got {} {:?} with {:?}",
                    reply.status,
                    reply.error_code,
                    reply.body
                );
                let meeting_id = reply.body["Meeting"]["MeetingId"]
                    .as_str()
                    .unwrap_or_else(|| {
                        panic!("case {case} ({value:?}): no MeetingId in {:?}", reply.body)
                    })
                    .to_string();
                let read = emulator.get_meeting(&meeting_id).await;
                assert_eq!(
                    read.body["Meeting"]["ExternalMeetingId"].as_str(),
                    Some(value.as_str()),
                    "seed {GENERATOR_SEED:?} case {case} ({value:?}): expected GetMeeting to read \
                     the stored identifier back unchanged, got {:?}",
                    read.body
                );
                verdicts.admitted += 1;
            }
        }
    }

    assert!(
        verdicts.admitted > 0 && verdicts.outside_the_class > 0 && verdicts.reserved > 0,
        "seed {GENERATOR_SEED:?}: expected the {GENERATED_CASES} generated identifiers to span \
         all three verdicts, got {verdicts:?}"
    );
}

#[tokio::test]
async fn a_generated_external_meeting_id_decides_create_meeting_with_attendees_the_same_way() {
    for (case, value) in generated_identifiers().into_iter().enumerate() {
        let emulator = Emulator::new();
        let expected = expected_refusal(EXTERNAL_MEETING_ID, &value);
        let reply = emulator
            .create_meeting_with_attendees(&format!("tok-cwa-{case}"), &value, &["user-admitted"])
            .await;

        match expected.as_deref() {
            Some(message) => {
                assert_eq!(
                    (
                        reply.status,
                        reply.error_code.as_deref(),
                        reply.text("Message")
                    ),
                    (400, Some("BadRequestException"), Some(message)),
                    "seed {GENERATOR_SEED:?} case {case} (CreateMeetingWithAttendees {value:?}): \
                     expected the modelled 400 naming the member, got {} {:?} with {:?}",
                    reply.status,
                    reply.error_code,
                    reply.body
                );
                assert!(
                    reply.body.get("Meeting").is_none() && reply.list("Attendees").is_empty(),
                    "seed {GENERATOR_SEED:?} case {case} ({value:?}): a refused create must mint \
                     neither meeting nor attendee, got {:?}",
                    reply.body
                );
            }
            None => {
                assert_eq!(
                    (reply.status, reply.error_code.as_deref()),
                    (200, None),
                    "seed {GENERATOR_SEED:?} case {case} (CreateMeetingWithAttendees {value:?}): \
                     expected it admitted, got {} {:?} with {:?}",
                    reply.status,
                    reply.error_code,
                    reply.body
                );
                let meeting_id = reply.body["Meeting"]["MeetingId"]
                    .as_str()
                    .unwrap_or_else(|| {
                        panic!("case {case} ({value:?}): no MeetingId in {:?}", reply.body)
                    })
                    .to_string();
                let read = emulator.get_meeting(&meeting_id).await;
                assert_eq!(
                    read.body["Meeting"]["ExternalMeetingId"].as_str(),
                    Some(value.as_str()),
                    "seed {GENERATOR_SEED:?} case {case} ({value:?}): expected GetMeeting to read \
                     the stored identifier back unchanged, got {:?}",
                    read.body
                );
                assert_eq!(
                    emulator.list_attendees(&meeting_id).await.len(),
                    1,
                    "seed {GENERATOR_SEED:?} case {case} ({value:?}): expected the admitted \
                     attendee of an admitted meeting stored"
                );
            }
        }
    }
}

#[tokio::test]
async fn a_generated_external_user_id_is_admitted_exactly_when_the_documented_class_lists_it() {
    for (case, value) in generated_identifiers().into_iter().enumerate() {
        let emulator = Emulator::new();
        let meeting_id = emulator
            .control_meeting(&format!("tok-attendee-{case}"))
            .await;
        let expected = expected_refusal(EXTERNAL_USER_ID, &value);
        let reply = emulator.create_attendee(&meeting_id, &value).await;

        match expected.as_deref() {
            Some(message) => {
                assert_eq!(
                    (
                        reply.status,
                        reply.error_code.as_deref(),
                        reply.text("Message")
                    ),
                    (400, Some("BadRequestException"), Some(message)),
                    "seed {GENERATOR_SEED:?} case {case} (CreateAttendee {value:?}): expected the \
                     modelled 400 naming the member, got {} {:?} with {:?}",
                    reply.status,
                    reply.error_code,
                    reply.body
                );
                assert!(
                    emulator.list_attendees(&meeting_id).await.is_empty(),
                    "seed {GENERATOR_SEED:?} case {case} ({value:?}): a refused create must mint \
                     no attendee"
                );
            }
            None => {
                assert_eq!(
                    (reply.status, reply.error_code.as_deref()),
                    (200, None),
                    "seed {GENERATOR_SEED:?} case {case} (CreateAttendee {value:?}): expected it \
                     admitted, got {} {:?} with {:?}",
                    reply.status,
                    reply.error_code,
                    reply.body
                );
                let attendee_id = reply.body["Attendee"]["AttendeeId"]
                    .as_str()
                    .unwrap_or_else(|| {
                        panic!("case {case} ({value:?}): no AttendeeId in {:?}", reply.body)
                    })
                    .to_string();
                let read = emulator.get_attendee(&meeting_id, &attendee_id).await;
                assert_eq!(
                    read.body["Attendee"]["ExternalUserId"].as_str(),
                    Some(value.as_str()),
                    "seed {GENERATOR_SEED:?} case {case} ({value:?}): expected GetAttendee to read \
                     the stored identifier back unchanged, got {:?}",
                    read.body
                );
            }
        }
    }
}
