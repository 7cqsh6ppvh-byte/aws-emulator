// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP coverage of the expression a constraint refusal of this service QUOTES
//! for a `@pattern`-constrained member.
//!
//! Every case drives the real wire path — `MultiServiceRouter::dispatch` over a restJson1
//! request signed for the `chime` signing name — so what is asserted is the body an AWS SDK
//! client parses, not an internal return value. Each refusal here is decided BEFORE any
//! handler runs, by the framework's own deserialize-then-validate walk, which is the layer
//! whose wording this suite pins.
//!
//! The rule under test: a constraint-violation message quotes a `@pattern` as the
//! expression the member's value has to satisfy — the model's expression WITHOUT the
//! whole-value `^` / `$` pair written around it — while the envelope, the clause count, the
//! member path, the echoed value and every other constraint class keep the framework's own
//! wording. Smithy's `@pattern` is an unanchored find, so that pair is how a model demands
//! a whole-string match rather than part of the character grammar a caller must satisfy: a
//! client that lifts the expression out of the message and re-validates locally has to get
//! the one the service advertises.
//!
//! The one other rendering of the same dialect is pinned here too, because this service
//! states it as well: a clause about a COLLECTION that broke its `@length` states no value,
//! since a list and a map have no scalar rendering to quote
//! (`a_collection_length_refusal_states_no_value`).
//!
//! The table spans the class the rule generalises over rather than the one id the issue
//! recorded: which operation refuses (a reader, a lister, a writer, a tagger and an
//! untagger), where the offending member sits (a URI label, a body member, a member nested
//! inside a list of structures, an element of a list of strings), whether the member is
//! `@sensitive` (so the clause states no value at all), how many clauses one refusal
//! carries, and the FORM of the declared expression — a pair around the whole expression,
//! and one anchored at the open only (`^arn:`), which is a different expression and is
//! quoted as the model writes it. Two rows carry no `@pattern` violation at all, and one
//! carries a `@pattern` violation beside another class, so what this service rewords and
//! what it leaves to the framework are both pinned.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_chimesdkmeetings_chimemeetingssdkservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// A SigV4 `Authorization` header whose credential scope names the `chime` signing name
/// this service publishes (`OPERATIONS.md`, `## Wire protocol`). The scope is how the
/// router picks the claiming service; the signature itself is never checked here, since the
/// harness turns request authentication off.
const SIGNED_FOR_CHIME: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDTESTCHIME/20260101/us-east-1/chime/aws4_request, \
     SignedHeaders=host;x-amz-date, Signature=0000";

// The declared expressions, each written twice: as the MODEL declares it, and as a refusal
// states it. The pair is what this service drops, so the two spellings of one expression
// are pinned against each other in `the_declared_and_published_spellings_are_one_expression`
// below rather than one being computed from the other here.

/// `GuidString`'s `@pattern` as the model declares it — the shape every `MeetingId` and
/// `AttendeeId` of this service targets
/// (`smithy_query(query="shape",shape="GuidString",
/// model_path="services/service-com-amazonaws-chimesdkmeetings-chimemeetingssdkservice/smithy-model/com-amazonaws-chimesdkmeetings-chimemeetingssdkservice.json")`).
const GUID_DECLARED: &str = r"^[a-fA-F0-9]{8}(?:-[a-fA-F0-9]{4}){3}-[a-fA-F0-9]{12}$";

/// `GuidString`'s expression as a refusal states it.
const GUID_PUBLISHED: &str = r"[a-fA-F0-9]{8}(?:-[a-fA-F0-9]{4}){3}-[a-fA-F0-9]{12}";

/// `ClientRequestToken`'s `@pattern` as declared (`smithy_query(query="shape",
/// shape="ClientRequestToken")`). The shape is also `@sensitive`, which is why the clause
/// that quotes this expression quotes no value.
const CLIENT_REQUEST_TOKEN_DECLARED: &str = r"^[-_a-zA-Z0-9]*$";

/// `ClientRequestToken`'s expression as a refusal states it.
const CLIENT_REQUEST_TOKEN_PUBLISHED: &str = r"[-_a-zA-Z0-9]*";

/// `TagKey`'s `@pattern` as declared (`smithy_query(query="shape",shape="TagKey")`).
const TAG_KEY_DECLARED: &str = r"^[a-zA-Z+-=._:/]+$";

/// `TagKey`'s expression as a refusal states it.
const TAG_KEY_PUBLISHED: &str = r"[a-zA-Z+-=._:/]+";

/// `TagValue`'s `@pattern` as declared (`smithy_query(query="shape",shape="TagValue")`).
const TAG_VALUE_DECLARED: &str = r"^[\s\w+-=\.:/@]*$";

/// `TagValue`'s expression as a refusal states it.
const TAG_VALUE_PUBLISHED: &str = r"[\s\w+-=\.:/@]*";

/// `AmazonResourceName`'s `@pattern` as declared — the shape every generic tagging call's
/// `ResourceARN` targets (`smithy_query(query="shape",shape="AmazonResourceName")`). It is
/// anchored at the OPEN only, so it is a different expression from one the pair wraps and a
/// refusal quotes it exactly as the model writes it.
const RESOURCE_ARN_DECLARED: &str = "^arn:";

/// A syntactically well-formed `ResourceARN` for the rows whose offending member is a TAG:
/// the ARN itself has to pass its own `@pattern` for the tag clause to be the only one.
/// It addresses nothing, which no row here depends on — every refusal in this suite is
/// decided before a handler resolves anything.
const WELL_FORMED_ARN: &str = "arn:aws:chime:us-east-1:000000000000:meeting/0c1d2e3f-4a5b-4c6d-8e9f-0a1b2c3d4e5f";

/// A well-formed `GuidString` for the rows whose offending member is the OTHER id of the
/// same request (the pattern's whole character class is spanned by
/// `tests/all/not_found_message.rs`; here one well-formed value suffices).
const WELL_FORMED_GUID: &str = "0c1d2e3f-4a5b-4c6d-8e9f-0a1b2c3d4e5f";

/// The wire error code AWS answers a constraint refusal with on a JSON protocol, which is
/// also the one the framework's own pre-dispatch renderer picks: a restated clause changes
/// the MESSAGE and nothing a client branches on.
const CONSTRAINT_REFUSAL_CODE: &str = "ValidationException";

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

    /// Dispatch one request and return its status, its wire error code and its message.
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
        let body: Value = if bytes.is_empty() {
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
        // The framework's pre-handler refusal carries its sentence in `message`; a
        // handler's own refusal of this service carries it in `Message`. Either is read, so
        // a row cannot pass by answering in the wrong envelope.
        let message = ["message", "Message"]
            .iter()
            .find_map(|member| body.get(*member).and_then(Value::as_str))
            .map(str::to_string);
        Reply {
            status,
            error_code,
            message,
        }
    }
}

/// One response, reduced to what a client branches on.
#[derive(Debug)]
struct Reply {
    status: u16,
    error_code: Option<String>,
    message: Option<String>,
}

/// The clause a refusal states for a member whose submitted value it quotes.
fn clause(value: &str, member: &str, requirement: &str) -> String {
    format!("Value '{value}' at '{member}' failed to satisfy constraint: {requirement}")
}

/// The clause a refusal states for a `@sensitive` member, whose value it never echoes.
fn valueless_clause(member: &str, requirement: &str) -> String {
    format!("Value at '{member}' failed to satisfy constraint: {requirement}")
}

/// The requirement half of a clause about a `@pattern`, quoting the expression the service
/// publishes.
fn pattern_requirement(published: &str) -> String {
    format!("Member must satisfy regular expression pattern: {published}")
}

/// The envelope the clauses of one refusal are joined into: the count, then the clauses.
fn envelope(clauses: &[String]) -> String {
    if clauses.len() == 1 {
        format!("1 validation error detected: {}", clauses[0])
    } else {
        format!(
            "{} validation errors detected: {}",
            clauses.len(),
            clauses.join("; ")
        )
    }
}

/// One wire call and what its refusal must say.
struct Case {
    /// What this row is about, named in every assertion.
    name: &'static str,
    method: &'static str,
    path: String,
    body: Option<Value>,
    /// Every clause the refusal must carry, each in full.
    clauses: Vec<String>,
    /// Text the message must NOT carry — the declared spelling of an expression it quotes.
    withheld: Vec<&'static str>,
}

/// Drive one case and assert its refusal.
async fn assert_refused(emulator: &Emulator, case: &Case) {
    let reply = emulator
        .call(case.method, &case.path, case.body.as_ref())
        .await;
    let name = case.name;
    assert_eq!(
        reply.status, 400,
        "case {name:?}: expected HTTP 400, got {} with {:?}",
        reply.status, reply.message
    );
    // The restated refusal carries a code as well as a sentence, and the code is what a
    // client branches on: it must stay the one AWS answers a constraint refusal on a JSON
    // protocol with, which is also the one the framework's own pre-dispatch renderer picks.
    assert_eq!(
        reply.error_code.as_deref(),
        Some(CONSTRAINT_REFUSAL_CODE),
        "case {name:?}: expected the wire error code {CONSTRAINT_REFUSAL_CODE:?}, got {:?} with \
         {:?}",
        reply.error_code,
        reply.message
    );
    let message = reply.message.clone().unwrap_or_else(|| {
        panic!("case {name:?}: the refusal carried no message, code {:?}", reply.error_code)
    });
    let expected = envelope(&case.clauses);
    if case.clauses.len() == 1 {
        assert_eq!(
            message, expected,
            "case {name:?}: expected {expected:?}, got {message:?}"
        );
    } else {
        // Several clauses: the ORDER they are joined in is the framework's walk order, which
        // this service does not choose, so the count prefix and every clause are asserted
        // rather than one spelling of their order.
        let prefix = format!("{} validation errors detected: ", case.clauses.len());
        assert!(
            message.starts_with(&prefix),
            "case {name:?}: expected the envelope {prefix:?}, got {message:?}"
        );
        for clause in &case.clauses {
            assert!(
                message.contains(clause),
                "case {name:?}: expected the clause {clause:?}, got {message:?}"
            );
        }
    }
    for withheld in &case.withheld {
        assert!(
            !message.contains(withheld),
            "case {name:?}: expected the message to quote no {withheld:?}, got {message:?}"
        );
    }
}

/// The two spellings of each expression above describe ONE expression: the declared one is
/// the published one with the whole-value pair written around it — except the expression
/// anchored at the open only, which is published exactly as declared.
///
/// Bookkeeping of this file's own table rather than a check of the service: it pins the two
/// constants of each pair against each other, so a row cannot quietly be written with a
/// published spelling that is not the declared one re-spelled. What the SERVICE renders is
/// asserted by the behavioural rows below, which compare the published spelling against the
/// clause the real walk builds from the model's own `@pattern`.
#[test]
fn the_declared_and_published_spellings_are_one_expression() {
    let wrapped: &[(&str, &str, &str)] = &[
        ("GuidString", GUID_DECLARED, GUID_PUBLISHED),
        (
            "ClientRequestToken",
            CLIENT_REQUEST_TOKEN_DECLARED,
            CLIENT_REQUEST_TOKEN_PUBLISHED,
        ),
        ("TagKey", TAG_KEY_DECLARED, TAG_KEY_PUBLISHED),
        ("TagValue", TAG_VALUE_DECLARED, TAG_VALUE_PUBLISHED),
    ];
    for (shape, declared, published) in wrapped {
        assert_eq!(
            *declared,
            format!("^{published}$"),
            "case {shape:?}: the declared expression must be the published one inside the \
             whole-value pair, got {declared:?} and {published:?}"
        );
    }
    assert!(
        RESOURCE_ARN_DECLARED.starts_with('^') && !RESOURCE_ARN_DECLARED.ends_with('$'),
        "case \"AmazonResourceName\": the row exists to cover an expression anchored at the \
         open only, got {RESOURCE_ARN_DECLARED:?}"
    );
}

/// RULE: a `@pattern` refusal quotes the expression the service publishes — the declared
/// one without the whole-value pair — whichever operation refused, wherever the member
/// sits, and whether or not the member's value is echoed beside it.
#[tokio::test]
async fn a_pattern_refusal_quotes_the_published_expression() {
    let emulator = Emulator::new();
    let guid_requirement = pattern_requirement(GUID_PUBLISHED);
    let cases = vec![
        Case {
            name: "GetAttendee: the attendee id in the URI is no GUID",
            method: "GET",
            path: format!("/meetings/{WELL_FORMED_GUID}/attendees/not-a-guid-attendee"),
            body: None,
            clauses: vec![clause(
                "not-a-guid-attendee",
                "attendeeId",
                &guid_requirement,
            )],
            withheld: vec![GUID_DECLARED],
        },
        Case {
            name: "GetMeeting: the meeting id in the URI is no GUID",
            method: "GET",
            path: "/meetings/not-a-guid-meeting".to_string(),
            body: None,
            clauses: vec![clause("not-a-guid-meeting", "meetingId", &guid_requirement)],
            withheld: vec![GUID_DECLARED],
        },
        Case {
            name: "StopMeetingTranscription: the meeting id in the URI is no GUID",
            method: "POST",
            path: "/meetings/0c1d2e3f-4a5b/transcription?operation=stop".to_string(),
            body: None,
            clauses: vec![clause("0c1d2e3f-4a5b", "meetingId", &guid_requirement)],
            withheld: vec![GUID_DECLARED],
        },
        Case {
            name: "ListAttendees: the meeting id in the URI is no GUID",
            method: "GET",
            path: "/meetings/MEETING-ONE/attendees".to_string(),
            body: None,
            clauses: vec![clause("MEETING-ONE", "meetingId", &guid_requirement)],
            withheld: vec![GUID_DECLARED],
        },
        Case {
            name: "DeleteAttendee: both ids of one request are no GUID",
            method: "DELETE",
            path: "/meetings/meeting-x/attendees/attendee-y".to_string(),
            body: None,
            clauses: vec![
                clause("meeting-x", "meetingId", &guid_requirement),
                clause("attendee-y", "attendeeId", &guid_requirement),
            ],
            withheld: vec![GUID_DECLARED],
        },
        Case {
            name: "CreateMeeting: a sensitive body member outside its pattern",
            method: "POST",
            path: "/meetings".to_string(),
            body: Some(json!({
                "ClientRequestToken": "token with spaces",
                "MediaRegion": "us-east-1",
                "ExternalMeetingId": "published-pattern-suite",
            })),
            clauses: vec![valueless_clause(
                "clientRequestToken",
                &pattern_requirement(CLIENT_REQUEST_TOKEN_PUBLISHED),
            )],
            withheld: vec![CLIENT_REQUEST_TOKEN_DECLARED, "token with spaces"],
        },
        Case {
            name: "TagResource: a tag key nested in a list of structures",
            method: "POST",
            path: "/tags?operation=tag-resource".to_string(),
            body: Some(json!({
                "ResourceARN": WELL_FORMED_ARN,
                "Tags": [{ "Key": "bad key!", "Value": "fine" }],
            })),
            clauses: vec![clause(
                "bad key!",
                "tags.1.member.key",
                &pattern_requirement(TAG_KEY_PUBLISHED),
            )],
            withheld: vec![TAG_KEY_DECLARED],
        },
        Case {
            name: "TagResource: a tag value nested in a list of structures",
            method: "POST",
            path: "/tags?operation=tag-resource".to_string(),
            body: Some(json!({
                "ResourceARN": WELL_FORMED_ARN,
                "Tags": [{ "Key": "fine", "Value": "bad value!" }],
            })),
            clauses: vec![clause(
                "bad value!",
                "tags.1.member.value",
                &pattern_requirement(TAG_VALUE_PUBLISHED),
            )],
            withheld: vec![TAG_VALUE_DECLARED],
        },
        Case {
            name: "UntagResource: an element of a list of strings",
            method: "POST",
            path: "/tags?operation=untag-resource".to_string(),
            body: Some(json!({
                "ResourceARN": WELL_FORMED_ARN,
                "TagKeys": ["fine", "bad key!"],
            })),
            clauses: vec![clause(
                "bad key!",
                "tagKeys.2.member",
                &pattern_requirement(TAG_KEY_PUBLISHED),
            )],
            withheld: vec![TAG_KEY_DECLARED],
        },
        Case {
            name: "TagResource: an expression anchored at the open only",
            method: "POST",
            path: "/tags?operation=tag-resource".to_string(),
            body: Some(json!({
                "ResourceARN": "not-an-arn",
                "Tags": [{ "Key": "fine", "Value": "fine" }],
            })),
            clauses: vec![clause(
                "not-an-arn",
                "resourceARN",
                &pattern_requirement(RESOURCE_ARN_DECLARED),
            )],
            withheld: vec![],
        },
    ];
    for case in &cases {
        assert_refused(&emulator, case).await;
    }
}

/// RULE (the second rendering of the same dialect): a clause about a COLLECTION that broke
/// its `@length` states NO value. A list and a map have no scalar rendering a service could
/// quote, so the clause names the member and the requirement and nothing else — never the
/// element count the validating walk summarises a collection with, which is no value any
/// caller sent.
///
/// The bound each row breaks is the one the model declares for that collection:
/// `TagList` and `TagKeyList` are both `@length 0..50`
/// (`smithy_query(query="shape",shape="TagList,TagKeyList",
/// model_path="services/service-com-amazonaws-chimesdkmeetings-chimemeetingssdkservice/smithy-model/com-amazonaws-chimesdkmeetings-chimemeetingssdkservice.json")`),
/// so the rows send one element past it, in the two forms a collection takes here: a list of
/// STRUCTURES and a list of STRINGS.
#[tokio::test]
async fn a_collection_length_refusal_states_no_value() {
    let emulator = Emulator::new();
    // The maximum each tagging collection declares, and the requirement a clause about it
    // states. One element past the maximum is what the rows send.
    let max_tags = 50;
    let requirement = format!("Member must have length less than or equal to {max_tags}");
    // Every element is itself well formed, so the collection's own length is the one thing
    // the request breaks. The elements need not differ: neither collection is
    // `@uniqueItems`, and the length is checked on the member before the walk descends.
    let tags: Vec<Value> = (0..=max_tags)
        .map(|_| json!({ "Key": "fine", "Value": "fine" }))
        .collect();
    let tag_keys: Vec<Value> = (0..=max_tags).map(|_| json!("fine")).collect();
    let cases = vec![
        Case {
            name: "TagResource: one tag past the list's declared maximum",
            method: "POST",
            path: "/tags?operation=tag-resource".to_string(),
            body: Some(json!({ "ResourceARN": WELL_FORMED_ARN, "Tags": tags })),
            clauses: vec![valueless_clause("tags", &requirement)],
            // The count summary the validating walk renders a collection with, which no
            // clause of this dialect states.
            withheld: vec!["items", "entries"],
        },
        Case {
            name: "UntagResource: one key past the list's declared maximum",
            method: "POST",
            path: "/tags?operation=untag-resource".to_string(),
            body: Some(json!({ "ResourceARN": WELL_FORMED_ARN, "TagKeys": tag_keys })),
            clauses: vec![valueless_clause("tagKeys", &requirement)],
            withheld: vec!["items", "entries"],
        },
    ];
    for case in &cases {
        assert_refused(&emulator, case).await;
    }
}

/// RULE (the other half): apart from those two renderings, a refusal is the framework's. A
/// refusal that breaks another constraint class keeps its own wording, and a refusal that
/// breaks one class BESIDE a `@pattern` keeps it for that clause.
#[tokio::test]
async fn every_other_constraint_class_keeps_its_own_wording() {
    let emulator = Emulator::new();
    let below_the_range = "Member must have value greater than or equal to 1";
    let above_the_range = "Member must have value less than or equal to 100";
    let cases = vec![
        Case {
            name: "ListAttendees: max-results below its range",
            method: "GET",
            path: format!("/meetings/{WELL_FORMED_GUID}/attendees?max-results=0"),
            body: None,
            clauses: vec![clause("0", "maxResults", below_the_range)],
            withheld: vec!["regular expression pattern"],
        },
        Case {
            name: "ListAttendees: max-results above its range",
            method: "GET",
            path: format!("/meetings/{WELL_FORMED_GUID}/attendees?max-results=101"),
            body: None,
            clauses: vec![clause("101", "maxResults", above_the_range)],
            withheld: vec!["regular expression pattern"],
        },
        Case {
            name: "ListAttendees: a pattern violation beside a range violation",
            method: "GET",
            path: "/meetings/not-a-guid/attendees?max-results=0".to_string(),
            body: None,
            clauses: vec![
                clause(
                    "not-a-guid",
                    "meetingId",
                    &pattern_requirement(GUID_PUBLISHED),
                ),
                clause("0", "maxResults", below_the_range),
            ],
            withheld: vec![GUID_DECLARED],
        },
    ];
    for case in &cases {
        assert_refused(&emulator, case).await;
    }
}
