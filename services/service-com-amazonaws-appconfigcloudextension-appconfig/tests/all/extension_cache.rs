// SPDX-License-Identifier: CC0-1.0

//! What the two reads of the Extension's local cache serve, and what they leave behind.
//!
//! The rules under test, none of which is about any one seeded entry:
//!
//! * `GetConfiguration` answers from the cache entry the request's (application,
//!   environment, configuration) triple keys: its `content`, its `contentType`, and its
//!   `versionLabel` only when the entry carries one.
//! * `revision` is "A value that changes whenever the served content changes", so it is
//!   the same for repeated reads of an unchanged entry, the same when something OTHER
//!   than the content changes, and different once the content does.
//! * A triple the cache holds nothing for is the modelled `ValidationException` (HTTP
//!   400) with `reason` `FIELD_VALIDATION_FAILED` and a `semanticError` whose `problem`
//!   is `RESOURCE_NOT_FOUND` — not content invented for the occasion.
//! * Both operations are `@readonly`: no number of reads, of either one, changes
//!   anything a later caller sees.
//!
//! Every case drives the real awsJson1_1 request path (`POST /` with `X-Amz-Target:
//! AppConfig.<Operation>`, this crate's `OPERATIONS.md`, "Wire protocol") through
//! `MultiServiceRouter::dispatch`, so what is asserted is what a client sees. The cache
//! itself is filled through the state API, which is what the Extension's background poll
//! of AWS AppConfig writes through: this service models no operation that writes.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_appconfigcloudextension_appconfig::ops::types::{
    FlagAttributeValue, VALIDATION_EXCEPTION_REASON_VALUES,
};
use service_com_amazonaws_appconfigcloudextension_appconfig::state::{
    service_state, CacheKey, CachedConfiguration, CachedFlag, CachedVariant, VariantRule,
    JSON_CONTENT_TYPE,
};

/// The `X-Amz-Target` prefix of this service (`OPERATIONS.md`, "Wire protocol").
pub(crate) const TARGET_PREFIX: &str = "AppConfig";

/// This service's SigV4 signing name, which is the routing key the framework resolves a
/// request by (`OPERATIONS.md`, "Wire protocol").
const SIGNING_NAME: &str = "appconfig";

/// One response, as a client sees it.
pub(crate) struct Reply {
    pub(crate) status: u16,
    pub(crate) body: Value,
}

impl Reply {
    /// The wire error code of an error response (`__type`, possibly
    /// namespace-qualified).
    pub(crate) fn error_code(&self) -> String {
        self.body["__type"]
            .as_str()
            .unwrap_or("<no __type>")
            .rsplit('#')
            .next()
            .unwrap_or_default()
            .to_string()
    }

    /// The `content` blob, decoded from the base64 the protocol carries a blob as.
    pub(crate) fn content(&self) -> Vec<u8> {
        let encoded = self.body["content"]
            .as_str()
            .unwrap_or_else(|| panic!("expected a content blob, got {}", self.body));
        ::aws_smithy_types::base64::decode(encoded)
            .unwrap_or_else(|error| panic!("content must be base64: {error}: {encoded}"))
    }

    /// The `content` blob parsed as a JSON document.
    pub(crate) fn document(&self) -> Value {
        let bytes = self.content();
        serde_json::from_slice(&bytes).unwrap_or_else(|error| {
            panic!(
                "expected a JSON document, got {:?} ({error})",
                String::from_utf8_lossy(&bytes)
            )
        })
    }

    /// A member of the response body as text, or the empty string when absent.
    pub(crate) fn text(&self, member: &str) -> String {
        self.body[member].as_str().unwrap_or_default().to_string()
    }
}

/// A router serving only this service, over one shared engine, plus the engine itself so
/// a test can fill the cache the way the Extension's poll does.
pub(crate) struct Emulator {
    router: MultiServiceRouter,
    engine: Arc<engine::InMemoryEngine>,
}

impl Emulator {
    /// An emulator with an empty cache.
    pub(crate) fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // Pin the harness independent of the process-wide switch: these tests exercise
        // the operations, not SigV4 verification.
        router.set_request_authentication(false);
        router.register_service(
            service_com_amazonaws_appconfigcloudextension_appconfig::EmulatedService::new(
                Arc::clone(&engine),
            ),
        );
        Self { router, engine }
    }

    /// Put `configuration` into the Extension's cache under `key`, as its background
    /// poll of AWS AppConfig does.
    pub(crate) fn cache(&self, key: CacheKey, configuration: CachedConfiguration) {
        service_state(&*self.engine)
            .expect("the extension cache is reachable from the shared in-memory engine")
            .lock()
            .put_configuration(key, configuration);
    }

    /// Everything the cache holds, as comparable text: one line per triple, in triple
    /// order, carrying what both reads are computed from. Two snapshots that differ
    /// anywhere mean a read changed the store.
    pub(crate) fn snapshot(&self) -> Vec<String> {
        let state = service_state(&*self.engine)
            .expect("the extension cache is reachable from the shared in-memory engine");
        let store = state.lock();
        let mut keys: Vec<&CacheKey> = store.cached_triples().collect();
        keys.sort();
        keys.iter()
            .map(|key| {
                let entry = store
                    .configuration(key)
                    .expect("a triple the cache lists holds a configuration");
                format!(
                    "{}/{}/{} type={} label={:?} revision={} flags={:?} content={}",
                    key.application,
                    key.environment,
                    key.configuration,
                    entry.content_type(),
                    entry.version_label(),
                    entry.revision(),
                    entry.flag_keys(),
                    ::aws_smithy_types::base64::encode(entry.content()),
                )
            })
            .collect()
    }

    /// Call one operation over the wire, at the root path.
    pub(crate) async fn call(&self, operation: &str, body: &Value) -> Reply {
        self.call_at("/", operation, body).await
    }

    /// Call one operation over the wire at `path`.
    pub(crate) async fn call_at(&self, path: &str, operation: &str, body: &Value) -> Reply {
        let request = http::Request::builder()
            .method("POST")
            .uri(format!(
                "https://appconfigcloudextension.us-east-1.amazonaws.com{path}"
            ))
            .header("content-type", "application/x-amz-json-1.1")
            .header("x-amz-target", format!("{TARGET_PREFIX}.{operation}"))
            .header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 \
                     Credential=AKIDEMULATORTEST/20260101/us-east-1/{SIGNING_NAME}/aws4_request, \
                     SignedHeaders=host;x-amz-target, Signature=0"
                ),
            )
            .body(bytes::Bytes::from(
                serde_json::to_vec(body).expect("the request body serializes"),
            ))
            .expect("a valid request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let bytes = response.into_body();
        let body = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap_or_else(|error| {
                panic!(
                    "{operation} answered {status} with a body that is not JSON: {error}: {}",
                    String::from_utf8_lossy(&bytes)
                )
            })
        };
        Reply { status, body }
    }

    /// Call `GetConfiguration` for one triple.
    pub(crate) async fn get_configuration(&self, key: &CacheKey) -> Reply {
        self.call("GetConfiguration", &triple(key)).await
    }
}

/// The request body of a read, as the three identifiers the model names them by.
pub(crate) fn triple(key: &CacheKey) -> Value {
    json!({
        "application": key.application,
        "environment": key.environment,
        "configuration": key.configuration,
    })
}

/// The triple every case here seeds under.
pub(crate) fn seeded_key() -> CacheKey {
    CacheKey::new("my-app", "prod", "my-flags")
}

/// What a case expects `content` to be: exact bytes, or a JSON document whose key order
/// is not part of the contract.
enum ExpectedContent {
    Bytes(Vec<u8>),
    Document(Value),
}

/// One cached entry and what a read of it owes.
struct ConfigurationCase {
    name: &'static str,
    seeded: CachedConfiguration,
    content: ExpectedContent,
    content_type: &'static str,
    version_label: Option<&'static str>,
}

/// A feature flag profile used by several cases: one flag on with attribute values, one
/// off that was authored WITH attribute values, one on with none.
pub(crate) fn flag_profile() -> CachedConfiguration {
    CachedConfiguration::feature_flags([
        CachedFlag::new("enable_checkout")
            .enabled(true)
            .with_attribute("discount", FlagAttributeValue::Number(10.0)),
        CachedFlag::new("legacy_banner")
            .enabled(false)
            .with_attribute("label", FlagAttributeValue::String("old".to_string())),
        CachedFlag::new("new_search").enabled(true),
    ])
}

/// Rows differ along what the rules generalise over: what the profile holds (raw bytes
/// or flags), the media type, whether the version carries a label, the size and the
/// BYTES of the content (text, empty, and every byte value, which no text encoding
/// survives), and how many flags the profile configures.
fn configuration_cases() -> Vec<ConfigurationCase> {
    let every_byte: Vec<u8> = (0u8..=255).collect();
    vec![
        ConfigurationCase {
            name: "a freeform JSON configuration with a version label",
            seeded: CachedConfiguration::freeform(JSON_CONTENT_TYPE, br#"{"limit":7}"#.to_vec())
                .with_version_label("v1"),
            content: ExpectedContent::Bytes(br#"{"limit":7}"#.to_vec()),
            content_type: JSON_CONTENT_TYPE,
            version_label: Some("v1"),
        },
        ConfigurationCase {
            name: "a freeform text configuration with no version label",
            seeded: CachedConfiguration::freeform("text/plain", b"limit = 7\n".to_vec()),
            content: ExpectedContent::Bytes(b"limit = 7\n".to_vec()),
            content_type: "text/plain",
            version_label: None,
        },
        ConfigurationCase {
            name: "a freeform configuration of every byte value",
            seeded: CachedConfiguration::freeform(
                "application/octet-stream",
                every_byte.clone(),
            )
            .with_version_label("binary-3"),
            content: ExpectedContent::Bytes(every_byte),
            content_type: "application/octet-stream",
            version_label: Some("binary-3"),
        },
        ConfigurationCase {
            name: "a freeform configuration with no content at all",
            seeded: CachedConfiguration::freeform("text/plain", Vec::new()),
            content: ExpectedContent::Bytes(Vec::new()),
            content_type: "text/plain",
            version_label: None,
        },
        ConfigurationCase {
            name: "a feature flag profile of three flags",
            seeded: flag_profile().with_version_label("flags-7"),
            // The flags rendered without request context: a flag that is on carries its
            // attribute values, and one that is off carries nothing but its switch.
            content: ExpectedContent::Document(json!({
                "enable_checkout": {"enabled": true, "discount": 10.0},
                "legacy_banner": {"enabled": false},
                "new_search": {"enabled": true},
            })),
            content_type: JSON_CONTENT_TYPE,
            version_label: Some("flags-7"),
        },
        ConfigurationCase {
            name: "a feature flag profile that configures no flag",
            seeded: CachedConfiguration::feature_flags([]),
            content: ExpectedContent::Document(json!({})),
            content_type: JSON_CONTENT_TYPE,
            version_label: None,
        },
    ]
}

/// Assert `reply` serves `case`, and hand back the revision it reported.
fn assert_serves(case: &ConfigurationCase, reply: &Reply) -> String {
    let name = case.name;
    assert_eq!(
        reply.status, 200,
        "case {name}: expected 200, got {} body {}",
        reply.status, reply.body
    );
    assert_eq!(
        reply.text("contentType"),
        case.content_type,
        "case {name}: expected contentType {}, got {}",
        case.content_type,
        reply.body
    );
    match &case.content {
        ExpectedContent::Bytes(expected) => assert_eq!(
            reply.content(),
            *expected,
            "case {name}: expected the seeded bytes, got {:?}",
            reply.content()
        ),
        ExpectedContent::Document(expected) => assert_eq!(
            reply.document(),
            *expected,
            "case {name}: expected the document {expected}, got {}",
            reply.document()
        ),
    }
    match case.version_label {
        Some(label) => assert_eq!(
            reply.body["versionLabel"],
            json!(label),
            "case {name}: expected versionLabel {label}, got {}",
            reply.body
        ),
        None => assert!(
            reply.body.get("versionLabel").is_none()
                || reply.body["versionLabel"] == Value::Null,
            "case {name}: a version with no label reports no versionLabel, got {}",
            reply.body
        ),
    }
    let revision = reply.text("revision");
    assert!(
        !revision.is_empty(),
        "case {name}: revision is @required, got {}",
        reply.body
    );
    revision
}

/// Every member of the cache entry is read out of it, and two reads of an unchanged
/// entry answer identically — content and revision included.
#[tokio::test]
async fn get_configuration_serves_the_cached_entry() {
    for case in configuration_cases() {
        let name = case.name;
        let emulator = Emulator::new();
        let key = seeded_key();
        emulator.cache(key.clone(), case.seeded.clone());

        let first = emulator.get_configuration(&key).await;
        let revision = assert_serves(&case, &first);

        let second = emulator.get_configuration(&key).await;
        let again = assert_serves(&case, &second);
        assert_eq!(
            revision, again,
            "case {name}: repeated reads of an unchanged entry must report one revision, \
             got {revision} then {again}"
        );
        assert_eq!(
            first.content(),
            second.content(),
            "case {name}: repeated reads of an unchanged entry must serve one content"
        );
    }
}

/// What a reseed of the cache does to the revision: it changes when the SERVED CONTENT
/// changes, and only then.
#[tokio::test]
async fn the_revision_follows_the_served_content() {
    // `(case, entry, whether the content differs from the row before it)`.
    #[allow(clippy::type_complexity)]
    let steps: Vec<(&str, CachedConfiguration, bool)> = vec![
        (
            "the first poll",
            CachedConfiguration::freeform(JSON_CONTENT_TYPE, br#"{"limit":7}"#.to_vec())
                .with_version_label("v1"),
            true,
        ),
        (
            "a re-poll that found the same content",
            CachedConfiguration::freeform(JSON_CONTENT_TYPE, br#"{"limit":7}"#.to_vec())
                .with_version_label("v1"),
            false,
        ),
        (
            "a re-poll that found only a new version label",
            CachedConfiguration::freeform(JSON_CONTENT_TYPE, br#"{"limit":7}"#.to_vec())
                .with_version_label("v2"),
            false,
        ),
        (
            "a re-poll that found one byte of the content changed",
            CachedConfiguration::freeform(JSON_CONTENT_TYPE, br#"{"limit":8}"#.to_vec())
                .with_version_label("v2"),
            true,
        ),
        (
            "a re-poll that found longer content",
            CachedConfiguration::freeform(
                JSON_CONTENT_TYPE,
                br#"{"limit":8,"mode":"shadow"}"#.to_vec(),
            ),
            true,
        ),
        (
            "a re-poll that found a flag profile",
            flag_profile(),
            true,
        ),
        (
            "a re-poll that found the same flags",
            flag_profile(),
            false,
        ),
        (
            "a re-poll that flipped one flag",
            CachedConfiguration::feature_flags([
                CachedFlag::new("enable_checkout")
                    .enabled(true)
                    .with_attribute("discount", FlagAttributeValue::Number(10.0)),
                CachedFlag::new("legacy_banner")
                    .enabled(true)
                    .with_attribute("label", FlagAttributeValue::String("old".to_string())),
                CachedFlag::new("new_search").enabled(true),
            ]),
            true,
        ),
        (
            "a re-poll that found an empty configuration",
            CachedConfiguration::freeform(JSON_CONTENT_TYPE, Vec::new()),
            true,
        ),
    ];

    let emulator = Emulator::new();
    let key = seeded_key();
    let mut walk: Vec<(&str, String, Vec<u8>)> = Vec::new();

    for (case, entry, content_differs) in steps {
        emulator.cache(key.clone(), entry);
        let reply = emulator.get_configuration(&key).await;
        assert_eq!(
            reply.status, 200,
            "case {case}: expected 200, got {} body {}",
            reply.status, reply.body
        );
        let revision = reply.text("revision");
        let content = reply.content();
        if let Some((_, last_revision, last_content)) = walk.last() {
            assert_eq!(
                content != *last_content,
                content_differs,
                "case {case}: the served content must {} the previous one, got {:?}",
                if content_differs {
                    "differ from"
                } else {
                    "equal"
                },
                String::from_utf8_lossy(&content)
            );
            if content_differs {
                assert_ne!(
                    revision, *last_revision,
                    "case {case}: content changed, so revision must change, got {revision} twice"
                );
            } else {
                assert_eq!(
                    revision, *last_revision,
                    "case {case}: the served content is unchanged, so revision must be \
                     unchanged, got {last_revision} then {revision}"
                );
            }
        }
        walk.push((case, revision, content));
    }

    // Over the whole walk, revision is a function OF the content: two reads agree on the
    // revision exactly when they served the same bytes.
    for (case, revision, content) in &walk {
        for (other, other_revision, other_content) in &walk {
            assert_eq!(
                revision == other_revision,
                content == other_content,
                "case {case} vs {other}: revision must agree exactly when the served \
                 content does, got {revision} and {other_revision}"
            );
        }
    }
}

/// A triple the cache holds nothing for is refused by BOTH reads, with the modelled
/// `ValidationException` naming what could not be resolved.
#[tokio::test]
async fn an_unseeded_triple_is_refused_by_both_reads() {
    let seeded = seeded_key();
    // Rows differ along WHICH identifier does not resolve, including one that differs
    // from a seeded identifier only in case: an identifier is matched as sent, not
    // case-folded.
    let cases: Vec<(&str, CacheKey)> = vec![
        (
            "an unknown application",
            CacheKey::new("nope", &seeded.environment, &seeded.configuration),
        ),
        (
            "an unknown environment",
            CacheKey::new(&seeded.application, "staging", &seeded.configuration),
        ),
        (
            "an unknown configuration profile",
            CacheKey::new(&seeded.application, &seeded.environment, "other-flags"),
        ),
        (
            "an application that differs only in case",
            CacheKey::new("My-App", &seeded.environment, &seeded.configuration),
        ),
        (
            "no identifier that resolves",
            CacheKey::new("nope", "staging", "other-flags"),
        ),
    ];

    for (case, key) in cases {
        let emulator = Emulator::new();
        emulator.cache(seeded.clone(), flag_profile().with_version_label("v1"));

        for operation in ["GetConfiguration", "GetFlag"] {
            let mut body = triple(&key);
            if operation == "GetFlag" {
                body["flag"] = json!("enable_checkout");
            }
            let reply = emulator.call(operation, &body).await;
            assert_eq!(
                reply.status, 400,
                "case {case} ({operation}): expected 400, got {} body {}",
                reply.status, reply.body
            );
            assert_eq!(
                reply.error_code(),
                "ValidationException",
                "case {case} ({operation}): expected ValidationException, got {}",
                reply.body
            );
            assert_eq!(
                reply.text("reason"),
                "FIELD_VALIDATION_FAILED",
                "case {case} ({operation}): expected the field-validation reason, got {}",
                reply.body
            );
            assert!(
                VALIDATION_EXCEPTION_REASON_VALUES.contains(&reply.text("reason").as_str()),
                "case {case} ({operation}): the reason must be one the model declares \
                 ({VALIDATION_EXCEPTION_REASON_VALUES:?}), got {}",
                reply.body
            );
            let semantic = &reply.body["errors"][0]["semanticError"];
            assert_eq!(
                semantic["problem"],
                json!("RESOURCE_NOT_FOUND"),
                "case {case} ({operation}): expected a RESOURCE_NOT_FOUND semantic error, \
                 got {}",
                reply.body
            );
            assert_eq!(
                semantic["item"],
                json!("configuration"),
                "case {case} ({operation}): the problem is about the configuration member, \
                 got {}",
                reply.body
            );
            assert_eq!(
                semantic["value"],
                json!(key.configuration),
                "case {case} ({operation}): expected the configuration sent, got {}",
                reply.body
            );
            let message = reply.text("message");
            for identifier in [&key.application, &key.environment, &key.configuration] {
                assert!(
                    message.contains(identifier.as_str()),
                    "case {case} ({operation}): the message must name the identifiers the \
                     request sent, got {message:?}"
                );
            }
            assert!(
                reply.body.get("content").is_none(),
                "case {case} ({operation}): a miss must serve no content, got {}",
                reply.body
            );
        }
    }
}

/// Neither read changes anything: after every read this suite can make, of hits and
/// misses alike, the cache is exactly what it was.
#[tokio::test]
async fn neither_read_changes_the_cache() {
    let emulator = Emulator::new();
    let flags = seeded_key();
    let freeform = CacheKey::new("my-app", "prod", "limits");
    emulator.cache(flags.clone(), flag_profile().with_version_label("v1"));
    emulator.cache(
        freeform.clone(),
        CachedConfiguration::freeform("text/plain", b"limit = 7\n".to_vec()),
    );
    // A flag with variants, so the reads below exercise rule evaluation too.
    let varied = CacheKey::new("my-app", "prod", "tiered");
    emulator.cache(
        varied.clone(),
        CachedConfiguration::feature_flags([CachedFlag::new("tiered_banner")
            .enabled(false)
            .with_variant(
                CachedVariant::new("beta", VariantRule::equals("tier", "beta"))
                    .enabled(true)
                    .with_attribute("discount", FlagAttributeValue::Number(10.0)),
            )]),
    );

    let before = emulator.snapshot();
    assert_eq!(
        before.len(),
        3,
        "the three seeded triples must be in the cache, got {before:?}"
    );

    // Two passes, so a read that only changed the store on its FIRST call is caught too.
    for pass in 1..=2 {
        for key in [&flags, &freeform, &varied, &CacheKey::new("nope", "nope", "nope")] {
            emulator.get_configuration(key).await;
            for flag in ["enable_checkout", "tiered_banner", "missing_flag"] {
                let mut body = triple(key);
                body["flag"] = json!(flag);
                emulator.call("GetFlag", &body).await;
                body["context"] = json!({"tier": "beta"});
                emulator.call("GetFlag", &body).await;
            }
        }
        let after = emulator.snapshot();
        assert_eq!(
            after, before,
            "pass {pass}: both operations are @readonly, so the cache must be unchanged"
        );
    }
}

/// Every URI a client of this service addresses reaches it.
///
/// The protocol is `awsJson1_1`, which names the operation in `X-Amz-Target` rather than
/// in the URI, and the model's own endpoint rules resolve this service's endpoint with the
/// path `/appconfig` — so a client built from the model posts there, and one pointed at
/// the emulator's root posts to `/`. Both are the same operation on the same cache.
#[tokio::test]
async fn both_uris_a_client_addresses_reach_the_service() {
    let emulator = Emulator::new();
    let key = seeded_key();
    emulator.cache(
        key.clone(),
        CachedConfiguration::freeform("text/plain", b"limit = 7\n".to_vec())
            .with_version_label("v1"),
    );

    // Rows differ along the path a client addresses: the root path and the path the
    // model's endpoint rules publish, with and without a trailing slash.
    for path in ["/", "/appconfig", "/appconfig/"] {
        let reply = emulator
            .call_at(path, "GetConfiguration", &triple(&key))
            .await;
        assert_eq!(
            reply.status, 200,
            "case {path}: the service must serve its own endpoint path, got {} body {}",
            reply.status, reply.body
        );
        assert_eq!(
            reply.content(),
            b"limit = 7\n".to_vec(),
            "case {path}: expected the cached content, got {:?}",
            reply.content()
        );
    }
}
