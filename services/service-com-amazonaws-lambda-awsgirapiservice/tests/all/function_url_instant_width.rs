// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the FRACTIONAL-SECOND WIDTH every instant a function URL's
//! configuration reports is rendered at.
//!
//! RULE: an instant member is reported in the text form AWS's answers for that member carry,
//! the width of its fractional-second field included — the `s` of the documented
//! "YYYY-MM-DDThh:mm:ss.sTZD" form
//! (`smithy_query(query="doc", shape="FunctionUrlConfig", member="CreationTime")`) leaves
//! the width to the member's own serialization, so it is read off the form AWS's recorded
//! answers for that member are written in. A function URL's `CreationTime` and
//! `LastModifiedTime` are recorded at the NANOSECOND width under the `Z` designator, while
//! this service's other instant members keep the MILLISECOND width of their own documented
//! example (`LayerVersionsListItem$CreatedDate`: "For example,
//! `2018-11-27T15:10:45.123+0000`").
//!
//! The rows differ along what the rule generalises over: WHICH operation reported the
//! instant (each of the four that report one), WHICH member it is (`CreationTime`,
//! `LastModifiedTime`), the qualifier the function URL sits on (the unpublished version and
//! an alias), and whether the configuration has been updated since it was created. The
//! scope of the rule is pinned by the second test: the FUNCTION's own `LastModified` is a
//! member AWS publishes at the other width, and the two renderings stand side by side on
//! one function.
//!
//! Every row drives real HTTP requests through the router, so a width answered by one
//! serializer but not by the stored projection behind the others fails here.

use std::sync::Arc;

use aws_smithy_types::date_time::Format;
use aws_smithy_types::DateTime;
use base64::Engine as _;
use serde_json::{json, Value};
use service_com_amazonaws_lambda_awsgirapiservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// Where `CreateFunction` is bound (`POST /2015-03-31/functions`).
const FUNCTIONS_URI: &str = "/2015-03-31/functions";

/// Where the function-URL operations are bound
/// (`smithy_query(query="operation", operation="CreateFunctionUrlConfig")`:
/// `POST /2021-10-31/functions/{FunctionName}/url`).
const URL_API_VERSION: &str = "/2021-10-31/functions";

/// A SigV4 credential scope naming this service's signing name (`lambda`) in `us-east-1`,
/// which is what routes a request here. Nothing in it is verified: the harness turns
/// request authentication off.
const AUTHORIZATION: &str = "AWS4-HMAC-SHA256 \
     Credential=emulator-test-key/20260101/us-east-1/lambda/aws4_request, \
     SignedHeaders=host, Signature=not-verified";

/// A well-formed execution role ARN, satisfying the model's `RoleArn` pattern.
const ROLE: &str = "arn:aws:iam::000000000000:role/service-role/lambda-exec";

/// The width of the fractional-second field a function URL's instants are reported at: the
/// NINE digits the recorded answers of these members are written at (recorded behavior only
/// — the model states no precision for them).
const URL_SUBSECOND_DIGITS: usize = 9;

/// The width of the fractional-second field this service's OTHER instant members are
/// published at: the THREE digits of the model's own instant example
/// (`2018-11-27T15:10:45.123+0000`).
const FUNCTION_SUBSECOND_DIGITS: usize = 3;

/// The numeric UTC offset the FUNCTION's own instants carry, which the function URL's do
/// not: the designator of that same example.
const NUMERIC_OFFSET: &str = "+0000";

/// What a dispatched request answered.
struct Answer {
    status: u16,
    body: bytes::Bytes,
}

impl Answer {
    /// The body as JSON, or `Value::Null` for an empty body.
    fn json(&self) -> Value {
        if self.body.is_empty() {
            return Value::Null;
        }
        serde_json::from_slice(&self.body).unwrap_or_else(|error| {
            panic!(
                "expected a JSON body, got {error}: {}",
                String::from_utf8_lossy(&self.body)
            )
        })
    }

    /// A string member of the body, when it carries one.
    fn string(&self, member: &str) -> Option<String> {
        self.json()
            .get(member)
            .and_then(Value::as_str)
            .map(str::to_string)
    }

    /// The body text, for a failure message.
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).to_string()
    }
}

/// One service mounted on its own engine, reached the way the production router reaches it.
fn router_on(engine: &Arc<engine::InMemoryEngine>) -> MultiServiceRouter {
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(Arc::clone(engine)));
    router
}

/// Dispatch one JSON request.
async fn call(router: &MultiServiceRouter, method: &str, uri: &str, body: &Value) -> Answer {
    let payload = if body.is_null() {
        Vec::new()
    } else {
        serde_json::to_vec(body).expect("the test request body must serialize")
    };
    let request = http::Request::builder()
        .method(method)
        .uri(format!("http://lambda.us-east-1.amazonaws.com{uri}"))
        .header("host", "lambda.us-east-1.amazonaws.com")
        .header("authorization", AUTHORIZATION)
        .header("content-type", "application/json")
        .body(bytes::Bytes::from(payload))
        .expect("the test request must build");
    let response = router.dispatch(request).await;
    let (parts, body) = response.into_parts();
    Answer {
        status: parts.status.as_u16(),
        body,
    }
}

/// Create a function, publishing version 1 as well when asked (an alias needs a version to
/// point at).
async fn given_function(router: &MultiServiceRouter, name: &str, publish: bool) {
    let package: Vec<u8> = (0..64u16)
        .map(|byte| u8::try_from(byte % 251).unwrap_or(0))
        .collect();
    let created = call(
        router,
        "POST",
        FUNCTIONS_URI,
        &json!({
            "FunctionName": name,
            "Role": ROLE,
            "Runtime": "python3.12",
            "Handler": "index.handler",
            "Publish": publish,
            "Code": { "ZipFile": base64::engine::general_purpose::STANDARD.encode(&package) },
        }),
    )
    .await;
    assert_eq!(
        created.status,
        201,
        "CreateFunction {name:?} must succeed, got {} {}",
        created.status,
        created.text()
    );
}

/// Create the alias `alias` on version 1 of `name`, so a row can put a function URL on a
/// qualifier other than the unpublished version.
async fn given_alias(router: &MultiServiceRouter, name: &str, alias: &str) {
    let created = call(
        router,
        "POST",
        &format!("{FUNCTIONS_URI}/{name}/aliases"),
        &json!({ "Name": alias, "FunctionVersion": "1" }),
    )
    .await;
    assert_eq!(
        created.status,
        201,
        "CreateAlias {alias:?} must succeed, got {} {}",
        created.status,
        created.text()
    );
}

/// The function-URL URI of `name`, with the `Qualifier` query parameter when the row sits on
/// one.
fn url_uri(name: &str, qualifier: Option<&str>, collection: bool) -> String {
    let leaf = if collection { "urls" } else { "url" };
    let query = qualifier.map_or_else(String::new, |value| format!("?Qualifier={value}"));
    format!("{URL_API_VERSION}/{name}/{leaf}{query}")
}

/// The number of digits in `text`'s fractional-second field, or `None` when it carries no
/// such field at all.
fn subsecond_digits(text: &str) -> Option<usize> {
    let (_, fraction) = text.split_once('.')?;
    Some(
        fraction
            .chars()
            .take_while(char::is_ascii_digit)
            .count(),
    )
}

/// Assert `value` is an instant reported at `digits` fractional-second digits, and that a
/// strict ISO-8601 reader parses it. Answers the text, so a caller can compare two of them.
fn asserted_width(case: &str, member: &str, value: Option<String>, digits: usize) -> String {
    let text = value.unwrap_or_else(|| {
        panic!("case {case:?}: expected the string member {member} to be reported")
    });
    let read = DateTime::from_str(&text, Format::DateTime);
    assert_eq!(
        subsecond_digits(&text),
        Some(digits),
        "case {case:?}: {member} must be reported at {digits} fractional-second digits, got \
         {text:?}"
    );
    assert!(
        read.is_ok(),
        "case {case:?}: {member} must be an ISO-8601 instant a strict reader parses, got \
         {text:?} ({read:?})"
    );
    text
}

/// RULE: every function-URL instant, from every operation that reports one, carries the
/// nanosecond fractional-second field AWS's recorded answers for these members are written
/// at — on the unpublished version and on an alias alike, before and after an update.
#[tokio::test]
async fn every_function_url_instant_is_reported_at_the_published_width() {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);

    // The qualifiers a function URL can sit on: the function's unpublished version (no
    // `Qualifier` at all) and an alias.
    let rows: Vec<(&str, &str, Option<&str>)> = vec![
        ("the unpublished version", "url-width-latest", None),
        ("an alias", "url-width-alias", Some("live")),
    ];

    for (case, function, qualifier) in rows {
        given_function(&router, function, qualifier.is_some()).await;
        if let Some(alias) = qualifier {
            given_alias(&router, function, alias).await;
        }

        let created = call(
            &router,
            "POST",
            &url_uri(function, qualifier, false),
            &json!({ "AuthType": "NONE" }),
        )
        .await;
        assert_eq!(
            created.status,
            201,
            "case {case:?}: CreateFunctionUrlConfig must succeed, got {} {}",
            created.status,
            created.text()
        );
        // `CreateFunctionUrlConfigResponse` carries `CreationTime` alone
        // (`smithy_query(query="operation", operation="CreateFunctionUrlConfig")`).
        let create_time = asserted_width(
            &format!("{case}: CreateFunctionUrlConfig"),
            "CreationTime",
            created.string("CreationTime"),
            URL_SUBSECOND_DIGITS,
        );

        // The READ of the same configuration projects the stored instants, both members of
        // them.
        let read = call(
            &router,
            "GET",
            &url_uri(function, qualifier, false),
            &Value::Null,
        )
        .await;
        assert_eq!(
            read.status,
            200,
            "case {case:?}: GetFunctionUrlConfig must succeed, got {} {}",
            read.status,
            read.text()
        );
        for member in ["CreationTime", "LastModifiedTime"] {
            asserted_width(
                &format!("{case}: GetFunctionUrlConfig"),
                member,
                read.string(member),
                URL_SUBSECOND_DIGITS,
            );
        }
        assert_eq!(
            read.string("CreationTime"),
            Some(create_time.clone()),
            "case {case:?}: the read must report the instant the create answered, got {}",
            read.text()
        );

        // The UPDATE re-stamps the last change and reports both members itself.
        let updated = call(
            &router,
            "PUT",
            &url_uri(function, qualifier, false),
            &json!({ "AuthType": "AWS_IAM" }),
        )
        .await;
        assert_eq!(
            updated.status,
            200,
            "case {case:?}: UpdateFunctionUrlConfig must succeed, got {} {}",
            updated.status,
            updated.text()
        );
        let update_case = format!("{case}: UpdateFunctionUrlConfig");
        for member in ["CreationTime", "LastModifiedTime"] {
            asserted_width(
                &update_case,
                member,
                updated.string(member),
                URL_SUBSECOND_DIGITS,
            );
        }
        let updated_modified = updated.string("LastModifiedTime").unwrap_or_default();
        // One rendering at one width is what makes the TEXT order the instants: the change
        // cannot read as older than the creation.
        assert!(
            updated_modified >= create_time,
            "case {case:?}: LastModifiedTime {updated_modified:?} must not read as older than \
             CreationTime {create_time:?}"
        );

        // And the LIST projection of the same configuration, which is its own serializer.
        let listed = call(&router, "GET", &url_uri(function, None, true), &Value::Null).await;
        assert_eq!(
            listed.status,
            200,
            "case {case:?}: ListFunctionUrlConfigs must succeed, got {} {}",
            listed.status,
            listed.text()
        );
        let entries = listed.json()["FunctionUrlConfigs"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        assert_eq!(
            entries.len(),
            1,
            "case {case:?}: expected the one function URL to be listed, got {}",
            listed.text()
        );
        for member in ["CreationTime", "LastModifiedTime"] {
            let value = entries[0]
                .get(member)
                .and_then(Value::as_str)
                .map(str::to_string);
            let listed_instant = asserted_width(
                &format!("{case}: ListFunctionUrlConfigs"),
                member,
                value,
                URL_SUBSECOND_DIGITS,
            );
            let expected = if member == "CreationTime" {
                &create_time
            } else {
                &updated_modified
            };
            assert_eq!(
                &listed_instant, expected,
                "case {case:?}: the listed {member} must be the stored one, got \
                 {listed_instant:?}"
            );
        }
    }
}

/// RULE (the scope): the width is the one published for THAT member, not one width for every
/// instant of this service — a function's own `LastModified` keeps the millisecond field and
/// the numeric offset of the model's own instant example, so both renderings stand side by
/// side on one function.
#[tokio::test]
async fn a_functions_own_last_modified_keeps_the_millisecond_width() {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);
    let function = "url-width-scope";
    given_function(&router, function, false).await;

    let configuration = call(
        &router,
        "GET",
        &format!("{FUNCTIONS_URI}/{function}/configuration"),
        &Value::Null,
    )
    .await;
    assert_eq!(
        configuration.status,
        200,
        "GetFunctionConfiguration must succeed, got {} {}",
        configuration.status,
        configuration.text()
    );
    let last_modified = configuration.string("LastModified").unwrap_or_default();
    assert_eq!(
        subsecond_digits(&last_modified),
        Some(FUNCTION_SUBSECOND_DIGITS),
        "the function's own LastModified keeps the {FUNCTION_SUBSECOND_DIGITS}-digit \
         fractional second of the model's instant example, got {last_modified:?}"
    );
    assert!(
        last_modified.ends_with(NUMERIC_OFFSET),
        "the function's own LastModified keeps the numeric UTC offset {NUMERIC_OFFSET:?} of \
         that same example, got {last_modified:?}"
    );

    let created = call(
        &router,
        "POST",
        &url_uri(function, None, false),
        &json!({ "AuthType": "NONE" }),
    )
    .await;
    assert_eq!(
        created.status,
        201,
        "CreateFunctionUrlConfig must succeed, got {} {}",
        created.status,
        created.text()
    );
    asserted_width(
        "one function, both widths",
        "CreationTime",
        created.string("CreationTime"),
        URL_SUBSECOND_DIGITS,
    );
}
