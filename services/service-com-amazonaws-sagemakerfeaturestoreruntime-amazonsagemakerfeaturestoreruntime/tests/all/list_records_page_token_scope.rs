// SPDX-License-Identifier: CC0-1.0

//! What `ListRecords` does with a `NextToken`, and which listing a token belongs to.
//!
//! RULE: a `NextToken` is a cursor of the ONE listing that issued it — the feature group
//! the page was listed from — so a token that is not a cursor of the listing it arrives on
//! names no page: a token the service never issued and a token issued for another feature
//! group are alike refused with HTTP 400, the modelled `ValidationError` error code and
//! the message `Invalid pagination token`, while a token that IS a cursor of this listing
//! resumes it with exactly the records the earlier page did not return, however the group
//! is spelled and whatever page size the resuming call asks for.
//!
//! Every case goes through the real front door — the multi-service router, the restJson1
//! protocol, the modelled constraint validation — so what is asserted is the wire
//! behaviour a client sees.

use std::sync::Arc;

use serde_json::{json, Value};
use service_common::feature_store_groups::{FeatureGroupDirectory, FeatureGroupRecord};
use smithy_server_runtime::{http, MultiServiceRouter};

use service_com_amazonaws_sagemakerfeaturestoreruntime_amazonsagemakerfeaturestoreruntime::EmulatedService;

/// The feature group's own `RecordIdentifierFeatureName` and `EventTimeFeatureName`, as
/// each group's definition fixes them.
const IDENTIFIER_FEATURE: &str = "sku";
const EVENT_TIME_FEATURE: &str = "observed";

/// The event time every seeded record carries.
const EVENT_TIME: &str = "2024-01-01T00:00:00Z";

/// The modelled maximum length of a `ListRecords` page token: `ListRecordsNextToken` is
/// `@length 1..8192` on the request member and the response member alike
/// (`smithy_query(query="shape", shape="ListRecordsNextToken")`), so a token of exactly
/// this length is inside the bound and reaches the handler, which judges it.
const MAX_NEXT_TOKEN_LENGTH: usize = 8192;

/// The error code the model declares for a `ListRecords` request defect
/// (`smithy_query(query="operation", operation="ListRecords")`).
const VALIDATION_ERROR: &str = "ValidationError";

/// The one message a page token that is not a cursor of this listing is refused with.
const INVALID_TOKEN: &str = "Invalid pagination token";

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
    /// `CreateFeatureGroup` does: by registering its definition in the ONE shared
    /// feature-group directory this data plane resolves names against.
    fn create_feature_group(&self, name: &str) {
        self.engine
            .state::<FeatureGroupDirectory>()
            .lock()
            .register(FeatureGroupRecord {
                name: name.to_owned(),
                arn: group_arn(name),
                record_identifier_feature_name: IDENTIFIER_FEATURE.to_owned(),
                event_time_feature_name: EVENT_TIME_FEATURE.to_owned(),
                // No `FeatureDefinitions` are recorded for this group: the rules this
                // suite asserts hold whatever schema it declares, so a posted record is
                // held against the two feature names above alone.
                feature_definitions: Vec::new(),
                online_store_enabled: true,
                // Online-only feature groups: no offline store to replicate into.
                offline_store: None,
                default_ttl_seconds: None,
                creation_failed: false,
            });
    }

    async fn send(&self, method: &str, uri: &str, body: Option<Value>) -> (u16, Value) {
        // The SigV4 credential scope is how the router picks the claiming service: the
        // 4th field is this service's signing name.
        let request = http::Request::builder()
            .method(method)
            .uri(uri)
            .header(
                "authorization",
                "AWS4-HMAC-SHA256 Credential=AKIDTESTONLY/20240101/us-east-1/sagemaker/aws4_request, \
                 SignedHeaders=host, Signature=0000",
            )
            .header("host", "featurestore-runtime.sagemaker.us-east-1.amazonaws.com")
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

    /// Create `group` and ingest `identifiers` into it, one `PutRecord` each.
    async fn seed(&self, group: &str, identifiers: &[String]) {
        self.create_feature_group(group);
        for identifier in identifiers {
            let (status, body) = self
                .send(
                    "PUT",
                    &format!("/FeatureGroup/{group}"),
                    Some(json!({ "Record": [
                        feature(IDENTIFIER_FEATURE, identifier),
                        feature(EVENT_TIME_FEATURE, EVENT_TIME)
                    ] })),
                )
                .await;
            assert_eq!(
                status, 200,
                "case \"seeding {group}\": expected PutRecord 200 for a {}-character \
                 identifier, got {status} with {body}",
                identifier.len()
            );
        }
    }

    /// One `ListRecords` call: `group` travels in the URI exactly as given (so an ARN
    /// spelling arrives percent-encoded, as an `@httpLabel` carries it).
    async fn list_records(
        &self,
        group: &str,
        max_results: Option<u64>,
        token: Option<&str>,
    ) -> (u16, Value) {
        let mut request = json!({});
        if let Some(max) = max_results {
            request["MaxResults"] = json!(max);
        }
        if let Some(token) = token {
            request["NextToken"] = json!(token);
        }
        self.send(
            "POST",
            &format!("/FeatureGroup/{group}/ListRecords"),
            Some(request),
        )
        .await
    }

    /// One page of a listing, which must be served: the identifiers it carried and the
    /// `NextToken` it emitted.
    async fn page(
        &self,
        group: &str,
        max_results: Option<u64>,
        token: Option<&str>,
        case: &str,
    ) -> (Vec<String>, Option<String>) {
        let (status, body) = self.list_records(group, max_results, token).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected ListRecords 200, got {status} with {body}"
        );
        let identifiers: Vec<String> = body["RecordIdentifiers"]
            .as_array()
            .unwrap_or_else(|| panic!("case {case:?}: RecordIdentifiers is required, got {body}"))
            .iter()
            .map(|identifier| identifier.as_str().unwrap_or_default().to_owned())
            .collect();
        if let Some(max) = max_results {
            assert!(
                identifiers.len() as u64 <= max,
                "case {case:?}: expected at most {max} identifiers in a page, got {}",
                identifiers.len()
            );
        }
        let next = body
            .get("NextToken")
            .and_then(Value::as_str)
            .map(str::to_owned);
        (identifiers, next)
    }

    /// Every identifier a listing yields from `token` on, following each `NextToken` to
    /// the end of the listing.
    async fn page_through(
        &self,
        group: &str,
        max_results: Option<u64>,
        token: Option<String>,
        case: &str,
    ) -> Vec<String> {
        let mut seen: Vec<String> = Vec::new();
        let mut token = token;
        // A bound on the number of REQUESTS, not on time: every page of these listings
        // carries at least one identifier, so a terminating listing is far inside it.
        for _ in 0..64 {
            let (identifiers, next) = self
                .page(group, max_results, token.as_deref(), case)
                .await;
            seen.extend(identifiers);
            match next {
                None => return seen,
                Some(next) => token = Some(next),
            }
        }
        panic!("case {case:?}: pagination did not terminate")
    }
}

/// One `FeatureValue` with a scalar value.
fn feature(name: &str, value: &str) -> Value {
    json!({ "FeatureName": name, "ValueAsString": value })
}

/// The ARN the control plane mints for a feature group of this emulator's one account and
/// Region (`FeatureGroupArn`'s own pattern,
/// `^arn:aws[a-z\-]*:sagemaker:[a-z0-9\-]*:[0-9]{12}:feature-group/`).
fn group_arn(name: &str) -> String {
    format!("arn:aws:sagemaker:us-east-1:123456789012:feature-group/{name}")
}

/// A feature group's ARN as an `@httpLabel` carries it: `ListRecords$FeatureGroupName` IS
/// a label, so the ARN spelling travels percent-encoded.
fn arn_label(name: &str) -> String {
    group_arn(name).replace(':', "%3A").replace('/', "%2F")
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

/// The message an error response carries: this service's modelled errors declare a
/// `Message` member, while the framework's own constraint refusal carries `message`, so
/// both spellings are read.
fn message(body: &Value) -> String {
    body.get("message")
        .or_else(|| body.get("Message"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

/// `count` short record identifiers, numbered.
fn short_identifiers(first: usize, count: usize) -> Vec<String> {
    (0..count)
        .map(|index| format!("sku-{:03}", first + index))
        .collect()
}

/// `count` record identifiers of `length` characters that share every character but their
/// last three — long enough that a page token has no room to carry one whole, so the
/// cursor travels as the leading characters plus digests instead.
fn long_identifiers(length: usize, count: usize) -> Vec<String> {
    (1..=count)
        .map(|index| format!("{}{index:03}", "c".repeat(length - 3)))
        .collect()
}

/// One row of the refusal table: the `NextToken` sent, and the group it is sent to.
struct Refused {
    case: String,
    group: String,
    token: String,
    max_results: Option<u64>,
}

#[tokio::test]
async fn a_next_token_this_listing_did_not_issue_is_refused_as_an_invalid_pagination_token() {
    let emulator = Emulator::new();
    let src = short_identifiers(100, 3);
    let other = short_identifiers(900, 3);
    // The two long-identifier groups hold the SAME identifiers, so a cursor minted in one
    // of them names a record the other holds as well: what refuses the foreign token is
    // the listing it belongs to, not the records it happens to name.
    let long = long_identifiers(5_000, 3);
    emulator.seed("src", &src).await;
    emulator.seed("other", &other).await;
    emulator.seed("longsrc", &long).await;
    emulator.seed("longother", &long).await;

    // Tokens this service DID issue, each for the listing of one group: a short-identifier
    // listing, whose cursor carries its identifier whole, and a long-identifier one, whose
    // cursor cannot.
    let (_, src_token) = emulator.page("src", Some(1), None, "src's own first page").await;
    let (_, other_token) = emulator
        .page("other", Some(1), None, "other's own first page")
        .await;
    let (_, long_token) = emulator
        .page("longsrc", Some(1), None, "longsrc's own first page")
        .await;
    let src_token = src_token.expect("src's first page of three leaves a NextToken");
    let other_token = other_token.expect("other's first page of three leaves a NextToken");
    let long_token = long_token.expect("longsrc's first page of three leaves a NextToken");

    // The rows differ along what the rule generalises over: WHY the token is not a cursor
    // of the listing it arrives on — never issued at all (in each of the forms a client
    // can send: not hex, hex that is no payload, a payload with forged fields, base64 of
    // JSON, a token at the modelled length maximum) or issued for ANOTHER feature group
    // (whichever group issued it, whichever group it is replayed against, either spelling
    // of that group's name, either form the cursor travels in, and whatever page size the
    // replay asks for).
    let rows = vec![
        Refused {
            case: "a token that is no token at all".to_owned(),
            group: "src".to_owned(),
            token: "not-a-real-token".to_owned(),
            max_results: None,
        },
        Refused {
            case: "base64 JSON the service never handed out".to_owned(),
            group: "src".to_owned(),
            token: "eyJjdXJzb3IiOiJmb3JnZWQifQ==".to_owned(),
            max_results: Some(1),
        },
        Refused {
            case: "hex that decodes to no payload".to_owned(),
            group: "src".to_owned(),
            token: "ff".to_owned(),
            max_results: Some(100),
        },
        Refused {
            case: "a forged payload in the shape of a cursor".to_owned(),
            group: "src".to_owned(),
            token: hex::encode(format!("{:016x}:{}:w:sku-100", 0, "0".repeat(64))),
            max_results: Some(2),
        },
        Refused {
            case: "a token at the modelled maximum length".to_owned(),
            group: "src".to_owned(),
            token: "a".repeat(MAX_NEXT_TOKEN_LENGTH),
            max_results: None,
        },
        Refused {
            case: "one group's token replayed against another".to_owned(),
            group: "other".to_owned(),
            token: src_token.clone(),
            max_results: Some(100),
        },
        Refused {
            case: "the same replay the other way round".to_owned(),
            group: "src".to_owned(),
            token: other_token.clone(),
            max_results: Some(1),
        },
        Refused {
            case: "another group's token, that group named by its ARN".to_owned(),
            group: arn_label("other"),
            token: src_token.clone(),
            max_results: None,
        },
        Refused {
            case: "another group's token, the cursor too long to carry its identifier"
                .to_owned(),
            group: "longother".to_owned(),
            token: long_token.clone(),
            max_results: Some(100),
        },
        Refused {
            case: "another group's token, the cursor too long and the group named by ARN"
                .to_owned(),
            group: arn_label("longother"),
            token: long_token.clone(),
            max_results: Some(2),
        },
    ];

    for row in &rows {
        let Refused {
            case,
            group,
            token,
            max_results,
        } = row;
        let (status, body) = emulator
            .list_records(group, *max_results, Some(token))
            .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400 for a NextToken this listing did not issue, \
             got {status} with {body}"
        );
        let code = error_code(&body);
        assert_eq!(
            code, VALIDATION_ERROR,
            "case {case:?}: expected the modelled {VALIDATION_ERROR} error code, got \
             {code:?} with {body}"
        );
        let actual = message(&body);
        assert_eq!(
            actual, INVALID_TOKEN,
            "case {case:?}: expected the message {INVALID_TOKEN:?}, got {actual:?}"
        );
    }

    // The refusals left every listing intact: each group still lists its own records, all
    // of them, and none of another group's.
    for (group, written) in [
        ("src", &src),
        ("other", &other),
        ("longsrc", &long),
        ("longother", &long),
    ] {
        let case = format!("{group} after the refusals");
        let mut listed = emulator.page_through(group, None, None, &case).await;
        listed.sort();
        let mut expected = written.clone();
        expected.sort();
        assert_eq!(
            listed.len(),
            expected.len(),
            "case {case:?}: expected {} identifiers, got {}",
            expected.len(),
            listed.len()
        );
        assert!(
            listed == expected,
            "case {case:?}: expected the group's own identifiers, got {} of {} characters \
             each",
            listed.len(),
            listed.first().map_or(0, String::len)
        );
    }
}

/// One row of the positive table: how the group is spelled when the token is minted, and
/// how it is spelled when the token is resumed.
struct Resumed {
    case: &'static str,
    minted_as: Spelling,
    resumed_as: Spelling,
    first_page_size: u64,
    resume_page_size: Option<u64>,
}

/// Either spelling the modelled `FeatureGroupNameOrArn` admits for one feature group.
#[derive(Debug, Clone, Copy)]
enum Spelling {
    Name,
    Arn,
}

impl Spelling {
    /// The group as this spelling puts it in the request URI.
    fn of(self, name: &str) -> String {
        match self {
            Spelling::Name => name.to_owned(),
            Spelling::Arn => arn_label(name),
        }
    }
}

#[tokio::test]
async fn a_token_resumes_the_listing_that_issued_it_whatever_the_spelling_and_page_size() {
    let emulator = Emulator::new();
    let written = short_identifiers(100, 5);
    let decoys = short_identifiers(900, 5);
    emulator.seed("owner", &written).await;
    emulator.seed("bystander", &decoys).await;

    // The rows differ along what the rule generalises over: the spelling of the group that
    // MINTED the token, the spelling it is RESUMED under (one feature group, so either
    // spelling resumes the listing the other started), the size of the page that minted
    // the token and the size of the pages that resume it.
    let rows = [
        Resumed {
            case: "minted and resumed by name",
            minted_as: Spelling::Name,
            resumed_as: Spelling::Name,
            first_page_size: 1,
            resume_page_size: Some(100),
        },
        Resumed {
            case: "minted by name, resumed by ARN",
            minted_as: Spelling::Name,
            resumed_as: Spelling::Arn,
            first_page_size: 1,
            resume_page_size: Some(100),
        },
        Resumed {
            case: "minted by ARN, resumed by name",
            minted_as: Spelling::Arn,
            resumed_as: Spelling::Name,
            first_page_size: 2,
            resume_page_size: Some(2),
        },
        Resumed {
            case: "minted and resumed by ARN, one identifier per page",
            minted_as: Spelling::Arn,
            resumed_as: Spelling::Arn,
            first_page_size: 1,
            resume_page_size: Some(1),
        },
        Resumed {
            case: "resumed with no MaxResults at all",
            minted_as: Spelling::Name,
            resumed_as: Spelling::Name,
            first_page_size: 3,
            resume_page_size: None,
        },
        Resumed {
            case: "minted by a page holding every identifier but one",
            minted_as: Spelling::Name,
            resumed_as: Spelling::Arn,
            first_page_size: 4,
            resume_page_size: Some(3),
        },
    ];

    let mut ascending = written.clone();
    ascending.sort();

    for row in rows {
        let Resumed {
            case,
            minted_as,
            resumed_as,
            first_page_size,
            resume_page_size,
        } = row;
        let (first, token) = emulator
            .page(
                &minted_as.of("owner"),
                Some(first_page_size),
                None,
                case,
            )
            .await;
        let token = token.unwrap_or_else(|| {
            panic!(
                "case {case:?}: a page of {first_page_size} of {} identifiers must leave a \
                 NextToken, got none",
                written.len()
            )
        });
        let rest = emulator
            .page_through(
                &resumed_as.of("owner"),
                resume_page_size,
                Some(token),
                case,
            )
            .await;

        let mut both = first.clone();
        both.extend(rest.clone());
        assert_eq!(
            both, ascending,
            "case {case:?}: expected the resumed listing to continue with exactly the \
             identifiers the first page did not return, got first page {first:?} then \
             {rest:?}"
        );
        for identifier in &rest {
            assert!(
                !first.contains(identifier),
                "case {case:?}: expected the resumed listing to repeat no identifier of \
                 the first page, got {identifier:?} twice"
            );
            assert!(
                !decoys.contains(identifier),
                "case {case:?}: expected only this group's own identifiers, got \
                 {identifier:?}"
            );
        }
    }
}
