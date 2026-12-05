// SPDX-License-Identifier: CC0-1.0

//! A policy is EITHER a default policy OR a policy of a class, never both, end to
//! end over HTTP.
//!
//! The rule under test: the class a create states is what makes the policy it
//! creates a MultiAvailabilityZone policy, and the model says such a policy is not
//! a default policy (`LifecyclePolicy$DefaultPolicy` reports "`false` - the policy
//! is a custom policy or a MultiAvailabilityZone policy",
//! `smithy_query(query="shape", shape="LifecyclePolicy")`). The
//! `[Default policies only]` parameters therefore belong to no policy of that
//! class, and the member that states WHICH kind of default policy to create —
//! `CreateLifecyclePolicyRequest$DefaultPolicy`, itself documented
//! "[Default policies only] Specify the type of default policy to create" — is one
//! of them, so a create stating any of them beside a class is refused with the
//! modelled `InvalidRequestException`, naming every place it stated one, and
//! stores nothing. Only the member whose sentence names that class beside the
//! default ones is admitted: `Exclusions` is "[Default and MultiAvailabilityZone
//! policies only]".
//!
//! What follows from it, and is asserted here: no stored policy reports
//! `DefaultPolicy: true` beside a `PolicyClass`, no stored policy reports both
//! statements of the same cross-Region copy setting, and the `defaultPolicyType`
//! and `policyClass` filters never select the same policy.
//!
//! The rows span what the rule generalises over: every member of the
//! `[Default policies only]` set, the admitted one included, each in both places a
//! request can state it (the request body and the `PolicyDetails` structure, which
//! spells the type member `ResourceType`), over string, integer, boolean, list and
//! structure values — and, for each refused row, the same parameter accepted for a
//! policy that states no class.
//!
//! Every case drives the router, so each one exercises routing, deserialization,
//! the handler, the persisted record and serialization — the same path a client
//! takes.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_dlm_dlm_20180112::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The one class `PolicyClassValues` declares (`smithy_query(query="shape",
/// shape="PolicyClassValues")`), which "Creates a MultiAvailabilityZone policy".
const MULTI_AVAILABILITY_ZONE_POLICY: &str = "MULTI_AVAILABILITY_ZONE_POLICY";

/// The modelled client error this service answers for a refused parameter, and
/// its `@httpError` status.
const INVALID_REQUEST_EXCEPTION: &str = "InvalidRequestException";
const INVALID_REQUEST_STATUS: u16 = 400;

/// How this service names the kind of policy the refused parameters belong to,
/// the `[Default policies only]` sentence read back to the caller.
const DEFAULT_POLICIES_ONLY: &str = "supported for default policies only.";

/// An `ExecutionRoleArn` satisfying `^arn:aws(-[a-z]{1,4}){0,2}:iam::\d+:role/`
/// in the emulator's own account, so `iam:PassRole` is granted.
fn role_arn() -> String {
    format!(
        "arn:aws:iam::{}:role/AWSDataLifecycleManagerDefaultRole",
        engine::emulator_account_id()
    )
}

/// One emulator: a router carrying only this service, over one shared engine.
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
        self.body["Message"].as_str().unwrap_or_default()
    }

    /// The summaries `GetLifecyclePolicies` reported.
    fn summaries(&self) -> Vec<Value> {
        self.body["Policies"]
            .as_array()
            .cloned()
            .unwrap_or_default()
    }

    fn listed_ids(&self) -> Vec<String> {
        self.summaries()
            .iter()
            .map(|summary| summary["PolicyId"].as_str().unwrap_or_default().to_string())
            .collect()
    }
}

/// A SigV4 credential scope naming this service in `region` — what makes a call a
/// call to that region's endpoint.
fn signed_for(region: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{region}/dlm/aws4_request, \
         SignedHeaders=host, Signature=abc"
    )
}

async fn call(
    router: &MultiServiceRouter,
    region: &str,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> Answer {
    let payload = body.map(|value| value.to_string()).unwrap_or_default();
    let mut builder = ::http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", format!("dlm.{region}.amazonaws.com"))
        .header("authorization", signed_for(region));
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

async fn create(router: &MultiServiceRouter, region: &str, request: Value) -> Answer {
    call(router, region, "POST", "/policies", Some(request)).await
}

async fn get(router: &MultiServiceRouter, region: &str, id: &str) -> Answer {
    call(router, region, "GET", &format!("/policies/{id}"), None).await
}

async fn list(router: &MultiServiceRouter, region: &str, query: &str) -> Answer {
    call(router, region, "GET", &format!("/policies{query}"), None).await
}

fn at(value: &Value, pointer: &str) -> Value {
    value.pointer(pointer).cloned().unwrap_or(Value::Null)
}

/// A create request carrying `extra` on top of the three members the model marks
/// `@required`. The description is spelled in the characters
/// `PolicyDescription`'s `@pattern(^[0-9A-Za-z _-]+$)` admits, so a case name is
/// never what gets refused.
fn request(description: &str, extra: Value) -> Value {
    let spelled: String = description
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, ' ' | '_' | '-') {
                character
            } else {
                '-'
            }
        })
        .collect();
    let mut body = json!({
        "ExecutionRoleArn": role_arn(),
        "Description": spelled,
        "State": "ENABLED",
    });
    for (member, value) in extra.as_object().expect("the extra members are an object") {
        body[member] = value.clone();
    }
    body
}

/// A custom EBS snapshot policy's `PolicyDetails` — the configuration a policy of
/// the class is created from (as `policy_class.rs` pins).
fn snapshot_details() -> Value {
    json!({
        "PolicyType": "EBS_SNAPSHOT_MANAGEMENT",
        "ResourceTypes": ["VOLUME"],
        "TargetTags": [{"Key": "backup", "Value": "daily"}],
        "Schedules": [{
            "Name": "daily",
            "CreateRule": {"Interval": 24, "IntervalUnit": "HOURS"},
            "RetainRule": {"Count": 7},
        }],
    })
}

/// The language a DEFAULT policy's configuration structure is written in
/// (`smithy_query(query="doc", shape="PolicyDetails", member="PolicyLanguage")`:
/// `SIMPLIFIED` "To create a default or MultiAvailabilityZone policy").
const SIMPLIFIED: &str = "SIMPLIFIED";

/// One parameter of the `[Default policies only]` set, in one of the two places a
/// request can state it.
struct Parameter {
    /// The member name the refusal must name: the request-body name, or the
    /// structure one qualified by `PolicyDetails.`.
    named: String,
    /// The create members that state it beside the class.
    classed: Value,
    /// The create members that state the same parameter for a policy of no class,
    /// which is a default policy and admits it.
    classless: Value,
    /// Whether a policy of the class admits it: true for the one member whose
    /// sentence names that class beside the default ones.
    admitted_by_the_class: bool,
}

/// Every member of the `[Default policies only]` set, by the wire name each of the
/// two places spells it with and a value of the type the model gives it.
///
/// Source: `smithy_query(query="shape", shape="CreateLifecyclePolicyRequest")` and
/// `smithy_query(query="shape", shape="PolicyDetails")`. Each member's
/// documentation opens "[Default policies only]" bar `Exclusions`, which is
/// "[Default and MultiAvailabilityZone policies only]". The type of default policy
/// to create is `DefaultPolicy` in the request body and `ResourceType` inside the
/// structure.
fn default_policy_only_parameters() -> Vec<(&'static str, &'static str, Value, bool)> {
    vec![
        // (body member, structure member, value, admitted for a policy of the class)
        ("DefaultPolicy", "ResourceType", json!("VOLUME"), false),
        ("CreateInterval", "CreateInterval", json!(3), false),
        ("RetainInterval", "RetainInterval", json!(7), false),
        ("CopyTags", "CopyTags", json!(true), false),
        (
            "CrossRegionCopyTargets",
            "CrossRegionCopyTargets",
            json!([{"TargetRegion": "us-east-1"}]),
            false,
        ),
        ("ExtendDeletion", "ExtendDeletion", json!(true), false),
        (
            "Exclusions",
            "Exclusions",
            json!({"ExcludeBootVolumes": true, "ExcludeVolumeTypes": ["gp2"]}),
            true,
        ),
    ]
}

/// The table: every parameter of the set, stated in the request body and then
/// inside the configuration structure.
///
/// Beside each row's classed request stands the same parameter stated for a
/// policy of NO class — a default policy, which admits it — written in the form
/// that place takes: the request body states the type of default policy as
/// `DefaultPolicy`, and the structure states it as a `SIMPLIFIED` configuration's
/// `ResourceType`.
fn parameters_in_both_places() -> Vec<Parameter> {
    let classed_details = json!({
        "PolicyClass": MULTI_AVAILABILITY_ZONE_POLICY,
        "PolicyDetails": snapshot_details(),
    });
    let mut rows = Vec::new();
    for (body_member, details_member, value, admitted_by_the_class) in
        default_policy_only_parameters()
    {
        rows.push(Parameter {
            named: body_member.to_string(),
            classed: with(&classed_details, &json!({body_member: value.clone()})),
            classless: with(
                &json!({"DefaultPolicy": "VOLUME"}),
                &json!({body_member: value.clone()}),
            ),
            admitted_by_the_class,
        });

        let mut classed = snapshot_details();
        classed[details_member] = value.clone();
        let mut classless = json!({"PolicyLanguage": SIMPLIFIED, "ResourceType": "VOLUME"});
        classless[details_member] = value;
        rows.push(Parameter {
            named: format!("PolicyDetails.{details_member}"),
            classed: with(&classed_details, &json!({"PolicyDetails": classed})),
            classless: json!({"PolicyDetails": classless}),
            admitted_by_the_class,
        });
    }
    rows
}

/// `base` with the members of `extra` written over it.
fn with(base: &Value, extra: &Value) -> Value {
    let mut merged = base.clone();
    for (member, value) in extra.as_object().expect("the members are an object") {
        merged[member] = value.clone();
    }
    merged
}

/// RULE — a create stating a `[Default policies only]` parameter beside a class is
/// refused naming it, the type member `DefaultPolicy` included, and stores
/// nothing; the one member the class's own sentence admits is accepted. The same
/// parameter stated for a policy that names no class is accepted, so what the
/// refusal turns on is the class and not the parameter.
#[tokio::test]
async fn a_policy_of_the_class_states_no_default_policy_only_parameter() {
    let router = emulator();
    // Every refused create stores nothing, so one region holds them all; the
    // accepted rows get regions of their own, the class being bounded per Region.
    let refused_in = "eu-west-1";
    let class_regions = ["us-east-1", "us-west-2", "ap-northeast-1", "ca-central-1"];
    let mut accepted_rows = 0usize;

    for Parameter {
        named,
        classed,
        classless,
        admitted_by_the_class,
    } in parameters_in_both_places()
    {
        let case = format!("a policy of the class stating {named}");

        if admitted_by_the_class {
            let region = class_regions
                .get(accepted_rows)
                .copied()
                .expect("one region per accepted row");
            accepted_rows += 1;
            let answer = create(&router, region, request(&case, classed)).await;
            assert_eq!(
                answer.status, 200,
                "case {case:?}: the class's own sentence admits {named}, expected HTTP 200, \
                 got {} with {:?}",
                answer.status, answer.body
            );
            let read = get(&router, region, &answer.policy_id()).await;
            assert_eq!(
                at(read.policy(), "/DefaultPolicy"),
                json!(false),
                "case {case:?}: a policy of the class is not a default policy, got {:?}",
                at(read.policy(), "/DefaultPolicy")
            );
            assert_eq!(
                at(read.policy(), "/PolicyClass"),
                json!(MULTI_AVAILABILITY_ZONE_POLICY),
                "case {case:?}: the read must report the stored class, got {:?}",
                at(read.policy(), "/PolicyClass")
            );
            continue;
        }

        let held_before = list(&router, refused_in, "").await.listed_ids();
        let answer = create(&router, refused_in, request(&case, classed)).await;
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
        assert!(
            answer.message().contains(&named) && answer.message().contains(DEFAULT_POLICIES_ONLY),
            "case {case:?}: the refusal must name {named:?} and the kind of policy it \
             belongs to, got {:?}",
            answer.message()
        );
        assert_eq!(
            list(&router, refused_in, "").await.listed_ids(),
            held_before,
            "case {case:?}: a refused create must store nothing, got {:?}",
            list(&router, refused_in, "").await.body
        );

        // And the same parameter, stated for a policy that names no class, is
        // accepted: it is the class that refuses it, not the parameter.
        let accepted = create(
            &router,
            refused_in,
            request(&format!("a default policy stating {named}"), classless),
        )
        .await;
        assert_eq!(
            accepted.status, 200,
            "case {named:?}: a default policy states the same parameter, expected HTTP 200, \
             got {} with {:?}",
            accepted.status, accepted.body
        );
        let read = get(&router, refused_in, &accepted.policy_id()).await;
        assert_eq!(
            at(read.policy(), "/DefaultPolicy"),
            json!(true),
            "case {named:?}: the policy it created is a default policy, got {:?}",
            at(read.policy(), "/DefaultPolicy")
        );
        assert_eq!(
            at(read.policy(), "/PolicyClass"),
            Value::Null,
            "case {named:?}: a default policy carries no class, got {:?}",
            at(read.policy(), "/PolicyClass")
        );
    }

    assert!(
        accepted_rows > 0,
        "the table must exercise the member the class's own sentence admits"
    );
}

/// RULE, what follows for every read — no stored policy is a default policy AND a
/// policy of a class, so none reports `DefaultPolicy: true` beside a `PolicyClass`,
/// none reports both statements of its cross-Region copy settings, and the
/// `defaultPolicyType` and `policyClass` filters select disjoint sets.
#[tokio::test]
async fn no_stored_policy_is_both_a_default_policy_and_a_policy_of_the_class() {
    let router = emulator();
    let region = "us-east-1";

    // The two kinds, side by side in one region: the class is what tells them
    // apart, and a default policy states none.
    let classed = create(
        &router,
        region,
        request(
            "a MultiAvailabilityZone policy",
            json!({
                "PolicyClass": MULTI_AVAILABILITY_ZONE_POLICY,
                "PolicyDetails": snapshot_details(),
                "CrossRegionCopyConfiguration": {
                    "CopyInterval": {"Interval": 1, "IntervalUnit": "HOURS"},
                    "Destinations": [{"TargetRegion": "eu-west-1"}],
                },
            }),
        ),
    )
    .await;
    assert_eq!(
        classed.status, 200,
        "the policy of the class must be created, got {} with {:?}",
        classed.status, classed.body
    );
    let classed = classed.policy_id();

    let defaulted = create(
        &router,
        region,
        request(
            "a default VOLUME policy",
            json!({
                "DefaultPolicy": "VOLUME",
                "CrossRegionCopyTargets": [{"TargetRegion": "us-west-2"}],
            }),
        ),
    )
    .await;
    assert_eq!(
        defaulted.status, 200,
        "the default policy must be created, got {} with {:?}",
        defaulted.status, defaulted.body
    );
    let defaulted = defaulted.policy_id();

    // Neither policy makes both statements of the same setting, and neither is
    // reported as both kinds.
    for (case, id, is_default, copy_targets, copy_configuration) in [
        ("the policy of the class", &classed, false, false, true),
        ("the default policy", &defaulted, true, true, false),
    ] {
        let read = get(&router, region, id).await;
        assert_eq!(
            at(read.policy(), "/DefaultPolicy"),
            json!(is_default),
            "case {case:?}: expected DefaultPolicy {is_default}, got {:?}",
            at(read.policy(), "/DefaultPolicy")
        );
        assert_eq!(
            at(read.policy(), "/PolicyClass") == json!(MULTI_AVAILABILITY_ZONE_POLICY),
            !is_default,
            "case {case:?}: a default policy carries no class and a policy of the class is \
             no default policy, got {:?}",
            at(read.policy(), "/PolicyClass")
        );
        assert_eq!(
            at(read.policy(), "/PolicyDetails/CrossRegionCopyTargets") != Value::Null,
            copy_targets,
            "case {case:?}: expected CrossRegionCopyTargets reported: {copy_targets}, got {:?}",
            at(read.policy(), "/PolicyDetails/CrossRegionCopyTargets")
        );
        assert_eq!(
            at(read.policy(), "/PolicyDetails/CrossRegionCopyConfiguration") != Value::Null,
            copy_configuration,
            "case {case:?}: expected CrossRegionCopyConfiguration reported: \
             {copy_configuration}, got {:?}",
            at(read.policy(), "/PolicyDetails/CrossRegionCopyConfiguration")
        );
    }

    // Every summary the region reports agrees: no policy is both.
    for summary in list(&router, region, "").await.summaries() {
        assert!(
            !(at(&summary, "/DefaultPolicy") == json!(true)
                && at(&summary, "/PolicyClass") != Value::Null),
            "case {:?}: no summary may report a default policy of a class, got {summary:?}",
            at(&summary, "/PolicyId")
        );
    }

    // And the two filters select disjoint sets: every value of
    // `DefaultPoliciesTypeValues` (`smithy_query(query="shape",
    // shape="DefaultPoliciesTypeValues")`) against the one class value.
    for default_policy_type in ["VOLUME", "INSTANCE", "ALL"] {
        let by_type = list(
            &router,
            region,
            &format!("?defaultPolicyType={default_policy_type}"),
        )
        .await;
        assert_eq!(
            by_type.status, 200,
            "case {default_policy_type:?}: expected HTTP 200 from GetLifecyclePolicies, got \
             {} with {:?}",
            by_type.status, by_type.body
        );
        let by_class = list(
            &router,
            region,
            &format!("?policyClass={MULTI_AVAILABILITY_ZONE_POLICY}"),
        )
        .await;
        assert_eq!(
            by_class.listed_ids(),
            vec![classed.clone()],
            "case {default_policy_type:?}: the class filter must select the policy of the \
             class alone, got {:?}",
            by_class.body
        );
        assert!(
            !by_type.listed_ids().contains(&classed),
            "case {default_policy_type:?}: defaultPolicyType must select no policy of a \
             class, got {:?}",
            by_type.listed_ids()
        );
        assert_eq!(
            by_type.listed_ids().contains(&defaulted),
            default_policy_type != "INSTANCE",
            "case {default_policy_type:?}: defaultPolicyType must select the default VOLUME \
             policy for every value but the other type, got {:?}",
            by_type.listed_ids()
        );
    }

    // The update path reads the same two facts off the stored policy, so the set
    // stays refused for a policy of the class and accepted for a default one.
    let patched = call(
        &router,
        region,
        "PATCH",
        &format!("/policies/{classed}"),
        Some(json!({"CrossRegionCopyTargets": [{"TargetRegion": "ap-south-1"}]})),
    )
    .await;
    assert_eq!(
        patched.status, INVALID_REQUEST_STATUS,
        "patching a default-only parameter onto a policy of the class must be refused, got \
         {} with {:?}",
        patched.status, patched.body
    );
    assert_eq!(
        at(
            get(&router, region, &classed).await.policy(),
            "/PolicyDetails/CrossRegionCopyTargets"
        ),
        Value::Null,
        "a refused update must leave the policy of the class holding no destination list"
    );

    let patched = call(
        &router,
        region,
        "PATCH",
        &format!("/policies/{defaulted}"),
        Some(json!({"CrossRegionCopyTargets": [{"TargetRegion": "ap-south-1"}]})),
    )
    .await;
    assert_eq!(
        patched.status, 200,
        "the same patch of a default policy must be accepted, got {} with {:?}",
        patched.status, patched.body
    );
    assert_eq!(
        at(
            get(&router, region, &defaulted).await.policy(),
            "/PolicyDetails/CrossRegionCopyTargets"
        ),
        json!([{"TargetRegion": "ap-south-1"}]),
        "the default policy must report the destination list the update stated"
    );
}

/// RULE, the pair the two kinds would state together — a create naming the class
/// beside the type of default policy to create describes no one kind of policy,
/// whichever OTHER members it carries and whether or not it carries a
/// configuration structure at all, so it is refused naming every
/// `[Default policies only]` parameter it stated and no record is left holding
/// both statements of its cross-Region copy settings.
#[tokio::test]
async fn naming_the_class_beside_the_type_of_default_policy_is_refused_wherever_it_is_stated() {
    let router = emulator();
    let region = "ap-south-1";
    let copy_configuration = json!({
        "CopyInterval": {"Interval": 1, "IntervalUnit": "HOURS"},
        "Destinations": [{"TargetRegion": "eu-west-1"}],
    });
    let copy_targets = json!([{"TargetRegion": "us-west-2"}]);

    let cases: Vec<(&str, Value, Vec<&str>)> = vec![
        (
            "the class beside the type alone",
            json!({
                "PolicyClass": MULTI_AVAILABILITY_ZONE_POLICY,
                "DefaultPolicy": "VOLUME",
            }),
            vec!["DefaultPolicy"],
        ),
        (
            "the class beside the type and both cross-Region copy members",
            json!({
                "PolicyClass": MULTI_AVAILABILITY_ZONE_POLICY,
                "DefaultPolicy": "VOLUME",
                "CrossRegionCopyTargets": copy_targets.clone(),
                "CrossRegionCopyConfiguration": copy_configuration.clone(),
            }),
            vec!["DefaultPolicy", "CrossRegionCopyTargets"],
        ),
        (
            "the class beside the type, with the rest of the set in the structure",
            json!({
                "PolicyClass": MULTI_AVAILABILITY_ZONE_POLICY,
                "DefaultPolicy": "INSTANCE",
                "PolicyDetails": {
                    "PolicyLanguage": SIMPLIFIED,
                    "CreateInterval": 2,
                    "CrossRegionCopyTargets": copy_targets,
                },
            }),
            vec![
                "DefaultPolicy",
                "PolicyDetails.CreateInterval",
                "PolicyDetails.CrossRegionCopyTargets",
            ],
        ),
    ];

    for (case, stated, named) in cases {
        let answer = create(&router, region, request(case, stated)).await;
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
        for parameter in &named {
            assert!(
                answer.message().contains(parameter),
                "case {case:?}: the refusal must name {parameter:?}, got {:?}",
                answer.message()
            );
        }
        assert!(
            answer.message().contains(DEFAULT_POLICIES_ONLY),
            "case {case:?}: the refusal must name the kind of policy those parameters \
             belong to, got {:?}",
            answer.message()
        );
        assert_eq!(
            list(&router, region, "").await.listed_ids(),
            Vec::<String>::new(),
            "case {case:?}: a refused create must store nothing, got {:?}",
            list(&router, region, "").await.body
        );
    }

    // The class on its own still creates a policy, and that policy states its
    // cross-Region copies in the one member its class admits.
    let created = create(
        &router,
        region,
        request(
            "the class on its own",
            json!({
                "PolicyClass": MULTI_AVAILABILITY_ZONE_POLICY,
                "PolicyDetails": snapshot_details(),
                "CrossRegionCopyConfiguration": copy_configuration.clone(),
            }),
        ),
    )
    .await;
    assert_eq!(
        created.status, 200,
        "the class on its own must create a policy, got {} with {:?}",
        created.status, created.body
    );
    let read = get(&router, region, &created.policy_id()).await;
    assert_eq!(
        at(read.policy(), "/PolicyDetails/CrossRegionCopyConfiguration"),
        copy_configuration,
        "the read must report the copy settings the class admits, got {:?}",
        at(read.policy(), "/PolicyDetails/CrossRegionCopyConfiguration")
    );
    assert_eq!(
        at(read.policy(), "/PolicyDetails/CrossRegionCopyTargets"),
        Value::Null,
        "one policy may not report both statements of its cross-Region copies, got {:?}",
        at(read.policy(), "/PolicyDetails/CrossRegionCopyTargets")
    );
    assert_eq!(
        at(read.policy(), "/DefaultPolicy"),
        json!(false),
        "a policy of the class is not a default policy, got {:?}",
        at(read.policy(), "/DefaultPolicy")
    );
}
