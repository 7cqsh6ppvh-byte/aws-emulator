// SPDX-License-Identifier: CC0-1.0

//! The tag WRITES of this service (`TagResource`, `UntagResource`) and the tag read that
//! follows them (`ListTagsForResource`), end to end over the wire.
//!
//! Every assertion here goes through the real request path — `MultiServiceRouter::dispatch`
//! with `awsJson1_0` bodies, `POST /` and `X-Amz-Target: MailManagerSvc.<Operation>` — so what
//! it pins is the emulator's HTTP behaviour, not an internal helper.
//!
//! RULES under test:
//!
//! * a tag write the service accepts is DURABLE: every key it set is reported by the next tag
//!   read of that resource with the value it was set to, beside every key the resource already
//!   carried, for every taggable resource kind this service holds — which is what makes
//!   `TaggableResourceArn` one member over all of them;
//! * a tag set is keyed by `TagKey`: writing a key the resource already carries replaces that
//!   key's value where it stands rather than adding a second entry, so the write is
//!   `@idempotent` as the model declares it;
//! * a write naming an ARN this service holds no resource under is refused with the modelled
//!   `ResourceNotFoundException` and stores nothing;
//! * a removal is durable the same way round: every key `UntagResource` names is gone from the
//!   next read, the keys it does not name are untouched and keep their order, and a key the
//!   resource does not carry is a success rather than a refusal, as `@idempotent` declares;
//! * a resource holds at most as many tags as the required `TagList` of the read can describe
//!   (`@length 0..200`); a write past that ceiling is refused with the modelled
//!   `ServiceQuotaExceededException` and leaves the tags it had.
//!
//! The tables span what those rules generalise over: all five taggable resource kinds, the tag
//! set the resource was created with (none, one pair, several), the shape of the write (one new
//! key, several at once, a key that already exists, an empty list, the same write repeated), the
//! length bounds of `TagKey` (1..128) and `TagValue` (0..256), and the tag count at the ceiling
//! and one past it.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_mailmanager_mailmanagersvc::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The region the test signs for; the ARNs the service returns must carry it.
const REGION: &str = "us-west-2";

/// The account id every emulated ARN carries (`engine::EMULATOR_ACCOUNT_ID`).
const ACCOUNT: &str = engine::EMULATOR_ACCOUNT_ID;

/// The most tags one resource can carry: the modelled `@length 0..200` of `TagList`, the shape
/// the required `ListTagsForResourceResponse$Tags` member reports a tag set through
/// (`smithy_query(query="shape",shape="TagList")`).
const MAX_TAGS: usize = 200;

/// One emulator holding one MailManager service on one shared engine.
struct Harness {
    router: MultiServiceRouter,
}

impl Harness {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // The signature itself is not under test here, and the fixed test credential below is
        // not this process's signing key.
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(engine));
        Self { router }
    }

    /// Call one operation and return `(http status, parsed body)`.
    async fn call(&self, operation: &str, body: Value) -> (u16, Value) {
        let request = http::Request::builder()
            .method("POST")
            .uri("/")
            .header("content-type", "application/x-amz-json-1.0")
            .header("x-amz-target", format!("MailManagerSvc.{operation}"))
            // A signed SDK request routes by its SigV4 credential scope, whose 4th field is
            // this service's signing name (`ses`) and whose 3rd is the region the response's
            // ARNs must use.
            .header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20261128/{REGION}/ses/aws4_request, \
                     SignedHeaders=host;x-amz-target, Signature=0000"
                ),
            )
            .body(bytes::Bytes::from(
                serde_json::to_vec(&body).expect("the request body serializes"),
            ))
            .expect("a valid HTTP request");

        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let parsed = if response.body().is_empty() {
            json!({})
        } else {
            serde_json::from_slice(response.body()).unwrap_or(Value::Null)
        };
        (status, parsed)
    }

    /// Create one taggable resource of `kind` carrying `tags` and return its taggable ARN.
    async fn create_taggable(&self, case: &str, kind: &Taggable, tags: &Value) -> String {
        let mut request = kind.request.clone();
        request["Tags"] = tags.clone();
        let (status, out) = self.call(kind.create, request).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected {} to answer 200, got {status} {out:?}",
            kind.create
        );
        let id = out[kind.id_member].as_str().unwrap_or_else(|| {
            panic!(
                "case {case:?}: {} returned no {}: {out:?}",
                kind.create, kind.id_member
            )
        });
        format!("arn:aws:ses:{REGION}:{ACCOUNT}:{}/{id}", kind.arn_path)
    }

    /// The `Tags` the tag read reports for `resource_arn`, failing the test on any refusal.
    async fn list_tags(&self, case: &str, resource_arn: &str) -> Value {
        let (status, out) = self
            .call(
                "ListTagsForResource",
                json!({ "ResourceArn": resource_arn }),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected ListTagsForResource to answer 200 for {resource_arn}, got \
             {status} {out:?}"
        );
        out["Tags"].clone()
    }
}

/// The wire error code of a failure body: the `__type` member, without its namespace.
fn error_code(body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or("<no __type>")
        .split('#')
        .next_back()
        .unwrap_or_default()
        .to_string()
}

/// One taggable resource kind of this service: the operation that creates it, the request that
/// does, the member its create answers the id in and the resource-type token that id is reported
/// under in the ARN.
struct Taggable {
    case: &'static str,
    create: &'static str,
    request: Value,
    id_member: &'static str,
    arn_path: &'static str,
}

/// One of each taggable resource kind this service holds. The `Tags` member of each request is
/// filled in by [`Harness::create_taggable`].
fn taggable_kinds() -> Vec<Taggable> {
    vec![
        Taggable {
            case: "an address list",
            create: "CreateAddressList",
            request: json!({ "AddressListName": "written.list" }),
            id_member: "AddressListId",
            arn_path: "mailmanager-address-list",
        },
        Taggable {
            case: "an archive",
            create: "CreateArchive",
            request: json!({ "ArchiveName": "written-archive" }),
            id_member: "ArchiveId",
            arn_path: "mailmanager-archive",
        },
        Taggable {
            case: "a relay",
            create: "CreateRelay",
            request: json!({
                "RelayName": "written-relay",
                "ServerName": "smtp.example.com",
                "ServerPort": 587,
                "Authentication": { "NoAuthentication": {} },
            }),
            id_member: "RelayId",
            arn_path: "mailmanager-relay",
        },
        Taggable {
            case: "a rule set",
            create: "CreateRuleSet",
            request: json!({
                "RuleSetName": "written.rule.set",
                "Rules": [{ "Name": "drop", "Actions": [{ "Drop": {} }] }],
            }),
            id_member: "RuleSetId",
            arn_path: "mailmanager-rule-set",
        },
        Taggable {
            case: "a traffic policy",
            create: "CreateTrafficPolicy",
            request: json!({
                "TrafficPolicyName": "written-traffic-policy",
                "DefaultAction": "DENY",
                "PolicyStatements": [],
            }),
            id_member: "TrafficPolicyId",
            arn_path: "mailmanager-traffic-policy",
        },
    ]
}

/// One tag-write row: the tag set the resource is created with, the writes applied to it in
/// order, and the tag set the read must then report.
struct TagWrite {
    case: &'static str,
    created_with: Value,
    writes: Vec<Value>,
    expected: Value,
}

/// The rows every taggable resource kind is driven through. They differ along the tag set the
/// resource was created with, the shape of the write, and the lengths `TagKey` (1..128) and
/// `TagValue` (0..256) admit.
fn tag_writes() -> Vec<TagWrite> {
    vec![
        TagWrite {
            case: "one key added to a resource created with no tags",
            created_with: json!([]),
            writes: vec![json!([{ "Key": "stage", "Value": "blue" }])],
            expected: json!([{ "Key": "stage", "Value": "blue" }]),
        },
        TagWrite {
            case: "one key added beside the tags the create submitted",
            created_with: json!([{ "Key": "team", "Value": "mail" }]),
            writes: vec![json!([{ "Key": "stage", "Value": "blue" }])],
            expected: json!([
                { "Key": "team", "Value": "mail" },
                { "Key": "stage", "Value": "blue" },
            ]),
        },
        TagWrite {
            case: "a key the resource already carries takes the new value in place",
            created_with: json!([
                { "Key": "team", "Value": "mail" },
                { "Key": "stage", "Value": "blue" },
            ]),
            writes: vec![json!([{ "Key": "stage", "Value": "green" }])],
            expected: json!([
                { "Key": "team", "Value": "mail" },
                { "Key": "stage", "Value": "green" },
            ]),
        },
        TagWrite {
            case: "several keys written at once, one with the empty value TagValue admits",
            created_with: json!([{ "Key": "team", "Value": "mail" }]),
            writes: vec![json!([
                { "Key": "stage", "Value": "blue" },
                { "Key": "cost:centre", "Value": "ops/42" },
                { "Key": "empty-value", "Value": "" },
            ])],
            expected: json!([
                { "Key": "team", "Value": "mail" },
                { "Key": "stage", "Value": "blue" },
                { "Key": "cost:centre", "Value": "ops/42" },
                { "Key": "empty-value", "Value": "" },
            ]),
        },
        TagWrite {
            case: "the same write repeated, which is @idempotent",
            created_with: json!([{ "Key": "team", "Value": "mail" }]),
            writes: vec![
                json!([{ "Key": "stage", "Value": "blue" }]),
                json!([{ "Key": "stage", "Value": "blue" }]),
                json!([{ "Key": "stage", "Value": "blue" }]),
            ],
            expected: json!([
                { "Key": "team", "Value": "mail" },
                { "Key": "stage", "Value": "blue" },
            ]),
        },
        TagWrite {
            case: "successive writes each add their own key",
            created_with: json!([]),
            writes: vec![
                json!([{ "Key": "one", "Value": "1" }]),
                json!([{ "Key": "two", "Value": "2" }]),
                json!([{ "Key": "one", "Value": "1st" }]),
            ],
            expected: json!([
                { "Key": "one", "Value": "1st" },
                { "Key": "two", "Value": "2" },
            ]),
        },
        TagWrite {
            case: "a write of no tags at all changes nothing",
            created_with: json!([{ "Key": "team", "Value": "mail" }]),
            writes: vec![json!([])],
            expected: json!([{ "Key": "team", "Value": "mail" }]),
        },
    ]
}

/// A tag set at both ends of the lengths the members admit: `TagKey` is `@length 1..128` and
/// `TagValue` is `@length 0..256` (`smithy_query(query="shape",shape="Tag")`).
fn tag_write_at_the_length_bounds() -> Value {
    json!([
        { "Key": "k", "Value": "" },
        { "Key": "K".repeat(128), "Value": "v".repeat(256) },
    ])
}

/// A tag write the service accepts is reported by the next tag read, for every taggable resource
/// kind and every shape of write.
#[tokio::test]
async fn a_tag_write_is_visible_to_the_tag_read() {
    for kind in taggable_kinds() {
        for row in tag_writes() {
            // A fresh store per row, so each row's resource is created under the same name
            // without colliding with the live resource of the previous one.
            let harness = Harness::new();
            let case = format!("{}: {}", kind.case, row.case);
            let arn = harness
                .create_taggable(&case, &kind, &row.created_with)
                .await;

            for (index, write) in row.writes.iter().enumerate() {
                let (status, out) = harness
                    .call(
                        "TagResource",
                        json!({ "ResourceArn": arn.clone(), "Tags": write.clone() }),
                    )
                    .await;
                assert_eq!(
                    status, 200,
                    "case {case:?}: expected write {index} ({write:?}) to answer 200, got \
                     {status} {out:?}"
                );
                assert_eq!(
                    out,
                    json!({}),
                    "case {case:?}: TagResource models an empty output, got {out:?}"
                );
            }

            let reported = harness.list_tags(&case, &arn).await;
            assert_eq!(
                reported, row.expected,
                "case {case:?}: the tag read must report every tag the writes set beside the \
                 ones the create submitted, got {reported:?}"
            );

            // The read does not consume the write: a second read reports the same set.
            let again = harness.list_tags(&case, &arn).await;
            assert_eq!(
                again, row.expected,
                "case {case:?}: a repeated tag read must report the same set, got {again:?}"
            );
        }
    }
}

/// A key and a value at the length bounds their members admit survive the round trip verbatim.
#[tokio::test]
async fn a_tag_write_at_the_member_length_bounds_round_trips() {
    let written = tag_write_at_the_length_bounds();
    for kind in taggable_kinds() {
        let harness = Harness::new();
        let case = format!("{}: keys and values at their length bounds", kind.case);
        let arn = harness.create_taggable(&case, &kind, &json!([])).await;

        let (status, out) = harness
            .call(
                "TagResource",
                json!({ "ResourceArn": arn.clone(), "Tags": written.clone() }),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected TagResource to answer 200, got {status} {out:?}"
        );

        let reported = harness.list_tags(&case, &arn).await;
        assert_eq!(
            reported, written,
            "case {case:?}: the tag read must report the key and value verbatim, got {reported:?}"
        );
    }
}

/// A tag write naming an ARN this service holds no resource under is refused with the modelled
/// `ResourceNotFoundException`, and stores nothing for that ARN.
///
/// The rows differ along WHY nothing answers for the ARN: a resource type of this service nothing
/// was created under, an identifier this service never minted, and the ARN of a resource that was
/// created and then deleted.
#[tokio::test]
async fn a_tag_write_refuses_an_arn_this_service_holds_nothing_under() {
    let harness = Harness::new();

    let relay = &taggable_kinds()[2];
    let deleted_arn = harness
        .create_taggable("a relay that is then deleted", relay, &json!([]))
        .await;
    let relay_id = deleted_arn
        .rsplit('/')
        .next()
        .expect("the ARN carries the id after its last slash")
        .to_string();
    let (status, out) = harness
        .call("DeleteRelay", json!({ "RelayId": relay_id }))
        .await;
    assert_eq!(
        status, 200,
        "expected DeleteRelay to answer 200 for a relay this service holds, got {status} {out:?}"
    );

    let unknown: [(&str, String); 3] = [
        (
            "a resource type nothing was created under",
            format!("arn:aws:ses:{REGION}:{ACCOUNT}:mailmanager-ingress-point/ip-1"),
        ),
        (
            "an identifier this service never minted",
            format!("arn:aws:ses:{REGION}:{ACCOUNT}:mailmanager-archive/a-nosucharchive"),
        ),
        ("the ARN of a deleted resource", deleted_arn),
    ];
    for (case, resource_arn) in unknown {
        let (status, out) = harness
            .call(
                "TagResource",
                json!({
                    "ResourceArn": resource_arn.clone(),
                    "Tags": [{ "Key": "stage", "Value": "blue" }],
                }),
            )
            .await;
        assert_eq!(
            status, 404,
            "case {case:?}: expected the tag write to answer 404, got {status} {out:?}"
        );
        assert_eq!(
            error_code(&out),
            "ResourceNotFoundException",
            "case {case:?}: unexpected error code, got {out:?}"
        );
        assert_eq!(
            out["Message"].as_str(),
            Some(format!("Could not find resource with arn {resource_arn}").as_str()),
            "case {case:?}: unexpected message, got {out:?}"
        );

        // The refused write left nothing behind: the read refuses the same ARN too.
        let (status, read) = harness
            .call(
                "ListTagsForResource",
                json!({ "ResourceArn": resource_arn.clone() }),
            )
            .await;
        assert_eq!(
            status, 404,
            "case {case:?}: a refused write must store nothing, got {status} {read:?}"
        );
    }
}

/// A resource holds at most [`MAX_TAGS`] tags — what the required `TagList` of the read can
/// describe. The write that fills it to the ceiling is served; the one past it is refused with
/// the modelled `ServiceQuotaExceededException` and leaves the tags the resource had.
#[tokio::test]
async fn a_tag_write_past_the_tag_ceiling_is_refused() {
    let at_the_ceiling: Vec<Value> = (0..MAX_TAGS)
        .map(|index| json!({ "Key": format!("key-{index}"), "Value": format!("value-{index}") }))
        .collect();

    for kind in taggable_kinds() {
        let harness = Harness::new();
        let case = format!("{}: at the tag ceiling", kind.case);
        let arn = harness.create_taggable(&case, &kind, &json!([])).await;

        let (status, out) = harness
            .call(
                "TagResource",
                json!({ "ResourceArn": arn.clone(), "Tags": at_the_ceiling.clone() }),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: a write filling the resource to {MAX_TAGS} tags must be served, got \
             {status} {out:?}"
        );
        let reported = harness.list_tags(&case, &arn).await;
        assert_eq!(
            reported.as_array().map(Vec::len),
            Some(MAX_TAGS),
            "case {case:?}: expected {MAX_TAGS} tags to be reported, got {reported:?}"
        );

        // A key the resource already carries is not growth, so it is served even here.
        let (status, out) = harness
            .call(
                "TagResource",
                json!({
                    "ResourceArn": arn.clone(),
                    "Tags": [{ "Key": "key-0", "Value": "rewritten" }],
                }),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: rewriting a key the resource carries must be served at the ceiling, \
             got {status} {out:?}"
        );

        // One key past the ceiling is refused, and the tags the resource had survive it.
        let (status, out) = harness
            .call(
                "TagResource",
                json!({
                    "ResourceArn": arn.clone(),
                    "Tags": [{ "Key": "one-too-many", "Value": "x" }],
                }),
            )
            .await;
        assert_eq!(
            status, 402,
            "case {case:?}: a write past {MAX_TAGS} tags must be refused, got {status} {out:?}"
        );
        assert_eq!(
            error_code(&out),
            "ServiceQuotaExceededException",
            "case {case:?}: unexpected error code, got {out:?}"
        );

        let reported = harness.list_tags(&case, &arn).await;
        assert_eq!(
            reported.as_array().map(Vec::len),
            Some(MAX_TAGS),
            "case {case:?}: a refused write must leave the tag set it found, got {reported:?}"
        );
        assert_eq!(
            reported[0],
            json!({ "Key": "key-0", "Value": "rewritten" }),
            "case {case:?}: the served rewrite must still be reported, got {reported:?}"
        );
    }
}

/// One tag-removal row: the tag set the resource is created with, the key lists removed from it in
/// order, and the tag set the read must then report.
struct TagRemoval {
    case: &'static str,
    created_with: Value,
    removals: Vec<Value>,
    expected: Value,
}

/// The removal rows every taggable resource kind is driven through. They differ along how many of
/// the resource's keys the removal names, whether it names keys the resource does not carry, how
/// often it is repeated, and whether it names any key at all.
fn tag_removals() -> Vec<TagRemoval> {
    vec![
        TagRemoval {
            case: "one of several keys removed, the rest left in their order",
            created_with: json!([
                { "Key": "team", "Value": "mail" },
                { "Key": "stage", "Value": "blue" },
                { "Key": "owner", "Value": "ops" },
            ]),
            removals: vec![json!(["stage"])],
            expected: json!([
                { "Key": "team", "Value": "mail" },
                { "Key": "owner", "Value": "ops" },
            ]),
        },
        TagRemoval {
            case: "several keys removed at once",
            created_with: json!([
                { "Key": "team", "Value": "mail" },
                { "Key": "stage", "Value": "blue" },
                { "Key": "owner", "Value": "ops" },
            ]),
            removals: vec![json!(["team", "owner"])],
            expected: json!([{ "Key": "stage", "Value": "blue" }]),
        },
        TagRemoval {
            case: "every key removed",
            created_with: json!([
                { "Key": "team", "Value": "mail" },
                { "Key": "stage", "Value": "blue" },
            ]),
            removals: vec![json!(["team", "stage"])],
            expected: json!([]),
        },
        TagRemoval {
            case: "a key the resource does not carry, which is @idempotent",
            created_with: json!([{ "Key": "team", "Value": "mail" }]),
            removals: vec![json!(["stage"]), json!(["stage"])],
            expected: json!([{ "Key": "team", "Value": "mail" }]),
        },
        TagRemoval {
            case: "the same removal repeated",
            created_with: json!([
                { "Key": "team", "Value": "mail" },
                { "Key": "stage", "Value": "blue" },
            ]),
            removals: vec![json!(["stage"]), json!(["stage"]), json!(["stage"])],
            expected: json!([{ "Key": "team", "Value": "mail" }]),
        },
        TagRemoval {
            case: "a removal naming no key at all changes nothing",
            created_with: json!([{ "Key": "team", "Value": "mail" }]),
            removals: vec![json!([])],
            expected: json!([{ "Key": "team", "Value": "mail" }]),
        },
    ]
}

/// A tag removal the service accepts is reported by the next tag read, for every taggable resource
/// kind and every shape of removal; and a key removed can be written again afterwards.
#[tokio::test]
async fn a_tag_removal_is_visible_to_the_tag_read() {
    for kind in taggable_kinds() {
        for row in tag_removals() {
            // A fresh store per row, for the reason given in the write table above.
            let harness = Harness::new();
            let case = format!("{}: {}", kind.case, row.case);
            let arn = harness
                .create_taggable(&case, &kind, &row.created_with)
                .await;

            for (index, tag_keys) in row.removals.iter().enumerate() {
                let (status, out) = harness
                    .call(
                        "UntagResource",
                        json!({ "ResourceArn": arn.clone(), "TagKeys": tag_keys.clone() }),
                    )
                    .await;
                assert_eq!(
                    status, 200,
                    "case {case:?}: expected removal {index} ({tag_keys:?}) to answer 200, got \
                     {status} {out:?}"
                );
                assert_eq!(
                    out,
                    json!({}),
                    "case {case:?}: UntagResource models an empty output, got {out:?}"
                );
            }

            let reported = harness.list_tags(&case, &arn).await;
            assert_eq!(
                reported, row.expected,
                "case {case:?}: the tag read must report exactly the keys the removals left, got \
                 {reported:?}"
            );

            // A key a removal took is one a later write puts back, with the value that write set.
            let (status, out) = harness
                .call(
                    "TagResource",
                    json!({
                        "ResourceArn": arn.clone(),
                        "Tags": [{ "Key": "stage", "Value": "re-added" }],
                    }),
                )
                .await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected the re-adding write to answer 200, got {status} {out:?}"
            );
            let reported = harness.list_tags(&case, &arn).await;
            let stage = reported
                .as_array()
                .and_then(|tags| tags.iter().find(|tag| tag["Key"] == json!("stage")))
                .cloned();
            assert_eq!(
                stage,
                Some(json!({ "Key": "stage", "Value": "re-added" })),
                "case {case:?}: a key written after a removal must be reported again, got \
                 {reported:?}"
            );
        }
    }
}

/// A tag removal naming an ARN this service holds no resource under is refused with the modelled
/// `ResourceNotFoundException`.
///
/// The rows differ along WHY nothing answers for the ARN: a resource type of this service nothing
/// was created under, an identifier this service never minted, and the ARN of a resource that was
/// created and then deleted.
#[tokio::test]
async fn a_tag_removal_refuses_an_arn_this_service_holds_nothing_under() {
    let harness = Harness::new();

    let relay = &taggable_kinds()[2];
    let deleted_arn = harness
        .create_taggable(
            "a relay that is then deleted",
            relay,
            &json!([{ "Key": "team", "Value": "mail" }]),
        )
        .await;
    let relay_id = deleted_arn
        .rsplit('/')
        .next()
        .expect("the ARN carries the id after its last slash")
        .to_string();
    let (status, out) = harness
        .call("DeleteRelay", json!({ "RelayId": relay_id }))
        .await;
    assert_eq!(
        status, 200,
        "expected DeleteRelay to answer 200 for a relay this service holds, got {status} {out:?}"
    );

    let unknown: [(&str, String); 3] = [
        (
            "a resource type nothing was created under",
            format!("arn:aws:ses:{REGION}:{ACCOUNT}:mailmanager-ingress-point/ip-1"),
        ),
        (
            "an identifier this service never minted",
            format!("arn:aws:ses:{REGION}:{ACCOUNT}:mailmanager-address-list/nosuchlist"),
        ),
        ("the ARN of a deleted resource", deleted_arn),
    ];
    for (case, resource_arn) in unknown {
        let (status, out) = harness
            .call(
                "UntagResource",
                json!({ "ResourceArn": resource_arn.clone(), "TagKeys": ["team"] }),
            )
            .await;
        assert_eq!(
            status, 404,
            "case {case:?}: expected the tag removal to answer 404, got {status} {out:?}"
        );
        assert_eq!(
            error_code(&out),
            "ResourceNotFoundException",
            "case {case:?}: unexpected error code, got {out:?}"
        );
        assert_eq!(
            out["Message"].as_str(),
            Some(format!("Could not find resource with arn {resource_arn}").as_str()),
            "case {case:?}: unexpected message, got {out:?}"
        );
    }
}
