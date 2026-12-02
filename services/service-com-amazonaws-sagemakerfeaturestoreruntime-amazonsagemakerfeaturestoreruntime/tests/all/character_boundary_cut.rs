// SPDX-License-Identifier: CC0-1.0

//! The ONE cut this service makes to a string it has to fit a byte bound.
//!
//! Two strings of this data plane are bounded in BYTES by the model: the text a failure is
//! worded with (every error message member targets `Message`, `len 0..2048`) and the record
//! identifier a `ListRecords` page token resumes at (a token targets
//! `ListRecordsNextToken`, `len 1..8192`, while an identifier is a `ValueAsString`,
//! `len 0..358400`). Both are cut the same way, and the rule asserted here is that one:
//! a string that does not fit a byte bound is answered as its longest prefix that is inside
//! the bound and ends where a character ends — never one byte more, and never a byte less
//! than the bound admits.
//!
//! One test drives that cut through the refusal `ListRecords` and the record writes word,
//! the other through the `NextToken` `ListRecords` mints, so both of the places this
//! service cuts a string are exercised end to end — through the real front door: the
//! multi-service router, the restJson1 protocol and the modelled constraint validation.

use std::sync::Arc;

use serde_json::{json, Value};
use service_common::feature_store_groups::{FeatureGroupDirectory, FeatureGroupRecord};
use smithy_server_runtime::{http, MultiServiceRouter};

use service_com_amazonaws_sagemakerfeaturestoreruntime_amazonsagemakerfeaturestoreruntime::EmulatedService;

/// The modelled maximum length of a message this service answers a failure with.
///
/// Source: `smithy_query(query="shape", shape="Message")` on this crate's `smithy-model/`
/// — `length {min: 0, max: 2048}`, the target of every error message member of this
/// service.
const MAX_MESSAGE_BYTES: usize = 2048;

/// The modelled maximum length of a `ListRecords` page token.
///
/// Source: `smithy_query(query="shape", shape="ListRecordsNextToken")` —
/// `length {min: 1, max: 8192}`, the target of that member on the request and on the
/// response alike.
const MAX_NEXT_TOKEN_LENGTH: usize = 8192;

/// The two feature names the feature groups of this suite are defined with.
const IDENTIFIER_FEATURE: &str = "record_id";
const EVENT_TIME_FEATURE: &str = "event_time";

/// The account id every ARN this emulator mints carries (`engine::EMULATOR_ACCOUNT_ID`).
const ACCOUNT: &str = "000000000000";

/// The Region a request is signed for unless a case names another.
const REGION: &str = "us-east-1";

/// A booted emulator holding this service only.
struct Emulator {
    engine: Arc<engine::InMemoryEngine>,
    router: MultiServiceRouter,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(Arc::clone(&engine)));
        Self { engine, router }
    }

    /// Create a feature group with an OnlineStore the way the SageMaker control plane's
    /// `CreateFeatureGroup` does: by registering its definition in the ONE shared directory
    /// this data plane resolves names against.
    fn create_feature_group(&self, name: &str) {
        self.engine
            .state::<FeatureGroupDirectory>()
            .lock()
            .register(FeatureGroupRecord {
                name: name.to_owned(),
                arn: format!("arn:aws:sagemaker:{REGION}:{ACCOUNT}:feature-group/{name}"),
                record_identifier_feature_name: IDENTIFIER_FEATURE.to_owned(),
                event_time_feature_name: EVENT_TIME_FEATURE.to_owned(),
                // No `FeatureDefinitions` are recorded for this group: the rules this
                // suite asserts hold whatever schema it declares, so a posted record is
                // held against the two feature names above alone.
                feature_definitions: Vec::new(),
                online_store_enabled: true,
                offline_store: None,
                default_ttl_seconds: None,
                creation_failed: false,
            });
    }

    /// Send one request, signed for `region` — the 3rd field of the SigV4 credential scope,
    /// which is the Region a resolved ARN carries.
    async fn send_in(
        &self,
        region: &str,
        method: &str,
        uri: &str,
        body: Option<Value>,
    ) -> (u16, Value) {
        let request = http::Request::builder()
            .method(method)
            .uri(uri)
            .header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 Credential=AKIDTESTONLY/20240101/{region}/sagemaker/\
                     aws4_request, SignedHeaders=host, Signature=0000"
                ),
            )
            .header("host", "featurestore-runtime.sagemaker.amazonaws.com")
            .header("content-type", "application/json")
            .body(
                body.map(|value| bytes::Bytes::from(value.to_string()))
                    .unwrap_or_default(),
            )
            .expect("build the request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let parsed = serde_json::from_slice::<Value>(response.body()).unwrap_or(Value::Null);
        (status, parsed)
    }

    async fn put_record(&self, group: &str, body: Value) -> (u16, Value) {
        self.send_in(REGION, "PUT", &format!("/FeatureGroup/{group}"), Some(body))
            .await
    }

    async fn list_records(&self, group: &str, body: Value) -> (u16, Value) {
        self.send_in(
            REGION,
            "POST",
            &format!("/FeatureGroup/{group}/ListRecords"),
            Some(body),
        )
        .await
    }
}

/// One `FeatureValue` with a scalar value.
fn feature(name: &str, value: &str) -> Value {
    json!({ "FeatureName": name, "ValueAsString": value })
}

/// The wire error code of an error response: restJson1 carries it as the body's `__type`.
fn error_code(body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .rsplit('#')
        .next()
        .unwrap_or_default()
        .to_owned()
}

/// The message an error response carries. This service's modelled errors declare a
/// `Message` member, which restJson1 serialises under that name; the framework's own
/// refusals use `message`, so both spellings are read.
fn message(body: &Value) -> String {
    body.get("message")
        .or_else(|| body.get("Message"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

/// A body as an assertion message can afford to quote it: these cases carry values of
/// thousands of characters.
fn brief(body: &Value) -> String {
    body.to_string().chars().take(200).collect()
}

/// How this service states a `FeatureGroupName` that resolved to nothing, unbounded: the
/// group named by the ARN it would carry in the caller's account and the signed Region.
fn no_such_feature_group(region: &str, name: &str) -> String {
    format!(
        "Resource Not Found: Amazon SageMaker can't find a FeatureGroup with name \
         [arn:aws:sagemaker:{region}:{ACCOUNT}:feature-group/{name}]."
    )
}

/// How this service states an event-time feature value that is no timestamp, unbounded.
fn unreadable_event_time(value: &str) -> String {
    format!(
        "EventTime: the event time feature '{EVENT_TIME_FEATURE}' must carry an ISO-8601 \
         timestamp or seconds since the epoch, not '{value}'"
    )
}

/// The longest prefix of `text` that is at most `bound` bytes and ends where a character
/// ends.
///
/// Stated here by walking the characters FORWARD and keeping each one that still fits, so
/// what the assertions compare against is arrived at independently of how the service
/// computes the same prefix.
fn cut_at(text: &str, bound: usize) -> &str {
    if text.len() <= bound {
        return text;
    }
    let mut end = 0;
    for (at, character) in text.char_indices() {
        if at + character.len_utf8() > bound {
            break;
        }
        end = at + character.len_utf8();
    }
    &text[..end]
}

/// One refusal case: the call to make, and the UNBOUNDED text of the failure it states.
struct Row {
    case: String,
    region: String,
    method: &'static str,
    uri: String,
    body: Option<Value>,
    status: u16,
    code: &'static str,
    expected: String,
}

/// The feature group every refusal row works against — except the rows that name one no
/// control plane created.
const GROUP: &str = "customers";

/// A `PutRecord` whose event time is `value`, which no row states an instant with: the
/// refusal quotes `value`, so a value longer than the message bound is what pushes the text
/// past the member carrying it.
fn put_record_row(case: String, value: &str) -> Row {
    Row {
        case,
        region: REGION.to_owned(),
        method: "PUT",
        uri: format!("/FeatureGroup/{GROUP}"),
        body: Some(json!({ "Record": [
            feature(IDENTIFIER_FEATURE, "R1"),
            feature(EVENT_TIME_FEATURE, value)
        ] })),
        status: 400,
        code: "ValidationError",
        expected: unreadable_event_time(value),
    }
}

#[tokio::test]
async fn a_refusal_past_the_message_bound_is_cut_at_the_last_character_boundary_inside_it() {
    // The rows differ along what the rule generalises over: the WIDTH in bytes of the
    // characters the cut lands among — one byte through the four a UTF-8 character can take
    // — and, by padding the quoted value with one more ASCII character at a time, the
    // OFFSET of the bound inside such a character, so the bound falls between two
    // characters in some rows and inside one in the others. One row drives the same cut
    // through `ListRecords`, whose refusal grows with the Region of the caller's own
    // credential scope rather than with a value in its body.
    //
    // (the character the quoted value is made of, and its width in bytes)
    let widths: [(char, usize); 4] = [('9', 1), ('é', 2), ('世', 3), ('𝄞', 4)];
    let mut rows: Vec<Row> = vec![Row {
        case: "ListRecords against an unresolvable group, signed for a Region past the bound"
            .to_owned(),
        region: "r".repeat(2_500),
        method: "POST",
        uri: "/FeatureGroup/ghost/ListRecords".to_owned(),
        body: Some(json!({})),
        status: 400,
        code: "ValidationError",
        expected: no_such_feature_group(&"r".repeat(2_500), "ghost"),
    }];
    for (character, width) in widths {
        for pad in 0..width {
            let value = format!(
                "{}{}",
                "x".repeat(pad),
                character.to_string().repeat(3_000 / width)
            );
            rows.push(put_record_row(
                format!(
                    "PutRecord quoting an event time of {width}-byte characters, {pad} \
                     ASCII characters ahead of them"
                ),
                &value,
            ));
        }
    }
    // The second wording of the same refusal, from the other write that reads a posted
    // event time: a partial update.
    let updated = "世".repeat(1_000);
    rows.push(Row {
        case: "UpdateRecord quoting an event time of 3-byte characters".to_owned(),
        region: REGION.to_owned(),
        method: "POST",
        uri: format!("/FeatureGroup/{GROUP}/Record"),
        body: Some(json!({
            "RecordIdentifierValueAsString": "R1",
            "Features": [feature(EVENT_TIME_FEATURE, &updated)]
        })),
        status: 400,
        code: "ValidationError",
        expected: unreadable_event_time(&updated),
    });

    let mut cuts_inside_a_character = 0;
    for row in rows {
        let case = row.case.as_str();
        assert!(
            row.expected.len() > MAX_MESSAGE_BYTES,
            "case {case:?}: the row must state a message longer than the \
             {MAX_MESSAGE_BYTES}-byte bound to be cut at all, but it is {} bytes",
            row.expected.len()
        );
        if !row.expected.is_char_boundary(MAX_MESSAGE_BYTES) {
            cuts_inside_a_character += 1;
        }

        let emulator = Emulator::new();
        emulator.create_feature_group(GROUP);
        let (status, body) = emulator
            .send_in(&row.region, row.method, &row.uri, row.body)
            .await;
        let code = error_code(&body);
        let stated = message(&body);
        assert_eq!(
            (status, code.as_str()),
            (row.status, row.code),
            "case {case:?}: expected HTTP {} {}, got {status} {code:?} with {}",
            row.status,
            row.code,
            brief(&body)
        );
        assert!(
            stated.len() <= MAX_MESSAGE_BYTES,
            "case {case:?}: expected a message of at most {MAX_MESSAGE_BYTES} bytes, got {} \
             bytes",
            stated.len()
        );
        let wanted = cut_at(&row.expected, MAX_MESSAGE_BYTES);
        assert!(
            stated == wanted,
            "case {case:?}: expected the refusal cut to {} bytes, ending {:?}, got {} bytes \
             ending {:?}",
            wanted.len(),
            wanted.chars().rev().take(12).collect::<String>(),
            stated.len(),
            stated.chars().rev().take(12).collect::<String>()
        );
    }
    assert!(
        cuts_inside_a_character >= 3,
        "the rows must include cuts whose bound falls INSIDE a character, or the boundary \
         search is never exercised; {cuts_inside_a_character} of them do"
    );
}

/// `count` distinct record identifiers, each `characters` copies of `character` followed by
/// three digits — so they share every character but their last three, and an identifier
/// past the room a token has is named by leading characters its neighbours share.
fn identifiers_of(character: char, characters: usize, count: usize) -> Vec<String> {
    let shared = character.to_string().repeat(characters);
    (1..=count)
        .map(|index| format!("{shared}{index:03}"))
        .collect()
}

/// Page a whole listing one identifier at a time, asserting of every `NextToken` that it is
/// inside the modelled bound — and, because each page is required to answer 200, that the
/// service accepts the token it just minted — and return the identifiers the pages carried.
async fn page_through_one_at_a_time(emulator: &Emulator, group: &str, case: &str) -> Vec<String> {
    let mut seen: Vec<String> = Vec::new();
    let mut token: Option<String> = None;
    // A bound on the number of REQUESTS, not on time: each page carries one identifier.
    for _ in 0..16 {
        let mut request = json!({ "MaxResults": 1 });
        if let Some(token) = &token {
            request["NextToken"] = json!(token);
        }
        let (status, body) = emulator.list_records(group, request).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected ListRecords 200, got {status} with {}",
            brief(&body)
        );
        let page: Vec<String> = body["RecordIdentifiers"]
            .as_array()
            .unwrap_or_else(|| {
                panic!(
                    "case {case:?}: RecordIdentifiers is required, got {}",
                    brief(&body)
                )
            })
            .iter()
            .map(|identifier| identifier.as_str().unwrap_or_default().to_owned())
            .collect();
        seen.extend(page);
        let Some(next) = body
            .get("NextToken")
            .and_then(Value::as_str)
            .map(str::to_owned)
        else {
            return seen;
        };
        assert!(
            (1..=MAX_NEXT_TOKEN_LENGTH).contains(&next.len()),
            "case {case:?}: expected a NextToken inside the modelled length \
             1..{MAX_NEXT_TOKEN_LENGTH}, got one of {} characters",
            next.len()
        );
        token = Some(next);
    }
    panic!("case {case:?}: pagination did not terminate");
}

#[tokio::test]
async fn a_page_token_for_an_identifier_it_cannot_carry_whole_cuts_it_at_a_character_boundary() {
    // A token is the hex of its payload, two characters per byte, so an identifier longer
    // than half the token maximum cannot travel in one whole and the cursor carries its
    // leading characters instead — cut to the room the payload has. The rows differ along
    // the width in bytes of the characters that cut lands among, one byte through four, so
    // the bound it is cut to falls inside a character in all but the first row: a cut off a
    // character boundary would leave the token naming a prefix no identifier carries, or no
    // prefix at all, and the resumed listing would lose records or be refused the very token
    // this service minted.
    let cases: Vec<(&str, char, usize)> = vec![
        ("one-byte characters", 'c', 4_200),
        ("two-byte characters", 'é', 2_100),
        ("three-byte characters", '世', 1_400),
        ("four-byte characters", '𝄞', 1_050),
    ];

    for (index, (case, character, characters)) in cases.iter().enumerate() {
        let emulator = Emulator::new();
        let group = format!("cutbound{index}");
        emulator.create_feature_group(&group);
        let written = identifiers_of(*character, *characters, 3);
        assert!(
            written[0].len() > MAX_NEXT_TOKEN_LENGTH / 2,
            "case {case:?}: the row must state identifiers a token cannot carry whole \
             (more than {} bytes), but they are {} bytes",
            MAX_NEXT_TOKEN_LENGTH / 2,
            written[0].len()
        );
        for identifier in &written {
            let (status, body) = emulator
                .put_record(
                    &group,
                    json!({ "Record": [
                        feature(IDENTIFIER_FEATURE, identifier),
                        feature(EVENT_TIME_FEATURE, "2024-01-01T00:00:00Z")
                    ] }),
                )
                .await;
            assert_eq!(
                status,
                200,
                "case {case:?}: expected PutRecord 200 for a {}-byte identifier, got {status} \
                 with {}",
                identifier.len(),
                brief(&body)
            );
        }
        let mut ascending = written.clone();
        ascending.sort();

        let seen = page_through_one_at_a_time(&emulator, &group, case).await;
        assert!(
            seen == ascending,
            "case {case:?}: expected the {} identifiers in ascending order exactly once, got \
             {} of them, whose byte lengths are {:?}",
            ascending.len(),
            seen.len(),
            seen.iter().map(String::len).collect::<Vec<usize>>()
        );
    }
}
