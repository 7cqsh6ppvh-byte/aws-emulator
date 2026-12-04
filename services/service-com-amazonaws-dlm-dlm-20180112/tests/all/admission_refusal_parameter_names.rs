// SPDX-License-Identifier: CC0-1.0

//! How the member-admission refusals NAME the parameter they refuse, end to end
//! over HTTP.
//!
//! The rule under test: in the parameter names an `InvalidRequestException`
//! reports, a refused member is named by the model's own member name, qualified
//! by the structure that carries it and subscripted onto every collection on the
//! way to it (`PolicyDetails.Schedules[1].CreateRule.Scripts`, 1-based as the
//! validation path a request is walked along numbers a list element), whichever
//! layer refused the request — the constraint walk that precedes the handler, the
//! cross-member rules of a schedule, or the tables that judge which members the
//! policy's TARGET resource type and its POLICY TYPE admit. So one member is
//! named one way however it was refused, a member nested in a list element is
//! locatable, and two structures that declare the same member name are told
//! apart by the path.
//!
//! The member names, the structures that carry them and the list bounds are the
//! model's (`smithy_query(query="shape", shape="PolicyDetails")`,
//! `shape="Schedule"`, `shape="CreateRule"`, `shape="CrossRegionCopyRule"`,
//! `shape="Exclusions"`, `shape="ScheduleList"`,
//! `shape="CrossRegionCopyRules"`); the refusal classes are
//! `InvalidRequestException` / 400 / `Code` `InvalidParameter`.
//!
//! The rows span what the rule generalises over: every `PolicyDetails` member
//! two different refusal families can refuse on one operation, a member of a
//! schedule's creation rule at every position `ScheduleList` admits, a member of
//! a cross-Region copy rule at every position that list admits, the same member
//! name declared by two different structures, and both places a request may state
//! its `Exclusions` in.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_dlm_dlm_20180112::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The region these requests are signed for.
const REGION: &str = "us-west-2";

/// The modelled client error this service answers for a refused parameter, its
/// `@httpError` status and its `Code`.
const INVALID_REQUEST_EXCEPTION: &str = "InvalidRequestException";
const INVALID_REQUEST_STATUS: u16 = 400;
const INVALID_PARAMETER_CODE: &str = "InvalidParameter";

/// The request member that carries a policy's configuration, which every
/// configuration member is named through.
const POLICY_DETAILS: &str = "PolicyDetails";

/// The request-BODY member a default policy may state its exclusions in, the
/// alternative to the one nested in the configuration structure.
const EXCLUSIONS: &str = "Exclusions";

/// `PolicyTypeValues` members, verbatim from the model
/// (`smithy_query(query="shape", shape="PolicyTypeValues")`).
const SNAPSHOT_POLICY_TYPE: &str = "EBS_SNAPSHOT_MANAGEMENT";
const IMAGE_POLICY_TYPE: &str = "IMAGE_MANAGEMENT";
const EVENT_BASED_POLICY_TYPE: &str = "EVENT_BASED_POLICY";

/// `ResourceTypeValues` members, which are also the two kinds of default policy
/// `DefaultPolicyTypeValues` spells (`smithy_query(query="shape",
/// shape="ResourceTypeValues")`).
const VOLUME_TARGET: &str = "VOLUME";
const INSTANCE_TARGET: &str = "INSTANCE";

/// `ScheduleList` is `@length(min: 1, max: 4)`, so position 4 is the last one a
/// schedule can be refused at.
const MAX_SCHEDULES: usize = 4;

/// `Schedule$CrossRegionCopyRules` is `@length(min: 0, max: 3)`.
const MAX_COPY_RULES: usize = 3;

/// A creation interval `CreateRule$Interval`'s documentation publishes ("The
/// supported values are 1, 2, 3, 4, 6, 8, 12, and 24") and the one unit
/// `IntervalUnitValues` offers.
const CREATE_INTERVAL: i32 = 24;
const CREATE_INTERVAL_UNIT: &str = "HOURS";

/// `PolicyDetails$PolicyLanguage`: "`SIMPLIFIED` To create a default policy."
const DEFAULT_POLICY_LANGUAGE: &str = "SIMPLIFIED";

/// An `ExecutionRoleArn` satisfying `^arn:aws(-[a-z]{1,3}){0,2}:iam::\d+:role/`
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

    /// The names `RequiredParameters` reports, empty when the member is unset.
    fn required_parameters(&self) -> Vec<String> {
        self.body["RequiredParameters"]
            .as_array()
            .map(|names| {
                names
                    .iter()
                    .map(|name| name.as_str().unwrap_or_default().to_string())
                    .collect()
            })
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

/// `CreateLifecyclePolicy` with `members` merged into the request body on top of
/// the identity every row carries.
async fn create(router: &MultiServiceRouter, description: &str, members: Value) -> Answer {
    let mut request = json!({
        "ExecutionRoleArn": role_arn(),
        "Description": description,
        "State": "ENABLED",
    });
    for (member, value) in members.as_object().expect("the row states members") {
        request[member] = value.clone();
    }
    call(router, "POST", "/policies", Some(request)).await
}

/// The name a refusal gives the element at `position` (1-based) of the
/// collection named `collection`.
fn element(collection: &str, position: usize) -> String {
    format!("{collection}[{position}]")
}

/// The name a refusal gives `member` of the structure named `container`.
fn member_of(container: &str, member: &str) -> String {
    format!("{container}.{member}")
}

/// The name a refusal gives the schedule at `position` of
/// `PolicyDetails$Schedules`.
fn schedule_at(position: usize) -> String {
    element(&member_of(POLICY_DETAILS, "Schedules"), position)
}

/// Whether `name` is spelled by the convention under test: it starts at a member
/// of the REQUEST (the configuration structure, or the body `Exclusions`), and
/// every collection element on the way is subscripted rather than left as a
/// dotted segment, so no segment is a bare index.
fn named_by_the_convention(name: &str) -> bool {
    let rooted = name.starts_with(&format!("{POLICY_DETAILS}."))
        || name.starts_with(&format!("{EXCLUSIONS}."));
    let subscripted = name
        .split('.')
        .all(|segment| !segment.starts_with(|first: char| first.is_ascii_digit()));
    rooted && subscripted
}

/// Which wording a refusal lists its parameter names in — the names are the rule
/// under test, the wording belongs to the tests that pin each family's prose.
#[derive(Debug, Clone, Copy)]
enum Listing {
    /// A member-admission refusal: the fact it was decided on in braces, then
    /// the parameters.
    AfterTheDecidingValue,
    /// A kind-of-policy refusal: the parameters, then the kind of policy that
    /// takes them.
    BeforeTheKindOfPolicy,
}

/// The parameter names `message` lists, or `None` when it is not a refusal of
/// that family at all.
fn listed_names(message: &str, listing: Listing) -> Option<&str> {
    match listing {
        Listing::AfterTheDecidingValue => message.split_once("}: ").map(|(_, names)| names),
        Listing::BeforeTheKindOfPolicy => {
            let tail = message
                .strip_prefix("The parameters ")
                .or_else(|| message.strip_prefix("The parameter "))?;
            tail.split_once(" are supported for ")
                .or_else(|| tail.split_once(" is supported for "))
                .map(|(names, _)| names)
        }
    }
}

/// The parameter names a refusal reports, having asserted the refusal's class,
/// status and code and that each name follows the convention.
fn refused_names(case: &str, answer: &Answer, listing: Listing) -> Vec<String> {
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
        answer.body["Code"].as_str().unwrap_or_default(),
        INVALID_PARAMETER_CODE,
        "case {case:?}: expected Code {INVALID_PARAMETER_CODE:?}, got {:?}",
        answer.body["Code"]
    );
    let message = answer.message();
    let listed = listed_names(message, listing).unwrap_or_else(|| {
        panic!("case {case:?}: expected a {listing:?} refusal, got {message:?}")
    });
    let names: Vec<String> = listed.split(", ").map(str::to_string).collect();
    for name in &names {
        assert!(
            named_by_the_convention(name),
            "case {case:?}: expected every refused parameter to be named from a request \
             member with every element subscripted, got {name:?} in {message:?}"
        );
    }
    names
}

/// A schedule the service accepts on its own: an interval-driven creation rule
/// and count-based retention of more than one snapshot, which is the floor a rule
/// acting on retained snapshots raises.
fn good_schedule(name: &str) -> Value {
    json!({
        "Name": name,
        "CreateRule": {"Interval": CREATE_INTERVAL, "IntervalUnit": CREATE_INTERVAL_UNIT},
        "RetainRule": {"Count": 2},
    })
}

/// `subject` as the element at `position` of `Schedules`, behind as many
/// acceptable schedules as it takes to put it there.
fn schedules_at(position: usize, subject: Value) -> Value {
    let mut schedules: Vec<Value> = (1..position)
        .map(|leading| good_schedule(&format!("leading-{leading}")))
        .collect();
    schedules.push(subject);
    Value::Array(schedules)
}

/// A complete custom configuration of `policy_type` targeting `target` and
/// carrying `schedules`.
fn custom_details(policy_type: &str, target: &str, schedules: Value) -> Value {
    json!({
        "PolicyType": policy_type,
        // `ResourceTypeValuesList` is `@length(min: 1, max: 1)`.
        "ResourceTypes": [target],
        "TargetTags": [{"Key": "backup", "Value": "daily"}],
        "Schedules": schedules,
    })
}

/// A complete custom snapshot configuration targeting `target` with one schedule.
fn snapshot_details(target: &str) -> Value {
    custom_details(
        SNAPSHOT_POLICY_TYPE,
        target,
        json!([good_schedule("daily")]),
    )
}

/// An event-based policy's configuration: the event that activates it and the
/// action it performs, which is what such a policy is built from.
fn event_based_details() -> Value {
    json!({
        "PolicyType": EVENT_BASED_POLICY_TYPE,
        "EventSource": event_source(),
        "Actions": actions(),
    })
}

fn event_source() -> Value {
    json!({
        "Type": "MANAGED_CWE",
        "Parameters": {
            "EventType": "shareSnapshot",
            "SnapshotOwner": ["000000000000"],
            "DescriptionRegex": "^.*$",
        },
    })
}

fn actions() -> Value {
    json!([{
        "Name": "copy",
        "CrossRegionCopy": [{
            "Target": "eu-west-1",
            "EncryptionConfiguration": {"Encrypted": false},
        }],
    }])
}

/// `details` with `member` stated inside the structure its JSON `parent` points
/// at.
fn stating(mut details: Value, parent: &str, member: &str, value: Value) -> Value {
    let holder = details
        .pointer_mut(parent)
        .expect("the base configuration carries the member's parent structure");
    holder[member] = value;
    details
}

/// One `PolicyDetails` member that TWO refusal families judge on this one
/// operation: the kind of policy (a custom-only member stated by a request for a
/// default policy) and the type of policy (the same member stated by a policy of
/// a type that does not admit it).
struct BothFamilies {
    case: &'static str,
    /// The member's own model name, declared by `PolicyDetails`.
    member: &'static str,
    /// A value its own shape admits.
    value: fn() -> Value,
    /// The configuration of the policy whose TYPE does not admit it.
    refusing_type: fn() -> Value,
}

/// Every `PolicyDetails` member both families can refuse, each with the
/// configuration of a policy type that does not admit it.
///
/// Source: `smithy_query(query="shape", shape="PolicyDetails")`. The first five
/// are "[Custom snapshot and AMI policies only]" — refused for an event-based
/// policy — and the last two "[Event-based policies only]", refused for a policy
/// of either scheduling type; all seven are members a CUSTOM policy alone is
/// configured from, so a request for a DEFAULT policy is refused for them too.
fn members_both_families_refuse() -> Vec<BothFamilies> {
    vec![
        BothFamilies {
            case: "the target resource type of a custom policy",
            member: "ResourceTypes",
            value: || json!([VOLUME_TARGET]),
            refusing_type: event_based_details,
        },
        BothFamilies {
            case: "where the targeted resources live",
            member: "ResourceLocations",
            value: || json!(["CLOUD"]),
            refusing_type: event_based_details,
        },
        BothFamilies {
            case: "the tag identifying the targets",
            member: "TargetTags",
            value: || json!([{"Key": "backup", "Value": "daily"}]),
            refusing_type: event_based_details,
        },
        BothFamilies {
            case: "the policy's schedules",
            member: "Schedules",
            value: || json!([good_schedule("daily")]),
            refusing_type: event_based_details,
        },
        BothFamilies {
            case: "the optional parameters structure",
            member: "Parameters",
            value: || json!({}),
            refusing_type: event_based_details,
        },
        BothFamilies {
            case: "the event that activates an event-based policy",
            member: "EventSource",
            value: event_source,
            refusing_type: || snapshot_details(INSTANCE_TARGET),
        },
        BothFamilies {
            case: "the actions an event-based policy performs",
            member: "Actions",
            value: actions,
            refusing_type: || snapshot_details(INSTANCE_TARGET),
        },
    ]
}

/// RULE — one configuration member is named ONE way whichever family refused it:
/// the member-admission tables spell it exactly as the kind-of-policy refusal
/// does, qualified by the configuration structure the request stated it in.
#[tokio::test]
async fn both_refusal_families_name_one_configuration_member_the_same_way() {
    let router = emulator();
    for row in members_both_families_refuse() {
        let expected = member_of(POLICY_DETAILS, row.member);

        // The KIND of policy: a request for a default policy may state none of
        // these members inside its configuration structure.
        let case = format!("{} refused for the kind of policy", row.case);
        let case = case.as_str();
        let refused_for_kind = create(
            &router,
            "naming by kind",
            json!({
                "DefaultPolicy": VOLUME_TARGET,
                "PolicyDetails": {
                    "PolicyLanguage": DEFAULT_POLICY_LANGUAGE,
                    row.member: (row.value)(),
                },
            }),
        )
        .await;
        let by_kind = refused_names(case, &refused_for_kind, Listing::BeforeTheKindOfPolicy);
        assert_eq!(
            by_kind,
            vec![expected.clone()],
            "case {case:?}: expected the refusal to name {expected:?}, got {by_kind:?}"
        );

        // And the TYPE of policy: the same member stated by a policy of a type
        // whose documentation does not admit it.
        let case = format!("{} refused for the type of policy", row.case);
        let case = case.as_str();
        let mut details = (row.refusing_type)();
        details[row.member] = (row.value)();
        let refused_for_type =
            create(&router, "naming by type", json!({"PolicyDetails": details})).await;
        let by_type = refused_names(case, &refused_for_type, Listing::AfterTheDecidingValue);
        assert_eq!(
            by_type,
            vec![expected.clone()],
            "case {case:?}: expected the refusal to name {expected:?}, got {by_type:?}"
        );
        assert_eq!(
            by_kind, by_type,
            "case {case:?}: one member must be named one way by either family, got \
             {by_kind:?} and {by_type:?}"
        );
    }
}

/// RULE — a member nested in a schedule's creation rule is named through the
/// element of `Schedules` that states it and through the rule that carries it, at
/// every position the list admits, and that is the SAME path the schedule's own
/// cross-member rules name a member of that rule by.
#[tokio::test]
async fn a_member_of_a_creation_rule_is_named_through_the_schedule_that_states_it() {
    let router = emulator();
    let scripts = json!([{"ExecutionHandler": "AWS_VSS_BACKUP"}]);

    for position in 1..=MAX_SCHEDULES {
        let rule = member_of(&schedule_at(position), "CreateRule");

        // `CreateRule$Scripts` is "[Custom snapshot policies that target
        // instances only]", so a volume-targeting policy is refused for it.
        let case = format!("Scripts on the creation rule of schedule {position}");
        let case = case.as_str();
        let subject = stating(
            good_schedule("subject"),
            "/CreateRule",
            "Scripts",
            scripts.clone(),
        );
        let details = custom_details(
            SNAPSHOT_POLICY_TYPE,
            VOLUME_TARGET,
            schedules_at(position, subject.clone()),
        );
        let answer = create(
            &router,
            "creation rule member",
            json!({"PolicyDetails": details}),
        )
        .await;
        let named = refused_names(case, &answer, Listing::AfterTheDecidingValue);
        let expected = member_of(&rule, "Scripts");
        assert_eq!(
            named,
            vec![expected.clone()],
            "case {case:?}: expected the refusal to name {expected:?}, got {named:?}"
        );

        // The same creation rule, refused by the schedule's own cross-member
        // rule instead: an interval form states both `Interval` and
        // `IntervalUnit`, and the parameter it reports is reached by the very
        // same path.
        let case = format!("an incomplete creation rule on schedule {position}");
        let case = case.as_str();
        let incomplete = json!({
            "Name": "subject",
            "CreateRule": {"Interval": CREATE_INTERVAL},
            "RetainRule": {"Count": 2},
        });
        let details = custom_details(
            SNAPSHOT_POLICY_TYPE,
            INSTANCE_TARGET,
            schedules_at(position, incomplete),
        );
        let answer = create(
            &router,
            "incomplete creation rule",
            json!({"PolicyDetails": details}),
        )
        .await;
        let omitted = answer.required_parameters();
        let required = member_of(&rule, "IntervalUnit");
        assert_eq!(
            omitted,
            vec![required.clone()],
            "case {case:?}: expected RequiredParameters to name {required:?}, got {omitted:?}"
        );
        assert!(
            expected.starts_with(&format!("{rule}.")) && required.starts_with(&format!("{rule}.")),
            "case {case:?}: both families must reach the rule as {rule:?}, got {expected:?} \
             and {required:?}"
        );

        // And the target the member's documentation admits accepts the very same
        // configuration, so the rows above refuse the member and nothing else.
        let case = format!("Scripts accepted on schedule {position}");
        let case = case.as_str();
        let details = custom_details(
            SNAPSHOT_POLICY_TYPE,
            INSTANCE_TARGET,
            schedules_at(position, subject),
        );
        let accepted = create(
            &router,
            "creation rule member accepted",
            json!({"PolicyDetails": details}),
        )
        .await;
        assert_eq!(
            accepted.status, 200,
            "case {case:?}: expected HTTP 200, got {} with {:?}",
            accepted.status, accepted.body
        );
    }
}

/// RULE — a member of a cross-Region copy rule is named through BOTH collections
/// it is reached by, at every position that list admits: the schedule's element
/// of `Schedules` and the rule's element of `CrossRegionCopyRules`.
#[tokio::test]
async fn a_member_of_a_copy_rule_is_named_through_both_collections() {
    let router = emulator();

    for position in 1..=MAX_COPY_RULES {
        let case = format!("the copy Target of copy rule {position}");
        let case = case.as_str();
        let mut copy_rules: Vec<Value> = (1..position)
            .map(|_| json!({"Encrypted": false}))
            .collect();
        copy_rules.push(json!({"Target": "eu-west-1", "Encrypted": false}));
        let subject = stating(
            good_schedule("copied"),
            "",
            "CrossRegionCopyRules",
            Value::Array(copy_rules),
        );

        // `CrossRegionCopyRule$Target` is "[Custom snapshot policies only]", so
        // an AMI policy is refused for it.
        let details = custom_details(IMAGE_POLICY_TYPE, INSTANCE_TARGET, json!([subject.clone()]));
        let answer = create(&router, "copy rule member", json!({"PolicyDetails": details})).await;
        let named = refused_names(case, &answer, Listing::AfterTheDecidingValue);
        let expected = member_of(
            &element(
                &member_of(&schedule_at(1), "CrossRegionCopyRules"),
                position,
            ),
            "Target",
        );
        assert_eq!(
            named,
            vec![expected.clone()],
            "case {case:?}: expected the refusal to name {expected:?}, got {named:?}"
        );

        // The policy type the member's documentation admits accepts the same
        // configuration.
        let case = format!("the copy Target of copy rule {position}, accepted");
        let case = case.as_str();
        let details = custom_details(SNAPSHOT_POLICY_TYPE, INSTANCE_TARGET, json!([subject]));
        let accepted = create(
            &router,
            "copy rule member accepted",
            json!({"PolicyDetails": details}),
        )
        .await;
        assert_eq!(
            accepted.status, 200,
            "case {case:?}: expected HTTP 200, got {} with {:?}",
            accepted.status, accepted.body
        );
    }
}

/// RULE — one member NAME declared by two structures is two parameters, each
/// named by its own path: `Schedule$DeprecateRule` and
/// `CrossRegionCopyRule$DeprecateRule` carry the same documented sentence, and a
/// refusal says which occurrence it refused.
#[tokio::test]
async fn two_structures_declaring_one_member_name_are_named_apart() {
    let router = emulator();
    let on_schedule = member_of(&schedule_at(1), "DeprecateRule");
    let on_copy_rule = member_of(
        &element(&member_of(&schedule_at(1), "CrossRegionCopyRules"), 1),
        "DeprecateRule",
    );

    // The schedule's own rule alone. A count-based schedule deprecates by Count.
    let case = "a DeprecateRule on the schedule";
    let details = custom_details(
        SNAPSHOT_POLICY_TYPE,
        INSTANCE_TARGET,
        json!([stating(
            good_schedule("daily"),
            "",
            "DeprecateRule",
            json!({"Count": 1})
        )]),
    );
    let answer = create(&router, "schedule deprecation", json!({"PolicyDetails": details})).await;
    let named = refused_names(case, &answer, Listing::AfterTheDecidingValue);
    assert_eq!(
        named,
        vec![on_schedule.clone()],
        "case {case:?}: expected the refusal to name {on_schedule:?}, got {named:?}"
    );

    // The copy rule's rule alone — the occurrence the caller has to correct is
    // the copy rule's, so that is the parameter the refusal names.
    let case = "a DeprecateRule on the cross-Region copy rule";
    let details = custom_details(
        SNAPSHOT_POLICY_TYPE,
        INSTANCE_TARGET,
        json!([stating(
            good_schedule("copied"),
            "",
            "CrossRegionCopyRules",
            json!([{
                "Encrypted": false,
                "DeprecateRule": {"Interval": 1, "IntervalUnit": "DAYS"},
            }])
        )]),
    );
    let answer = create(&router, "copy deprecation", json!({"PolicyDetails": details})).await;
    let named = refused_names(case, &answer, Listing::AfterTheDecidingValue);
    assert_eq!(
        named,
        vec![on_copy_rule.clone()],
        "case {case:?}: expected the refusal to name {on_copy_rule:?}, got {named:?}"
    );

    // Both at once: two places to correct, so both are named, the schedule's own
    // first.
    let case = "a DeprecateRule on the schedule and on its copy rule";
    let subject = stating(
        stating(
            good_schedule("daily"),
            "",
            "DeprecateRule",
            json!({"Count": 1}),
        ),
        "",
        "CrossRegionCopyRules",
        json!([{
            "Encrypted": false,
            "DeprecateRule": {"Interval": 1, "IntervalUnit": "DAYS"},
        }]),
    );
    let details = custom_details(SNAPSHOT_POLICY_TYPE, INSTANCE_TARGET, json!([subject]));
    let answer = create(&router, "both deprecations", json!({"PolicyDetails": details})).await;
    let named = refused_names(case, &answer, Listing::AfterTheDecidingValue);
    let expected = vec![on_schedule, on_copy_rule];
    assert_eq!(
        named, expected,
        "case {case:?}: expected the refusal to name {expected:?}, got {named:?}"
    );
}

/// RULE — a member of `Exclusions` is named through the place the request stated
/// the structure in: the request-body member on its own, the structure-stated one
/// qualified by the configuration structure, so the name points at the parameter
/// the caller really wrote.
#[tokio::test]
async fn an_exclusion_is_named_through_the_place_the_request_stated_it() {
    let router = emulator();
    // `Exclusions$ExcludeTags` is "[Default policies for EBS-backed AMIs only]",
    // so a default policy for EBS snapshots — which targets volumes — is refused
    // for it, whichever of the two places states it.
    let exclusions = json!({"ExcludeTags": [{"Key": "backup", "Value": "never"}]});

    let case = "ExcludeTags stated in the request body";
    let answer = create(
        &router,
        "body exclusions",
        json!({"DefaultPolicy": VOLUME_TARGET, "Exclusions": exclusions.clone()}),
    )
    .await;
    let named = refused_names(case, &answer, Listing::AfterTheDecidingValue);
    let expected = member_of(EXCLUSIONS, "ExcludeTags");
    assert_eq!(
        named,
        vec![expected.clone()],
        "case {case:?}: expected the refusal to name {expected:?}, got {named:?}"
    );

    let case = "ExcludeTags stated inside PolicyDetails";
    let answer = create(
        &router,
        "details exclusions",
        json!({
            "DefaultPolicy": VOLUME_TARGET,
            "PolicyDetails": {
                "PolicyLanguage": DEFAULT_POLICY_LANGUAGE,
                "Exclusions": exclusions,
            },
        }),
    )
    .await;
    let named = refused_names(case, &answer, Listing::AfterTheDecidingValue);
    let expected = member_of(&member_of(POLICY_DETAILS, EXCLUSIONS), "ExcludeTags");
    assert_eq!(
        named,
        vec![expected.clone()],
        "case {case:?}: expected the refusal to name {expected:?}, got {named:?}"
    );
}
