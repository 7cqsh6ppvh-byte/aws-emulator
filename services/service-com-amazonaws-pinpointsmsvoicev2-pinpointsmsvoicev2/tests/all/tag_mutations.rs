// SPDX-License-Identifier: CC0-1.0

//! The TAG plane of this service, end to end over the wire: what a tag write does to the
//! tag set a later read reports.
//!
//! Every request goes through [`MultiServiceRouter::dispatch`] as `awsJson1_0` — `POST /`
//! with `X-Amz-Target: PinpointSMSVoiceV2.<Op>` — so these tests exercise routing,
//! deserialization, constraint validation, the handler and serialization, exactly as a real
//! SDK client would reach them.
//!
//! The rule under test: **a resource's tags are kept ON the resource its ARN names and tag
//! keys are unique per resource, so after a tag write the reported set is the set it held
//! unioned with the written tags (a written key taking the written value), after a tag
//! removal it is the set it held minus the named keys, and a key the resource does not carry
//! removes nothing.** The rows of the table differ along what that rule generalises over:
//! which KIND of resource carries the tags (six of the model's `ResourceType` values,
//! caller-named and service-identified), how many tags it was created with (none, one, two),
//! whether the write adds new keys, overwrites a held key or writes a key it already holds
//! with the same value, and whether the removal names a held key, a key it does not carry,
//! or every key it has.
//!
//! The bound is pinned on its own: a resource holds at most as many tags as a read can
//! report, so the suite writes up TO that bound, one past it, and over a key already held
//! while sitting at it.
//!
//! Its harness is this suite's own: the sibling suites' helpers are private to their
//! modules, and a test target shares nothing it does not export.

use std::sync::Arc;

use service_com_amazonaws_pinpointsmsvoicev2_pinpointsmsvoicev2 as sms_voice;
use smithy_server_runtime::MultiServiceRouter;

/// The region these tests sign for, so the ARNs under assertion are not the default one.
const REGION: &str = "eu-west-1";

/// One emulator: the shared engine plus a router with only this service mounted.
struct Emulator {
    router: MultiServiceRouter,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // These tests assert behaviour, not signatures; the emulator verifies signatures
        // itself and a service never checks them.
        router.set_request_authentication(false);
        router.register_service(sms_voice::EmulatedService::new(engine));
        Self { router }
    }

    /// Call one operation and answer `(http status, parsed JSON body)`.
    async fn call(&self, operation: &str, body: serde_json::Value) -> (u16, serde_json::Value) {
        let request = http::Request::builder()
            .method("POST")
            .uri("/")
            .header("content-type", "application/x-amz-json-1.0")
            .header("x-amz-target", format!("PinpointSMSVoiceV2.{operation}"))
            // The SigV4 credential scope is what routes the request to this service and
            // what names the region its ARNs carry.
            .header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/sms-voice/aws4_request, \
                     SignedHeaders=host;x-amz-date, Signature=0123456789abcdef"
                ),
            )
            .body(bytes::Bytes::from(
                serde_json::to_vec(&body).expect("the request body serializes"),
            ))
            .expect("a valid request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let parsed = if response.body().is_empty() {
            serde_json::Value::Null
        } else {
            serde_json::from_slice(response.body()).unwrap_or(serde_json::Value::Null)
        };
        (status, parsed)
    }

    /// Call one operation and require HTTP 200, reporting the body when it is not.
    async fn ok(&self, operation: &str, body: serde_json::Value) -> serde_json::Value {
        let (status, parsed) = self.call(operation, body).await;
        assert_eq!(
            status, 200,
            "{operation}: expected HTTP 200, got {status} with {parsed}"
        );
        parsed
    }

    /// The tags `ListTagsForResource` reports for one ARN, key-ordered.
    async fn tags(&self, resource_arn: &str) -> Vec<(String, String)> {
        let reported = self
            .ok(
                "ListTagsForResource",
                serde_json::json!({"ResourceArn": resource_arn}),
            )
            .await;
        assert_eq!(
            member(&reported, "ResourceArn"),
            resource_arn,
            "ListTagsForResource must answer the ARN it was asked about, got {reported}"
        );
        tags_of(&reported)
    }
}

/// The wire error code of a failed call (`__type`, with any namespace prefix dropped).
fn error_code(body: &serde_json::Value) -> String {
    let raw = body
        .get("__type")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("<no __type>");
    raw.rsplit('#').next().unwrap_or(raw).to_string()
}

/// One string member of a body, or a panic naming what was missing.
fn member(body: &serde_json::Value, name: &str) -> String {
    body.get(name)
        .and_then(serde_json::Value::as_str)
        .unwrap_or_else(|| panic!("expected a string member {name} in {body}"))
        .to_string()
}

/// The `Tags` of a body as key-ordered pairs; a body with no `Tags` member carries none,
/// which is how this service reports a resource that holds no tag at all.
fn tags_of(body: &serde_json::Value) -> Vec<(String, String)> {
    let mut pairs: Vec<(String, String)> = body
        .get("Tags")
        .and_then(serde_json::Value::as_array)
        .map(|entries| {
            entries
                .iter()
                .map(|entry| (member(entry, "Key"), member(entry, "Value")))
                .collect()
        })
        .unwrap_or_default();
    pairs.sort();
    pairs
}

/// A `TagList`/`NonEmptyTagList` body from key/value pairs.
fn tag_list(pairs: &[(&str, &str)]) -> serde_json::Value {
    serde_json::Value::Array(
        pairs
            .iter()
            .map(|(key, value)| serde_json::json!({"Key": key, "Value": value}))
            .collect(),
    )
}

/// The same pairs as what [`Emulator::tags`] answers, so a row's expectation and the
/// reported set are compared as the same key-ordered sets.
fn expected(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    let mut owned: Vec<(String, String)> = pairs
        .iter()
        .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
        .collect();
    owned.sort();
    owned
}

/// One row of [`a_tag_write_lands_on_the_resource_the_arn_names`].
struct Row {
    /// What this row is called in every assertion message.
    case: &'static str,
    /// The operation that creates the resource carrying the tags, and the request that
    /// creates it beside its create-time tags.
    create: &'static str,
    request: fn() -> serde_json::Value,
    /// The member the create answers the resource's ARN in.
    arn_member: &'static str,
    /// The tags the create carries.
    created: &'static [(&'static str, &'static str)],
    /// The tags one `TagResource` call writes, and the whole set that must be reported
    /// afterwards.
    written: &'static [(&'static str, &'static str)],
    after_write: &'static [(&'static str, &'static str)],
    /// The keys one `UntagResource` call names, and the whole set that must be reported
    /// afterwards.
    removed: &'static [&'static str],
    after_removal: &'static [(&'static str, &'static str)],
}

#[tokio::test]
async fn a_tag_write_lands_on_the_resource_the_arn_names() {
    // The rows differ along the kind of resource that carries the tags, how many tags it
    // was created with, and what the write and the removal name.
    let rows = [
        Row {
            case: "a configuration set: one new key added, then the create-time key removed",
            create: "CreateConfigurationSet",
            request: || {
                serde_json::json!({
                    "ConfigurationSetName": "tag-set",
                    "Tags": tag_list(&[("env", "test")]),
                })
            },
            arn_member: "ConfigurationSetArn",
            created: &[("env", "test")],
            written: &[("team", "sms")],
            after_write: &[("env", "test"), ("team", "sms")],
            removed: &["env"],
            after_removal: &[("team", "sms")],
        },
        Row {
            case: "an opt-out list: a held key overwritten beside a new one, then one held \
                   and one absent key named for removal",
            create: "CreateOptOutList",
            request: || {
                serde_json::json!({
                    "OptOutListName": "tag-list",
                    "Tags": tag_list(&[("env", "test"), ("owner", "tag-suite")]),
                })
            },
            arn_member: "OptOutListArn",
            created: &[("env", "test"), ("owner", "tag-suite")],
            written: &[("env", "prod"), ("team", "sms")],
            after_write: &[("env", "prod"), ("owner", "tag-suite"), ("team", "sms")],
            // `never-held` is carried by nothing, so it removes nothing.
            removed: &["owner", "never-held"],
            after_removal: &[("env", "prod"), ("team", "sms")],
        },
        Row {
            case: "a protect configuration created with no tags: three written, then all \
                   three removed",
            create: "CreateProtectConfiguration",
            request: || serde_json::json!({"DeletionProtectionEnabled": false}),
            arn_member: "ProtectConfigurationArn",
            created: &[],
            written: &[("env", "test"), ("owner", "tag-suite"), ("team", "sms")],
            after_write: &[("env", "test"), ("owner", "tag-suite"), ("team", "sms")],
            removed: &["env", "owner", "team"],
            after_removal: &[],
        },
        Row {
            case: "an RCS agent: a held key written with the value it already has, then a \
                   key it does not carry named for removal",
            create: "CreateRcsAgent",
            request: || {
                serde_json::json!({
                    "DeletionProtectionEnabled": false,
                    "Tags": tag_list(&[("env", "test")]),
                })
            },
            arn_member: "RcsAgentArn",
            created: &[("env", "test")],
            written: &[("env", "test")],
            after_write: &[("env", "test")],
            removed: &["never-held"],
            after_removal: &[("env", "test")],
        },
        Row {
            case: "a registration: two written over one held key, then the written pair \
                   removed",
            create: "CreateRegistration",
            request: || {
                serde_json::json!({
                    "RegistrationType": "US_TOLL_FREE_REGISTRATION",
                    "Tags": tag_list(&[("env", "test")]),
                })
            },
            arn_member: "RegistrationArn",
            created: &[("env", "test")],
            written: &[("owner", "tag-suite"), ("team", "sms")],
            after_write: &[("env", "test"), ("owner", "tag-suite"), ("team", "sms")],
            removed: &["owner", "team"],
            after_removal: &[("env", "test")],
        },
        Row {
            case: "a phone number: a tag with an empty value written, then removed",
            create: "RequestPhoneNumber",
            request: || {
                serde_json::json!({
                    "IsoCountryCode": "US",
                    "MessageType": "TRANSACTIONAL",
                    "NumberCapabilities": ["SMS"],
                    "NumberType": "SIMULATOR",
                })
            },
            arn_member: "PhoneNumberArn",
            created: &[],
            // `TagValue` is `len ..256`, pattern `^.*$`, so the empty value is a value.
            written: &[("audit", "")],
            after_write: &[("audit", "")],
            removed: &["audit"],
            after_removal: &[],
        },
    ];

    for row in &rows {
        let case = row.case;
        let emulator = Emulator::new();
        let created = emulator.ok(row.create, (row.request)()).await;
        let arn = member(&created, row.arn_member);

        // The create-time set is the starting point every row's write acts on.
        let held = emulator.tags(&arn).await;
        assert_eq!(
            held,
            expected(row.created),
            "case {case:?}: expected the create-time tags, got {held:?}"
        );

        // The write answers an empty result; what it did is observable on the read.
        let written = emulator
            .ok(
                "TagResource",
                serde_json::json!({"ResourceArn": arn, "Tags": tag_list(row.written)}),
            )
            .await;
        assert_eq!(
            tags_of(&written),
            Vec::<(String, String)>::new(),
            "case {case:?}: TagResource answers no members, got {written}"
        );
        let after_write = emulator.tags(&arn).await;
        assert_eq!(
            after_write,
            expected(row.after_write),
            "case {case:?}: expected the union of the held and written tags, got {after_write:?}"
        );

        // Writing the same tags again changes nothing: the set is keyed by tag key.
        emulator
            .ok(
                "TagResource",
                serde_json::json!({"ResourceArn": arn, "Tags": tag_list(row.written)}),
            )
            .await;
        let after_replay = emulator.tags(&arn).await;
        assert_eq!(
            after_replay,
            expected(row.after_write),
            "case {case:?}: expected a repeated write to change nothing, got {after_replay:?}"
        );

        let removed = emulator
            .ok(
                "UntagResource",
                serde_json::json!({"ResourceArn": arn, "TagKeys": row.removed}),
            )
            .await;
        assert_eq!(
            tags_of(&removed),
            Vec::<(String, String)>::new(),
            "case {case:?}: UntagResource answers no members, got {removed}"
        );
        let after_removal = emulator.tags(&arn).await;
        assert_eq!(
            after_removal,
            expected(row.after_removal),
            "case {case:?}: expected the held set minus the named keys, got {after_removal:?}"
        );

        // Removing the same keys again is a success that removes nothing further.
        emulator
            .ok(
                "UntagResource",
                serde_json::json!({"ResourceArn": arn, "TagKeys": row.removed}),
            )
            .await;
        let after_replay = emulator.tags(&arn).await;
        assert_eq!(
            after_replay,
            expected(row.after_removal),
            "case {case:?}: expected a repeated removal to change nothing, got {after_replay:?}"
        );
    }
}

#[tokio::test]
async fn a_tag_call_about_a_resource_nobody_created_is_a_not_found() {
    // Every tag call is about a resource: an ARN naming one this account holds nothing for
    // names no resource at all, whichever of the three calls asks.
    let emulator = Emulator::new();
    let arn = format!("arn:aws:sms-voice:{REGION}:000000000000:opt-out-list/never-created");
    for operation in ["TagResource", "UntagResource", "ListTagsForResource"] {
        let mut request = serde_json::json!({"ResourceArn": arn});
        if operation == "TagResource" {
            request["Tags"] = tag_list(&[("env", "test")]);
        }
        if operation == "UntagResource" {
            request["TagKeys"] = serde_json::json!(["env"]);
        }
        let (status, refused) = emulator.call(operation, request).await;
        assert_eq!(
            (status, error_code(&refused).as_str()),
            (400, "ResourceNotFoundException"),
            "case {operation:?}: expected a not-found, got {status} with {refused}"
        );
        assert_eq!(
            (
                member(&refused, "ResourceType"),
                member(&refused, "ResourceId"),
                member(&refused, "Message"),
            ),
            (
                "opt-out-list".to_string(),
                "never-created".to_string(),
                "Resource Not Found - ResourceType=\"opt-out-list\" ResourceId=\"never-created\""
                    .to_string(),
            ),
            "case {operation:?}: got {refused}"
        );
    }
}

#[tokio::test]
async fn a_tag_call_naming_no_resource_of_this_service_is_an_invalid_arn_refusal() {
    // An ARN whose resource field carries no `<kind>/<id>` names no resource this service
    // can read, which every tag call refuses the same way.
    let emulator = Emulator::new();
    let arn = format!("arn:aws:sms-voice:{REGION}:000000000000:nothing-addressable");
    for operation in ["TagResource", "UntagResource", "ListTagsForResource"] {
        let mut request = serde_json::json!({"ResourceArn": arn});
        if operation == "TagResource" {
            request["Tags"] = tag_list(&[("env", "test")]);
        }
        if operation == "UntagResource" {
            request["TagKeys"] = serde_json::json!(["env"]);
        }
        let (status, refused) = emulator.call(operation, request).await;
        assert_eq!(
            (status, error_code(&refused).as_str()),
            (400, "ValidationException"),
            "case {operation:?}: expected a validation refusal, got {status} with {refused}"
        );
        assert_eq!(
            member(&refused, "Reason"),
            "INVALID_ARN",
            "case {operation:?}: got {refused}"
        );
    }
}

#[tokio::test]
async fn a_resource_holds_at_most_the_tags_a_read_can_report() {
    // The bound is the model's own: `TagList` is `len ..200`, so a resource cannot carry
    // more tags than a read can report.
    let bound = sms_voice::state::MAX_TAGS_PER_RESOURCE;
    let emulator = Emulator::new();
    let created = emulator
        .ok(
            "CreateConfigurationSet",
            serde_json::json!({
                "ConfigurationSetName": "bounded-set",
                "Tags": tag_list(&[("env", "test")]),
            }),
        )
        .await;
    let arn = member(&created, "ConfigurationSetArn");

    // UP TO the bound: the create-time tag plus one write that fills the rest of it.
    let filling: Vec<(String, String)> = (1..bound)
        .map(|index| (format!("bulk-{index:03}"), format!("value-{index:03}")))
        .collect();
    let filling_json = tag_list(
        &filling
            .iter()
            .map(|(key, value)| (key.as_str(), value.as_str()))
            .collect::<Vec<(&str, &str)>>(),
    );
    emulator
        .ok(
            "TagResource",
            serde_json::json!({"ResourceArn": arn, "Tags": filling_json}),
        )
        .await;
    let at_bound = emulator.tags(&arn).await;
    assert_eq!(
        at_bound.len(),
        bound,
        "expected a write up to the bound to be held, got {} tags",
        at_bound.len()
    );

    // ONE PAST the bound: refused, and nothing of it is stored.
    let (status, refused) = emulator
        .call(
            "TagResource",
            serde_json::json!({"ResourceArn": arn, "Tags": tag_list(&[("one-too-many", "x")])}),
        )
        .await;
    assert_eq!(
        (status, error_code(&refused).as_str()),
        (400, "ServiceQuotaExceededException"),
        "expected a quota refusal one past the bound, got {status} with {refused}"
    );
    assert_eq!(
        (
            member(&refused, "Reason"),
            member(&refused, "Message"),
        ),
        (
            "TAGS_PER_RESOURCE".to_string(),
            format!("a resource can hold at most {bound} tags"),
        ),
        "expected the quota refusal to name the bound, got {refused}"
    );
    let unchanged = emulator.tags(&arn).await;
    assert_eq!(
        unchanged, at_bound,
        "expected the refused write to store nothing, got {} tags",
        unchanged.len()
    );

    // AT the bound, a write over a key the resource already holds is not growth, so it is
    // held: the bound is on the tag SET, not on the number of writes.
    emulator
        .ok(
            "TagResource",
            serde_json::json!({"ResourceArn": arn, "Tags": tag_list(&[("env", "overwritten")])}),
        )
        .await;
    let overwritten = emulator.tags(&arn).await;
    assert_eq!(
        overwritten.len(),
        bound,
        "expected an overwrite at the bound to keep the set size, got {} tags",
        overwritten.len()
    );
    assert!(
        overwritten.contains(&("env".to_string(), "overwritten".to_string())),
        "expected the overwritten value to be held, got {overwritten:?}"
    );
}
