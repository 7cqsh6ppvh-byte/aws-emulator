// SPDX-License-Identifier: CC0-1.0

//! Which version a `DeletePrompt` request addresses, end to end over HTTP.
//!
//! RULE: a modelled `NumericalVersion` token names the version by the NUMBER it counts,
//! not by the digits that spell it, so a delete naming a version by any token counting a
//! number the prompt was cut at removes that one version and reports the stored number;
//! a token counting a number the prompt holds no cut at is a missing `PromptVersion`
//! (HTTP 404), and a value the modelled pattern does not admit is a bad request (HTTP
//! 400) — and neither of those removes anything.
//!
//! The shapes the rows are written against, one `smithy_query(query="shape",shape=…)`
//! each: `NumericalVersion` is `^[0-9]{1,5}$`, so the admitted tokens count 0 through
//! 99999, and `PromptIdentifier` carries the same five digits in its `(?::[0-9]{1,5})?`
//! qualifier tail.
//!
//! Every assertion here goes through the router, so it exercises the real wire path
//! (route matching, model constraint validation, serialization) rather than calling a
//! handler directly.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_bedrockagent_amazonbedrockagentbuildtimelambda::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// A SigV4 `Authorization` header scoped to the `bedrock` signing name: the routing key
/// this service claims on, and the source of the region its ARNs carry.
const AUTHORIZATION: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDEXAMPLE/20260101/eu-west-1/bedrock/aws4_request, \
     SignedHeaders=host;x-amz-date, Signature=0123456789abcdef";

/// The modelled `NumericalVersion` `@pattern`, as the model writes it
/// (`smithy_query(query="shape",shape="NumericalVersion")`).
const NUMERICAL_VERSION_PATTERN: &str = "^[0-9]{1,5}$";

/// How many versions every row cuts before it deletes one, so a row can address a held
/// number, a number below every cut and a number above all of them.
const VERSIONS_CUT: u32 = 3;

/// One value as a percent-encoded URI component, as a client that sends a non-greedy
/// `@httpLabel` encodes it.
fn label(value: &str) -> String {
    value.replace('%', "%25").replace(':', "%3A").replace('/', "%2F")
}

/// `pattern` minus the whole-value pair the model writes around it — the expression a
/// `@pattern` clause quotes. Computed here so no row reads its expectation off the code
/// under test.
fn stated(pattern: &str) -> String {
    pattern
        .strip_prefix('^')
        .and_then(|body| body.strip_suffix('$'))
        .unwrap_or_else(|| panic!("the modelled pattern {pattern:?} is written ^…$"))
        .to_string()
}

/// The whole `ValidationException` sentence the boundary walk words for one member whose
/// value is outside its `@pattern`.
fn pattern_refusal(value: &str, member: &str, pattern: &str) -> String {
    format!(
        "1 validation error detected: Value '{value}' at '{member}' failed to satisfy \
         constraint: Member must satisfy regular expression pattern: {}",
        stated(pattern)
    )
}

/// The `ResourceNotFoundException` sentence this service words when a resource an
/// operation was asked to resolve is not there: fixed text whose only variable parts are
/// the operation the caller invoked and the type of the resource that could not be
/// resolved.
fn not_found_message(operation: &str, resource_type: &str) -> String {
    format!(
        "Couldn't perform {operation} operation. Failed to retrieve resource type \
         {resource_type} because it doesn't exist. Check the resource ID and retry \
         your request."
    )
}

/// One HTTP answer from the emulator, parsed.
#[derive(Debug)]
struct Answer {
    status: u16,
    /// The restJson1 error shape name, from `x-amzn-errortype` or the body's `__type`;
    /// `None` on a success.
    error_type: Option<String>,
    body: Value,
}

impl Answer {
    fn member(&self, path: &[&str]) -> &Value {
        let mut at = &self.body;
        for key in path {
            at = &at[*key];
        }
        at
    }

    fn string(&self, path: &[&str]) -> String {
        self.member(path)
            .as_str()
            .unwrap_or_else(|| panic!("{path:?} is not a string in {:?}", self.body))
            .to_string()
    }

    /// The refusal's `message` member, or the empty string on an answer carrying none.
    fn message(&self) -> String {
        self.body["message"].as_str().unwrap_or_default().to_string()
    }
}

/// The emulator under test: one router over one shared engine, exactly as the production
/// router mounts this service.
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

    async fn call(&self, method: &str, uri: &str, body: Option<Value>) -> Answer {
        let bytes = body
            .map(|value| Bytes::from(serde_json::to_vec(&value).expect("serialize request body")))
            .unwrap_or_default();
        let request = http::Request::builder()
            .method(method)
            .uri(uri)
            .header("host", "bedrock-agent.eu-west-1.amazonaws.com")
            .header("authorization", AUTHORIZATION)
            .header("content-type", "application/json")
            .body(bytes)
            .expect("build the request");

        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let header_error = response
            .headers()
            .get("x-amzn-errortype")
            .and_then(|value| value.to_str().ok())
            .map(ToString::to_string);
        let raw = response.into_body();
        let body: Value = if raw.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&raw).unwrap_or_else(|error| {
                panic!(
                    "{method} {uri} -> {status} body is not JSON ({error}): {}",
                    String::from_utf8_lossy(&raw)
                )
            })
        };
        let error_type = header_error.or_else(|| {
            body.get("__type")
                .and_then(Value::as_str)
                .map(ToString::to_string)
        });
        Answer {
            status,
            error_type,
            body,
        }
    }

    /// `DeletePrompt` on any `PromptIdentifier` form, optionally naming the version with
    /// the `promptVersion` query.
    async fn delete_prompt(&self, identifier: &str, prompt_version: Option<&str>) -> Answer {
        let query = prompt_version
            .map(|version| format!("?promptVersion={version}"))
            .unwrap_or_default();
        self.call(
            "DELETE",
            &format!("/prompts/{}/{query}", label(identifier)),
            None,
        )
        .await
    }

    /// `GetPrompt` on any `PromptIdentifier` form, optionally naming a version.
    async fn get_prompt(&self, identifier: &str, prompt_version: Option<&str>) -> Answer {
        let query = prompt_version
            .map(|version| format!("?promptVersion={version}"))
            .unwrap_or_default();
        self.call("GET", &format!("/prompts/{}/{query}", label(identifier)), None)
            .await
    }
}

/// The prompt every row deletes a version of: the modelled `PromptVariant` requires
/// `name`, `templateType` and `templateConfiguration`.
fn prompt_request(name: &str) -> Value {
    json!({
        "name": name,
        "description": "the prompt whose versions are addressed",
        "defaultVariant": "summary",
        "variants": [{
            "name": "summary",
            "templateType": "TEXT",
            "templateConfiguration": { "text": { "text": "Summarise {{input}}" } },
        }],
    })
}

/// A prompt cut into [`VERSIONS_CUT`] numbered versions: its id, its ARN, and the
/// version numbers it holds.
struct Fixture {
    emulator: Emulator,
    prompt_id: String,
    prompt_arn: String,
}

impl Fixture {
    async fn new(case: &str) -> Self {
        let emulator = Emulator::new();
        let created = emulator
            .call("POST", "/prompts/", Some(prompt_request("versioned-prompt")))
            .await;
        assert_eq!(
            created.status, 201,
            "case {case}: expected CreatePrompt -> 201, got {created:?}"
        );
        let prompt_id = created.string(&["id"]);
        let prompt_arn = created.string(&["arn"]);
        for expected in 1..=VERSIONS_CUT {
            let cut = emulator
                .call(
                    "POST",
                    &format!("/prompts/{}/versions", label(&prompt_id)),
                    Some(json!({})),
                )
                .await;
            assert_eq!(
                cut.status, 201,
                "case {case}: expected CreatePromptVersion -> 201, got {cut:?}"
            );
            assert_eq!(
                cut.string(&["version"]),
                expected.to_string(),
                "case {case}: versions are numbered incrementally from 1, got {cut:?}"
            );
        }
        Self {
            emulator,
            prompt_id,
            prompt_arn,
        }
    }

    /// Every version the prompt was cut at, and whether a read of it answers 200.
    async fn held_versions(&self, case: &str) -> Vec<(u32, bool)> {
        let mut held = Vec::new();
        for version in 1..=VERSIONS_CUT {
            let read = self
                .emulator
                .get_prompt(&self.prompt_id, Some(&version.to_string()))
                .await;
            assert!(
                read.status == 200 || read.status == 404,
                "case {case}: a read of version {version} answers 200 or 404, got {read:?}"
            );
            held.push((version, read.status == 200));
        }
        held
    }
}

/// RULE: an admitted token counting a number the prompt was cut at removes THAT version,
/// whichever digits spell the number and whichever of the two ways the request names it.
///
/// Rows differ along the spelling of the token (the bare number and the same number with
/// one, two and four leading zeros), along WHERE the token rides (the `promptVersion`
/// query or the identifier's ARN qualifier), and along WHICH of the versions held is
/// addressed.
#[tokio::test]
async fn a_version_token_addresses_the_number_it_counts_however_it_is_spelled() {
    for addressed in 1..=VERSIONS_CUT {
        // One number, spelled every way the five-digit token admits.
        for spelling in ["{n}", "0{n}", "00{n}", "0000{n}"] {
            for carrier in ["the promptVersion query", "the ARN's version qualifier"] {
                let token = spelling.replace("{n}", &addressed.to_string());
                let case = format!("{carrier} spelling version {addressed} as {token:?}");
                let fixture = Fixture::new(&case).await;

                let deleted = match carrier {
                    "the promptVersion query" => {
                        fixture
                            .emulator
                            .delete_prompt(&fixture.prompt_id, Some(&token))
                            .await
                    }
                    _ => {
                        fixture
                            .emulator
                            .delete_prompt(&format!("{}:{token}", fixture.prompt_arn), None)
                            .await
                    }
                };
                assert_eq!(
                    deleted.status, 200,
                    "case {case}: expected DeletePrompt -> 200, got {deleted:?}"
                );
                assert_eq!(
                    deleted.string(&["id"]),
                    fixture.prompt_id,
                    "case {case}: the delete names the prompt the version was cut from, \
                     got {deleted:?}"
                );
                // The number REPORTED is the stored one, not the digits the request
                // spelled it with.
                assert_eq!(
                    deleted.string(&["version"]),
                    addressed.to_string(),
                    "case {case}: expected the stored number {addressed}, got {deleted:?}"
                );

                // Exactly the addressed version is gone; every other cut stands, and so
                // does the working draft.
                let expected: Vec<(u32, bool)> = (1..=VERSIONS_CUT)
                    .map(|version| (version, version != addressed))
                    .collect();
                assert_eq!(
                    fixture.held_versions(&case).await,
                    expected,
                    "case {case}: only version {addressed} was removed"
                );
                let draft = fixture.emulator.get_prompt(&fixture.prompt_id, None).await;
                assert_eq!(
                    draft.status, 200,
                    "case {case}: the working draft stands, got {draft:?}"
                );
            }
        }
    }
}

/// RULE, refusal half: an admitted token counting a number the prompt holds no cut at is
/// a missing `PromptVersion`, and the refused delete removes nothing.
///
/// Rows differ along WHERE in the admitted range the number sits — below every cut, just
/// past the highest, and at the pattern's five-digit upper bound — and along the carrier
/// that names it.
#[tokio::test]
async fn a_version_token_counting_an_uncut_number_is_a_missing_version() {
    // 0 and 99999 are the bounds the modelled `^[0-9]{1,5}$` admits; VERSIONS_CUT + 1 is
    // the first number past the cuts the fixture holds.
    for token in ["0", "00000", &(VERSIONS_CUT + 1).to_string(), "99999"] {
        for carrier in ["the promptVersion query", "the ARN's version qualifier"] {
            let case = format!("{carrier} naming the uncut version {token:?}");
            let fixture = Fixture::new(&case).await;

            let refused = match carrier {
                "the promptVersion query" => {
                    fixture
                        .emulator
                        .delete_prompt(&fixture.prompt_id, Some(token))
                        .await
                }
                _ => {
                    fixture
                        .emulator
                        .delete_prompt(&format!("{}:{token}", fixture.prompt_arn), None)
                        .await
                }
            };
            assert_eq!(
                refused.status, 404,
                "case {case}: expected DeletePrompt -> 404, got {refused:?}"
            );
            assert_eq!(
                refused.error_type.as_deref(),
                Some("ResourceNotFoundException"),
                "case {case}: expected ResourceNotFoundException, got {refused:?}"
            );
            assert_eq!(
                refused.message(),
                not_found_message("DeletePrompt", "PromptVersion"),
                "case {case}: the refusal names the version as the missing resource, \
                 got {refused:?}"
            );

            // Nothing was removed: every cut, and the draft, stand as they were.
            let expected: Vec<(u32, bool)> = (1..=VERSIONS_CUT).map(|held| (held, true)).collect();
            assert_eq!(
                fixture.held_versions(&case).await,
                expected,
                "case {case}: a refused delete removes nothing"
            );
            let draft = fixture.emulator.get_prompt(&fixture.prompt_id, None).await;
            assert_eq!(
                draft.status, 200,
                "case {case}: the working draft stands, got {draft:?}"
            );
        }
    }
}

/// RULE, bad-request half: a `promptVersion` the modelled pattern does not admit is
/// refused as the bad request it is — 400 `ValidationException` stating the member and
/// the expression — rather than reported as a missing version, and removes nothing.
///
/// Rows differ along HOW the value leaves the pattern: one digit past the five it admits,
/// a token of non-digits, a signed number and an exponent form.
#[tokio::test]
async fn a_version_outside_the_modelled_pattern_is_a_bad_request() {
    // 100000 is the first number past the five digits `^[0-9]{1,5}$` admits.
    for value in ["100000", "DRAFT", "-1", "1e3"] {
        let case = format!("the promptVersion {value:?}");
        let fixture = Fixture::new(&case).await;

        let refused = fixture
            .emulator
            .delete_prompt(&fixture.prompt_id, Some(value))
            .await;
        assert_eq!(
            refused.status, 400,
            "case {case}: expected DeletePrompt -> 400, got {refused:?}"
        );
        assert_eq!(
            refused.error_type.as_deref(),
            Some("ValidationException"),
            "case {case}: expected ValidationException, got {refused:?}"
        );
        let expected = pattern_refusal(value, "promptVersion", NUMERICAL_VERSION_PATTERN);
        assert_eq!(
            refused.message(),
            expected,
            "case {case}: expected the refusal worded {expected:?}, got {:?}",
            refused.message()
        );

        let expected_held: Vec<(u32, bool)> =
            (1..=VERSIONS_CUT).map(|held| (held, true)).collect();
        assert_eq!(
            fixture.held_versions(&case).await,
            expected_held,
            "case {case}: a refused delete removes nothing"
        );
    }
}
