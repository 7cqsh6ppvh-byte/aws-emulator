// SPDX-License-Identifier: CC0-1.0

//! A tag key under the reserved prefix, sent to the operation that REMOVES tag
//! keys.
//!
//! One rule, asserted over every form of the key and every shape of the key list
//! rather than the one request an issue cited:
//!
//! > A tag key a request carries under the prefix the service reserves for itself
//! > is refused as malformed input — HTTP 400 under the error type
//! > `BadRequestException`, stating the reason in the lowercase `message` member
//! > that class declares — on EVERY operation whose input carries keys of the tag
//! > key shape, because the reservation is a constraint of that shape and not a
//! > rule of the resource the request addresses. `UntagResource$TagKeys` targets
//! > `TagKeyList`, whose member is the same `TagKey` shape `TagMap`'s key targets
//! > (`smithy_query(query="shape", shape="TagKeyList,TagMap")`), so it is refused
//! > there as well, before the ARN is resolved and before anything is removed.
//!
//! The rows differ along the case of the prefix, what follows it (nothing, ASCII,
//! multi-byte text), how many keys the request names, where the reserved key sits
//! among them, and — for the accepted half — the keys that merely LOOK reserved,
//! which are removed as any other key is.
//!
//! Every row goes through the router, so each case exercises routing, the query
//! binding of the key list, the member-constraint walk, the handler and the
//! persisted state — the same path a client takes.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_dlm_dlm_20180112::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The region every call here is signed for.
const REGION: &str = "us-east-2";

/// The refusal class for input the service cannot accept at all, its status and
/// its whole prose. Spelled out here rather than read from the crate, so a wrong
/// constant cannot make this test pass.
const BAD_REQUEST_EXCEPTION: &str = "BadRequestException";
const BAD_REQUEST_STATUS: u16 = 400;
const RESERVED_TAG_KEY_MESSAGE: &str =
    "Invalid tag key. Customers cannot set tag keys starting with aws: (case insensitive)";

/// The refusal the ARN-addressed lookup answers for an ARN naming no policy, and
/// its status (see `arn_not_found_refusal_class`): the class the request reaches
/// once the key list has passed.
const NOT_FOUND_EXCEPTION: &str = "NotFoundException";
const NOT_FOUND_STATUS: u16 = 404;

/// The status a served `UntagResource` answers (`OPERATIONS.md`).
const UNTAG_RESOURCE_STATUS: u16 = 200;

/// One emulator: a router carrying only this service, over one shared engine.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(engine));
    router
}

/// What the emulator answered: the status, the `x-amzn-errortype` header and the
/// JSON body.
#[derive(Debug)]
struct Answer {
    status: u16,
    error_type: String,
    body: Value,
}

impl Answer {
    /// The error shape this answer names, as a restJson1 client resolves it: the
    /// `x-amzn-errortype` header, falling back to the body's `__type`, with any
    /// `namespace#` prefix stripped.
    fn error_shape(&self) -> &str {
        let named = if self.error_type.is_empty() {
            self.body["__type"].as_str().unwrap_or_default()
        } else {
            self.error_type.as_str()
        };
        named.rsplit('#').next().unwrap_or_default()
    }
}

/// A SigV4 credential scope naming this service in `REGION`; it is what routes a
/// request to dlm.
fn signed_for(region: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{region}/dlm/aws4_request, \
         SignedHeaders=host, Signature=abc"
    )
}

async fn call(router: &MultiServiceRouter, method: &str, uri: &str, body: Option<Value>) -> Answer {
    let payload = body.map(|value| value.to_string()).unwrap_or_default();
    let mut builder = ::http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", format!("dlm.{REGION}.amazonaws.com"))
        .header("authorization", signed_for(REGION));
    if !payload.is_empty() {
        builder = builder.header("content-type", "application/json");
    }
    let request = builder
        .body(Bytes::from(payload))
        .expect("the test request is well formed");

    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let error_type = response
        .headers()
        .get("x-amzn-errortype")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_string();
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
    Answer {
        status,
        error_type,
        body,
    }
}

/// `/tags/{ResourceArn}` for `arn`. The label is a single path segment, so the
/// ARN's `/` is percent-encoded.
fn tags_uri(arn: &str) -> String {
    format!("/tags/{}", arn.replace('/', "%2F"))
}

/// Percent-encode one tag key for the query string: a URI carries ASCII only, and
/// a tag key is arbitrary text, so every byte outside the unreserved set is
/// escaped. The reserved prefix's own bytes (`a`, `w`, `s`, `:`) survive it, so a
/// key under the prefix still reaches the handler as one.
fn encoded(key: &str) -> String {
    let mut encoded = String::new();
    for byte in key.as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~' | b':') {
            encoded.push(char::from(*byte));
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

/// `DELETE /tags/{arn}?tagKeys=...` naming `keys`, one query entry each.
fn untag_uri(arn: &str, keys: &[&str]) -> String {
    let query = keys
        .iter()
        .map(|key| format!("tagKeys={}", encoded(key)))
        .collect::<Vec<_>>()
        .join("&");
    format!("{}?{query}", tags_uri(arn))
}

/// The role every policy here names: one this account may pass.
fn role_arn() -> String {
    format!(
        "arn:aws:iam::{}:role/AWSDataLifecycleManagerDefaultRole",
        engine::emulator_account_id()
    )
}

/// A well-formed `CreateLifecyclePolicy` request carrying `tags`, as a client
/// sends it.
fn create_request(description: &str, tags: Value) -> Value {
    json!({
        "ExecutionRoleArn": role_arn(),
        "Description": description,
        "State": "ENABLED",
        "Tags": tags,
        "PolicyDetails": {
            "PolicyType": "EBS_SNAPSHOT_MANAGEMENT",
            "ResourceTypes": ["VOLUME"],
            "TargetTags": [{"Key": "backup", "Value": "daily"}],
            "Schedules": [{
                "Name": "Daily",
                "CreateRule": {"Interval": 24, "IntervalUnit": "HOURS", "Times": ["03:00"]},
                "RetainRule": {"Count": 1},
            }],
        },
    })
}

/// Create one policy holding `tags`, answering its id and its stored `PolicyArn`.
async fn created_policy(
    router: &MultiServiceRouter,
    description: &str,
    tags: Value,
) -> (String, String) {
    let created = call(
        router,
        "POST",
        "/policies",
        Some(create_request(description, tags)),
    )
    .await;
    assert_eq!(
        created.status, 200,
        "case {description:?}: the subject policy must be created, got {} with {:?}",
        created.status, created.body
    );
    let id = created.body["PolicyId"]
        .as_str()
        .unwrap_or_else(|| {
            panic!(
                "case {description:?}: a create must report a PolicyId, got {:?}",
                created.body
            )
        })
        .to_string();
    let arn = read_policy(router, &id).await["PolicyArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {description:?}: a policy must report its ARN"))
        .to_string();
    (id, arn)
}

/// The policy `GetLifecyclePolicy` reports for `id`.
async fn read_policy(router: &MultiServiceRouter, id: &str) -> Value {
    let read = call(router, "GET", &format!("/policies/{id}"), None).await;
    assert_eq!(
        read.status, 200,
        "case {id:?}: the policy must be readable, got {} with {:?}",
        read.status, read.body
    );
    read.body["Policy"].clone()
}

/// Assert `answer` is the malformed-input refusal: the status and error type that
/// class carries, the reason in its lowercase `message` member, and none of the
/// members a modelled error of this service would have brought with it.
fn assert_reserved_tag_key_refused(case: &str, answer: &Answer) {
    assert_eq!(
        answer.status, BAD_REQUEST_STATUS,
        "case {case:?}: expected HTTP {BAD_REQUEST_STATUS}, got {} with {:?}",
        answer.status, answer.body
    );
    assert_eq!(
        answer.error_shape(),
        BAD_REQUEST_EXCEPTION,
        "case {case:?}: expected the error type {BAD_REQUEST_EXCEPTION}, got {:?} with {:?}",
        answer.error_type,
        answer.body
    );
    assert_eq!(
        answer.body["message"],
        json!(RESERVED_TAG_KEY_MESSAGE),
        "case {case:?}: expected the message {RESERVED_TAG_KEY_MESSAGE:?}, got {:?}",
        answer.body
    );
    assert_eq!(
        answer.body["Message"],
        Value::Null,
        "case {case:?}: this class states its reason in the lowercase member only, got {:?}",
        answer.body
    );
    assert_eq!(
        answer.body["Code"],
        Value::Null,
        "case {case:?}: this class declares no Code member, got {:?}",
        answer.body
    );
}

/// The key lists a reserved key makes malformed, differing along the case of the
/// prefix, what follows it, how many keys the list carries and where the reserved
/// one sits among them.
fn refused_key_lists() -> Vec<(&'static str, Vec<&'static str>)> {
    vec![
        ("the prefix as a client sends it", vec!["aws:reserved"]),
        ("the prefix upper-cased", vec!["AWS:reserved"]),
        ("the prefix mixed-cased", vec!["Aws:Reserved"]),
        ("the prefix with one letter cased apart", vec!["aWs:reserved"]),
        ("the prefix and nothing after it", vec!["aws:"]),
        // A tag key is arbitrary text after the four ASCII bytes of the prefix.
        ("the prefix before a multi-byte suffix", vec!["aws:ключ"]),
        (
            "the prefix before a long suffix",
            vec!["aws:a-very-long-suffix-for-one-key"],
        ),
        // One reserved key among keys that are allowed: the request is refused
        // whole, so the allowed keys beside it are not removed either.
        (
            "a reserved key first, among allowed ones",
            vec!["aws:reserved", "team", "env"],
        ),
        (
            "a reserved key last, among allowed ones",
            vec!["team", "env", "AwS:reserved"],
        ),
        (
            "a reserved key between allowed ones",
            vec!["team", "aws:reserved", "env"],
        ),
        ("two reserved keys and nothing else", vec!["aws:one", "AWS:two"]),
    ]
}

/// RULE — a key under the reserved prefix makes an `UntagResource` request
/// malformed input, whatever its case and whatever else the list names; nothing
/// is removed and the policy is not stamped as modified.
#[tokio::test]
async fn a_reserved_tag_key_is_refused_by_untag_resource() {
    let router = emulator();
    let (subject, arn) = created_policy(
        &router,
        "the untag subject",
        json!({"team": "backups", "env": "prod"}),
    )
    .await;
    let before = read_policy(&router, &subject).await;

    for (case, keys) in refused_key_lists() {
        let answer = call(&router, "DELETE", &untag_uri(&arn, &keys), None).await;
        assert_reserved_tag_key_refused(case, &answer);

        let after = read_policy(&router, &subject).await;
        assert_eq!(
            after["Tags"], before["Tags"],
            "case {case:?}: a refused untag call removes nothing, so the tags must still be \
             {:?}, got {:?}",
            before["Tags"], after["Tags"]
        );
        assert_eq!(
            after["DateModified"], before["DateModified"],
            "case {case:?}: a refused untag call modifies nothing, so DateModified must still \
             be {:?}, got {:?}",
            before["DateModified"], after["DateModified"]
        );
    }
}

/// RULE, the other half — reserved means the key BEGINS with the prefix, so a key
/// that merely looks reserved is removed as any other key is, and the call is
/// served.
///
/// The rows differ along WHERE the look-alike text sits in the key and along the
/// key's encoding: the keys whose fourth byte falls inside a multi-byte character
/// are what makes deciding the prefix on bytes an answer rather than a panic.
#[tokio::test]
async fn a_key_that_only_looks_reserved_is_removed() {
    let router = emulator();
    // (case, the key the policy holds and the request names)
    let allowed: Vec<(&str, &str)> = vec![
        ("a key beginning with aws but no colon", "awsome"),
        ("a key with the prefix in the middle", "team:aws:owned"),
        ("a key beginning with another prefix", "myaws:key"),
        ("a key whose fourth byte is a continuation byte", "awsé"),
        ("a key of multi-byte characters only", "日本語"),
        ("a key shorter than the prefix", "a"),
    ];

    for (index, (case, key)) in allowed.iter().enumerate() {
        // `PolicyDescription` is `^[0-9A-Za-z _-]+$`, so the row is named by its
        // index rather than by the key under test.
        let (subject, arn) = created_policy(
            &router,
            &format!("the untag look-alike subject {index}"),
            json!({*key: "value", "team": "backups"}),
        )
        .await;
        let answer = call(&router, "DELETE", &untag_uri(&arn, &[key]), None).await;
        assert_eq!(
            answer.status, UNTAG_RESOURCE_STATUS,
            "case {case:?}: expected HTTP {UNTAG_RESOURCE_STATUS} from UntagResource, got {} \
             with {:?}",
            answer.status, answer.body
        );

        let tags = read_policy(&router, &subject).await["Tags"].clone();
        assert_eq!(
            tags[*key],
            Value::Null,
            "case {case:?}: the key named must be gone, got {tags:?}"
        );
        assert_eq!(
            tags["team"],
            json!("backups"),
            "case {case:?}: the key the request did not name must still be held, got {tags:?}"
        );
    }
}

/// RULE, the ordering it implies — the reservation is about the key the request
/// CARRIES, so it is answered before the ARN is resolved: a reserved key on an
/// ARN that names no policy is still the malformed-input refusal, while the same
/// ARN with allowed keys reaches the resolution.
#[tokio::test]
async fn the_key_is_refused_before_the_arn_is_resolved() {
    let router = emulator();
    let unresolvable = format!(
        "arn:aws:dlm:{REGION}:{}:policy/policy-ffffffffffffffff",
        engine::emulator_account_id()
    );

    let refused = call(
        &router,
        "DELETE",
        &untag_uri(&unresolvable, &["aws:reserved"]),
        None,
    )
    .await;
    assert_reserved_tag_key_refused("a reserved key on an unresolvable ARN", &refused);

    let resolved = call(&router, "DELETE", &untag_uri(&unresolvable, &["team"]), None).await;
    assert_eq!(
        resolved.status, NOT_FOUND_STATUS,
        "case {:?}: expected HTTP {NOT_FOUND_STATUS}, got {} with {:?}",
        "an allowed key on an unresolvable ARN", resolved.status, resolved.body
    );
    assert_eq!(
        resolved.error_shape(),
        NOT_FOUND_EXCEPTION,
        "case {:?}: expected {NOT_FOUND_EXCEPTION}, got {:?} with {:?}",
        "an allowed key on an unresolvable ARN",
        resolved.error_type,
        resolved.body
    );
}
