// SPDX-License-Identifier: CC0-1.0

//! Which target resource type an `UpdateLifecyclePolicy` judges the
//! configuration it states against, end to end over HTTP.
//!
//! The rule under test: a write judges the configuration a request states
//! against the facts of the policy it writes — "The set of valid parameters
//! depends on the combination of policy type and target resource type"
//! (`smithy_query(query="shape", shape="Parameters")`) — and for an update
//! those facts are the ones the ADDRESSED policy holds, since
//! `UpdateLifecyclePolicyRequest$PolicyDetails` is "the configuration of the
//! lifecycle policy. You cannot update the policy type or the resource type"
//! (`smithy_query(query="doc", shape="UpdateLifecyclePolicyRequest",
//! member="PolicyDetails")`). A request that states no replacement
//! configuration asks for no change of them, so it is judged against the
//! configuration the policy already holds — whatever KIND of policy it is, not
//! only a default policy, whose target the record keeps in its own member. A
//! member the target admits nowhere is therefore refused by the update exactly
//! as it is by the create, with `InvalidRequestException` (HTTP 400, `Code`
//! `InvalidParameter`), before anything is changed; one the target admits is
//! applied and reported by a later read.
//!
//! Every assertion goes through the router, so each case exercises routing,
//! deserialization, the handler, the persisted state and serialization — the
//! same path a client takes.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_dlm_dlm_20180112::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The region these requests are signed for.
const REGION: &str = "us-east-1";

/// An `ExecutionRoleArn` in the emulator's own account, so `iam:PassRole` is
/// granted.
const ROLE_ARN: &str = "arn:aws:iam::000000000000:role/AWSDataLifecycleManagerDefaultRole";

/// The only value `PolicyClassValues` admits
/// (`smithy_query(query="shape", shape="PolicyClassValues")`), the class whose
/// policies state `Exclusions` without being default policies.
const MULTI_AVAILABILITY_ZONE_CLASS: &str = "MULTI_AVAILABILITY_ZONE_POLICY";

/// Both values `ResourceTypeValues` admits — `VOLUME` to "create snapshots of
/// individual volumes" and `INSTANCE` to "create multi-volume snapshots from
/// the volumes for an instance" (`smithy_query(query="shape",
/// shape="ResourceTypeValues")`), the same two tokens
/// `DefaultPolicyTypeValues` spells a kind of default policy by.
const TARGETS: [&str; 2] = ["VOLUME", "INSTANCE"];

/// The modelled client error a refused parameter is answered with, its
/// `@httpError` status and its `Code`.
const INVALID_REQUEST_EXCEPTION: &str = "InvalidRequestException";
const INVALID_REQUEST_STATUS: u16 = 400;
const INVALID_PARAMETER_CODE: &str = "InvalidParameter";

/// Every `Exclusions` member whose own documentation admits ONE target resource
/// type, in the order `Exclusions` declares them, with a value its shape admits:
/// `ExcludeBootVolumes` and `ExcludeVolumeTypes` are both "[Default and
/// MultiAvailabilityZone policies for EBS snapshots only]"
/// (`smithy_query(query="shape", shape="Exclusions")`), and a policy for EBS
/// snapshots targets volumes. `ExcludeTags`, the third member, documents no
/// target of its own ("the tags of the volumes or instances to exclude"), so it
/// is no row of this table.
fn target_restricted_exclusions() -> Vec<(&'static str, Value)> {
    vec![
        ("ExcludeBootVolumes", json!(true)),
        // `ExcludeVolumeTypesList` is `@length(max: 6)`; two entries sit inside
        // it.
        ("ExcludeVolumeTypes", json!(["gp2", "io1"])),
    ]
}

/// The target every member of that table admits.
const EXCLUSIONS_TARGET: &str = "VOLUME";

/// One emulator: a router carrying only this service, over one shared engine.
///
/// One per case, because "You can create one MultiAvailabilityZone policy per
/// Region" (`smithy_query(query="doc", shape="CreateLifecyclePolicyRequest",
/// member="PolicyClass")`), so each case gets a store of its own.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(engine));
    router
}

/// What the emulator answered: the HTTP status and the JSON body.
struct Answer {
    status: u16,
    body: Value,
}

impl Answer {
    fn policy(&self) -> &Value {
        &self.body["Policy"]
    }

    fn policy_id(&self) -> String {
        self.body["PolicyId"]
            .as_str()
            .unwrap_or_default()
            .to_string()
    }

    /// The wire error code (`__type`), or the empty string on a success.
    fn error_code(&self) -> &str {
        self.body["__type"].as_str().unwrap_or_default()
    }

    fn message(&self) -> &str {
        self.body["Message"]
            .as_str()
            .or_else(|| self.body["message"].as_str())
            .unwrap_or_default()
    }
}

/// A SigV4 credential scope naming this service — what routes the request to dlm.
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
    Answer { status, body }
}

async fn create(router: &MultiServiceRouter, request: Value) -> Answer {
    call(router, "POST", "/policies", Some(request)).await
}

async fn get(router: &MultiServiceRouter, id: &str) -> Answer {
    call(router, "GET", &format!("/policies/{id}"), None).await
}

async fn update(router: &MultiServiceRouter, id: &str, request: Value) -> Answer {
    call(router, "PATCH", &format!("/policies/{id}"), Some(request)).await
}

/// The value at `pointer`, or `Value::Null`.
fn at(value: &Value, pointer: &str) -> Value {
    value.pointer(pointer).cloned().unwrap_or(Value::Null)
}

/// Which KIND of policy a case addresses: the two kinds that may state
/// `Exclusions` at all ("[Default and MultiAvailabilityZone policies only]").
///
/// They differ in WHERE the policy keeps the target it was created with: a
/// default policy in the kind of default policy it is, a MultiAvailabilityZone
/// policy in its stored `PolicyDetails$ResourceTypes`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Default,
    MultiAvailabilityZone,
}

impl Kind {
    fn label(self) -> &'static str {
        match self {
            Kind::Default => "a default policy",
            Kind::MultiAvailabilityZone => "a MultiAvailabilityZone policy",
        }
    }

    /// The configuration a create of this kind of policy, targeting `target`,
    /// states — carrying no `Exclusions`, which each case patches on.
    fn create_configuration(self, target: &str) -> Value {
        match self {
            Kind::Default => json!({"DefaultPolicy": target}),
            Kind::MultiAvailabilityZone => json!({
                "PolicyClass": MULTI_AVAILABILITY_ZONE_CLASS,
                "PolicyDetails": custom_details(target),
            }),
        }
    }

    /// The replacement configuration a case may restate, which states the very
    /// target the policy already holds — the one member an update may not
    /// change.
    fn replacement_details(self, target: &str) -> Value {
        match self {
            Kind::Default => json!({"PolicyLanguage": "SIMPLIFIED", "ResourceType": target}),
            Kind::MultiAvailabilityZone => custom_details(target),
        }
    }
}

/// A complete custom policy configuration targeting `target`: snapshots of
/// volumes, or AMIs of an instance.
fn custom_details(target: &str) -> Value {
    let policy_type = if target == "VOLUME" {
        "EBS_SNAPSHOT_MANAGEMENT"
    } else {
        "IMAGE_MANAGEMENT"
    };
    json!({
        "PolicyType": policy_type,
        "ResourceTypes": [target],
        "TargetTags": [{"Key": "backup", "Value": "daily"}],
        "Schedules": [{
            "Name": "daily",
            "CreateRule": {"Interval": 24, "IntervalUnit": "HOURS"},
            "RetainRule": {"Count": 7},
        }],
    })
}

/// Whether the update under test also restates the replacement configuration:
/// the rule is the same either way, because a replacement may not change the
/// target it restates.
#[derive(Debug, Clone, Copy)]
enum Form {
    /// The exclusion alone, with no `PolicyDetails` at all — the request whose
    /// facts can come only from the stored policy.
    BodyOnly,
    /// The exclusion beside a replacement configuration restating the policy's
    /// own target.
    WithReplacementDetails,
}

impl Form {
    fn label(self) -> &'static str {
        match self {
            Form::BodyOnly => "stating no PolicyDetails",
            Form::WithReplacementDetails => "restating its PolicyDetails",
        }
    }
}

/// A create request carrying `configuration` on top of the members the model
/// marks `@required`.
fn create_request(description: &str, configuration: Value) -> Value {
    let mut request = json!({
        "ExecutionRoleArn": ROLE_ARN,
        "Description": description,
        "State": "ENABLED",
    });
    for (member, value) in configuration
        .as_object()
        .expect("a configuration is a JSON object")
    {
        request[member] = value.clone();
    }
    request
}

/// `text` as a `PolicyDescription`: the member is `@pattern(^[0-9A-Za-z _-]+$)`,
/// so a case name is spelled in the characters it admits.
fn described(text: &str) -> String {
    text.chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, ' ' | '_' | '-') {
                character
            } else {
                '-'
            }
        })
        .collect()
}

/// The refusal wording this service answers for members the resource type a
/// policy targets does not admit: the fixed text, the target in braces and the
/// parameter name of each member refused.
fn invalid_for_target(target: &str, members: &[&str]) -> String {
    format!(
        "The following parameter(s) are invalid for Resource Type {{{target}}}: {}",
        members.join(", ")
    )
}

/// Assert `answer` is the modelled refusal naming exactly `members` for `target`.
fn assert_refused_for_target(case: &str, answer: &Answer, target: &str, members: &[&str]) {
    assert_eq!(
        answer.status, INVALID_REQUEST_STATUS,
        "case {case:?}: expected HTTP {INVALID_REQUEST_STATUS}, got {} with {:?}",
        answer.status, answer.body
    );
    assert!(
        answer.error_code().ends_with(INVALID_REQUEST_EXCEPTION),
        "case {case:?}: expected the modelled {INVALID_REQUEST_EXCEPTION}, got {:?}",
        answer.error_code()
    );
    assert_eq!(
        at(&answer.body, "/Code"),
        json!(INVALID_PARAMETER_CODE),
        "case {case:?}: expected Code {INVALID_PARAMETER_CODE:?}, got {:?}",
        at(&answer.body, "/Code")
    );
    let expected = invalid_for_target(target, members);
    assert_eq!(
        answer.message(),
        expected,
        "case {case:?}: expected {expected:?}, got {:?}",
        answer.message()
    );
}

/// Create a policy of `kind` targeting `target` and answer its id and the
/// configuration a read reports for it.
async fn created_policy(
    router: &MultiServiceRouter,
    case: &str,
    kind: Kind,
    target: &str,
) -> (String, Value) {
    let answer = create(
        router,
        create_request(&described(case), kind.create_configuration(target)),
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "case {case:?}: the subject policy must be created, got {} with {:?}",
        answer.status, answer.body
    );
    let id = answer.policy_id();
    let stored = at(get(router, &id).await.policy(), "/PolicyDetails");
    (id, stored)
}

/// RULE — an update is judged against the target the policy it addresses holds,
/// so a body-level `Exclusions` member that target admits nowhere is refused and
/// changes nothing, while one it admits is applied and read back.
///
/// The rows span both kinds of policy that may state `Exclusions` (so both
/// places a policy keeps its target: a default policy's own member and a
/// MultiAvailabilityZone policy's stored `ResourceTypes`), both target resource
/// types, every `Exclusions` member documented for one of them, and both forms
/// of the update — stating no replacement configuration, which is the request
/// whose facts can only be the stored policy's, and restating one.
#[tokio::test]
async fn an_update_judges_a_body_exclusion_against_the_target_the_policy_holds() {
    for kind in [Kind::Default, Kind::MultiAvailabilityZone] {
        for target in TARGETS {
            for (member, value) in target_restricted_exclusions() {
                for form in [Form::BodyOnly, Form::WithReplacementDetails] {
                    let case = format!(
                        "{member} patched onto {} targeting {target}, {}",
                        kind.label(),
                        form.label()
                    );
                    let case = case.as_str();
                    let router = emulator();
                    let (id, stored) = created_policy(&router, case, kind, target).await;

                    let mut request = json!({"Exclusions": {member: value.clone()}});
                    if matches!(form, Form::WithReplacementDetails) {
                        request["PolicyDetails"] = kind.replacement_details(target);
                    }
                    let answer = update(&router, &id, request).await;
                    let pointer = format!("/PolicyDetails/Exclusions/{member}");

                    if target == EXCLUSIONS_TARGET {
                        assert_eq!(
                            answer.status, 200,
                            "case {case:?}: expected HTTP 200, got {} with {:?}",
                            answer.status, answer.body
                        );
                        let read = get(&router, &id).await;
                        assert_eq!(
                            at(read.policy(), &pointer),
                            value,
                            "case {case:?}: expected {pointer} to report {value:?} after the \
                             update, got {:?}",
                            at(read.policy(), &pointer)
                        );
                    } else {
                        let named = format!("Exclusions.{member}");
                        assert_refused_for_target(case, &answer, target, &[named.as_str()]);
                        assert_eq!(
                            at(get(&router, &id).await.policy(), "/PolicyDetails"),
                            stored,
                            "case {case:?}: a refused update must leave the stored policy as it \
                             was, got {:?}",
                            at(get(&router, &id).await.policy(), "/PolicyDetails")
                        );
                    }
                }
            }
        }
    }
}

/// The same rule on both write paths: the combination a create refuses for a
/// policy is refused, word for word, by an update of a policy of that very
/// shape — so no policy can be mutated into a configuration no create would
/// have accepted.
///
/// The rows span both kinds of policy and every member of the table, each on
/// the target that admits it nowhere.
#[tokio::test]
async fn a_create_and_an_update_refuse_the_same_combination_alike() {
    let refused_target = TARGETS
        .into_iter()
        .find(|target| *target != EXCLUSIONS_TARGET)
        .expect("the table's member is admitted by one of the two targets only");
    for kind in [Kind::Default, Kind::MultiAvailabilityZone] {
        for (member, value) in target_restricted_exclusions() {
            let case = format!(
                "{member} on {} targeting {refused_target}",
                kind.label()
            );
            let case = case.as_str();
            let named = format!("Exclusions.{member}");
            let router = emulator();

            // The create of the whole configuration at once.
            let mut configuration = kind.create_configuration(refused_target);
            configuration["Exclusions"] = json!({member: value.clone()});
            let created = create(&router, create_request(&described(case), configuration)).await;
            assert_refused_for_target(case, &created, refused_target, &[named.as_str()]);

            // And the update that would reach the same configuration in two
            // steps: the same status, code and message.
            let (id, _) = created_policy(&router, case, kind, refused_target).await;
            let patched = update(&router, &id, json!({"Exclusions": {member: value}})).await;
            assert_refused_for_target(case, &patched, refused_target, &[named.as_str()]);
            assert_eq!(
                patched.message(),
                created.message(),
                "case {case:?}: both write paths must state the refusal alike, got {:?} and {:?}",
                created.message(),
                patched.message()
            );
            assert_eq!(
                at(get(&router, &id).await.policy(), "/PolicyDetails/Exclusions"),
                Value::Null,
                "case {case:?}: a refused update must store no exclusions, got {:?}",
                at(get(&router, &id).await.policy(), "/PolicyDetails/Exclusions")
            );
        }
    }
}

/// An update stating SEVERAL members the stored target admits nowhere is refused
/// naming every one of them, once each, in the order `Exclusions` declares them.
#[tokio::test]
async fn an_update_refuses_every_exclusion_the_stored_target_does_not_admit() {
    for kind in [Kind::Default, Kind::MultiAvailabilityZone] {
        let refused_target = TARGETS
            .into_iter()
            .find(|target| *target != EXCLUSIONS_TARGET)
            .expect("one of the two targets admits the table's members nowhere");
        let case = format!(
            "every target-restricted exclusion at once on {} targeting {refused_target}",
            kind.label()
        );
        let case = case.as_str();
        let router = emulator();
        let (id, stored) = created_policy(&router, case, kind, refused_target).await;

        let mut exclusions = serde_json::Map::new();
        let mut named = Vec::new();
        for (member, value) in target_restricted_exclusions() {
            exclusions.insert(member.to_string(), value);
            named.push(format!("Exclusions.{member}"));
        }
        let answer = update(
            &router,
            &id,
            json!({"Exclusions": Value::Object(exclusions)}),
        )
        .await;
        let named: Vec<&str> = named.iter().map(String::as_str).collect();
        assert_refused_for_target(case, &answer, refused_target, &named);
        assert_eq!(
            at(get(&router, &id).await.policy(), "/PolicyDetails"),
            stored,
            "case {case:?}: a refused update must leave the stored policy as it was, got {:?}",
            at(get(&router, &id).await.policy(), "/PolicyDetails")
        );
    }
}
