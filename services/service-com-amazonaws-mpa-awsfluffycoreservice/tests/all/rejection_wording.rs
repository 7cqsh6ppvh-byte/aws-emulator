// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for HOW THIS SERVICE WORDS THE REJECTIONS it states with a fixed
//! rule, across every operation the rule reaches.
//!
//! Three rules are under test, each asserted over a TABLE whose rows span the class it
//! generalises over rather than one recorded request:
//!
//! 1. **The not-found constant.** Every ARN-addressed resource lookup that resolves to
//!    nothing answers 404 `ResourceNotFoundException` with the ONE message
//!    [`state::RESOURCE_NOT_FOUND_MESSAGE`] — the same string whichever operation was
//!    called and whichever ARN it was given, so the refusal names nothing the request
//!    carried. The rows cross the operations that resolve a resource by ARN with ARNs
//!    that resolve to nothing, varied along the resource name (shortest, longest,
//!    punctuated), the region, the partition, the resource kind (a team, a policy, one
//!    version of a policy) and, where the ARN carries one, the version qualifier.
//!    `GetResourcePolicy` additionally
//!    resolves its `ResourceArn` BEFORE it matches `PolicyName`/`PolicyType`, so its
//!    answer for an unrecorded resource is byte-identical across the whole product of
//!    those two members.
//!
//! 2. **The tag family's not-found message IS the `ResourceArn`.** `TagResource`,
//!    `UntagResource` and `ListTagsForResource` each answer 404 with the request's
//!    `ResourceArn` verbatim and nothing else — the message is built from the request,
//!    so the rows vary the ARN and assert the message equals it exactly, and (for
//!    `TagResource`) vary the tag count from none to one past the per-resource maximum
//!    to show existence is decided before the quota.
//!
//! 3. **The malformed-ARN constant.** A value that is not a well-formed MPA ARN is
//!    refused with 400 `ValidationException` carrying [`state::INVALID_ARN_MESSAGE`],
//!    on every member that carries an ARN — whether the model declares that member's
//!    ARN grammar as a `@pattern` or leaves it to this service. Either way the operation
//!    that takes the member raises the refusal
//!    ([`state::addressed_arn`], [`state::screen_resource_arn`]), so the sentence reaches
//!    the client on `ValidationException`'s own `@required` `Message` member, and it names
//!    neither the member nor the grammar — which is what distinguishes it from the
//!    framework's per-member constraint report. The rows cross every ARN-carrying member
//!    of this service with values outside its grammar, and run each member's published
//!    length bound and one character past it — in the unit a modelled `@length` measures
//!    a string in, CHARACTERS, so a value whose characters stay inside the bound is
//!    accepted however many BYTES those characters take.
//!
//! Every request goes over the wire through the `MultiServiceRouter` the harness in
//! `approval_team_lifecycle.rs` mounts, so the route, the URI bindings, the JSON
//! envelope and the HTTP status are all exercised.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Value};
use service_com_amazonaws_mpa_awsfluffycoreservice::state;

use crate::approval_team_lifecycle::{encode_label, error_code, expected_arn, text, Harness, REGION};

/// The `Message` of an error envelope, however this protocol spelled the member.
///
/// A MODELLED error renders its member as the model names it (`Message`, from
/// `ResourceNotFoundException$Message`); a refusal the framework answers before any
/// handler ran renders the synthetic shape's `message`. Both are the same field to a
/// client, so a table that spans both paths reads it through here.
fn message(body: &Value) -> String {
    let modelled = text(body, "Message");
    if modelled.is_empty() {
        return text(body, "message");
    }
    modelled
}

/// The policy a fresh store seeds (`state::seeded_policy_catalog`): the category and
/// name SEGMENTS of its ARN. Its display name is a different string (`PolicyName` has no
/// pattern tying it to the ARN) and is read out of the store by
/// [`seeded_policy_display_name`].
const SEEDED_POLICY: (&str, &str) = ("IdentityCenter", "MPAApprovalTeamPolicy");

/// The DISPLAY name the catalog holds for the seeded policy — the `PolicyName` a
/// resource-policy read reports and matches on.
fn seeded_policy_display_name(harness: &Harness) -> String {
    let store = state::service_state(&*harness.engine).expect("the service store");
    let guard = store.lock();
    guard
        .policy(&state::policy_arn(SEEDED_POLICY.0, SEEDED_POLICY.1))
        .expect("the seeded policy")
        .name
        .clone()
}

/// Every value `PolicyType` accepts, from
/// `smithy_query(query="shape",shape="PolicyType")` (`values: [AWS_MANAGED, AWS_RAM]`).
const POLICY_TYPES: [&str; 2] = ["AWS_MANAGED", "AWS_RAM"];

/// `ApprovalTeamName` is `length(max: 64)` with pattern `^[a-zA-Z0-9._-]+$`
/// (`smithy_query(query="shape",shape="ApprovalTeamName")`).
const MAX_TEAM_NAME: usize = 64;

/// The qualified reference to the seeded policy's default version, which satisfies
/// `QualifiedPolicyArn`'s pattern.
fn seeded_attachment() -> String {
    format!(
        "{}/{}",
        state::policy_arn(SEEDED_POLICY.0, SEEDED_POLICY.1),
        state::DEFAULT_POLICY_VERSION
    )
}

/// A create body the modelled constraints accept, attaching the policy the catalog
/// seeds so the team's attachment resolves.
fn create_body(name: &str) -> Value {
    json!({
        "Name": name,
        "Description": "rejection wording",
        "ApprovalStrategy": { "MofN": { "MinApprovalsRequired": 1 } },
        "Approvers": [{
            "PrimaryIdentityId": "identity-0001",
            "PrimaryIdentitySourceArn":
                format!(
                    "arn:aws:mpa:{REGION}:{}:identity-source/ssoins-0001",
                    engine::emulator_account_id()
                ),
        }],
        "Policies": [{ "PolicyArn": seeded_attachment() }],
    })
}

/// Create a team and return the ARN the service minted for it.
async fn create_team(harness: &Harness, name: &str) -> String {
    let (status, body) = harness.create(&create_body(name)).await;
    assert_eq!(
        status, 200,
        "CreateApprovalTeam({name}) returned {status} with {body:?}"
    );
    let arn = text(&body, "Arn");
    assert!(!arn.is_empty(), "CreateApprovalTeam({name}) minted no Arn: {body:?}");
    arn
}

/// `POST /GetResourcePolicy`.
async fn get_resource_policy(
    harness: &Harness,
    resource_arn: &str,
    policy_name: &str,
    policy_type: &str,
) -> (u16, Value) {
    harness
        .call(
            "POST",
            "/GetResourcePolicy",
            Some(json!({
                "ResourceArn": resource_arn,
                "PolicyName": policy_name,
                "PolicyType": policy_type,
            })),
        )
        .await
}

// =============================================================================
// Rule 1: one constant message for every resource lookup that resolves to nothing
// =============================================================================

/// The operations that resolve a resource by ARN and answer 404 when nothing is recorded
/// under it. Each is called through its own route, so the table exercises the real wire
/// path of every one of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lookup {
    GetApprovalTeam,
    UpdateApprovalTeam,
    StartActiveApprovalTeamDeletion,
    ListPolicyVersions,
    GetPolicyVersion,
    GetResourcePolicy,
}

/// The kind of ARN an operation of the table addresses, which is what decides the shape
/// of the ARNs its rows carry: a team ARN, a policy's own unqualified ARN, or a policy
/// ARN qualified by a version.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Addressed {
    Team,
    Policy,
    PolicyVersion,
}

impl Lookup {
    /// What this operation resolves its ARN against.
    fn addresses(self) -> Addressed {
        match self {
            Lookup::ListPolicyVersions => Addressed::Policy,
            Lookup::GetPolicyVersion => Addressed::PolicyVersion,
            _ => Addressed::Team,
        }
    }
}

/// Call `op` with `arn` as the resource it addresses.
async fn lookup(harness: &Harness, op: Lookup, arn: &str) -> (u16, Value) {
    let label = encode_label(arn);
    match op {
        Lookup::GetApprovalTeam => harness.call("GET", &format!("/approval-teams/{label}"), None).await,
        Lookup::UpdateApprovalTeam => {
            harness
                .call(
                    "PATCH",
                    &format!("/approval-teams/{label}"),
                    Some(json!({ "Description": "a new description" })),
                )
                .await
        }
        Lookup::StartActiveApprovalTeamDeletion => {
            harness
                .call("POST", &format!("/approval-teams/{label}?Delete"), None)
                .await
        }
        Lookup::ListPolicyVersions => {
            harness
                .call("POST", &format!("/policies/{label}/?List"), None)
                .await
        }
        Lookup::GetPolicyVersion => {
            harness
                .call("GET", &format!("/policy-versions/{label}"), None)
                .await
        }
        Lookup::GetResourcePolicy => {
            get_resource_policy(harness, arn, SEEDED_POLICY.1, "AWS_MANAGED").await
        }
    }
}

/// Team ARNs that satisfy `ApprovalTeamArn`'s pattern and name no stored team. Rows
/// differ along the name's length and form and along the region.
fn unrecorded_team_arns() -> Vec<(String, String)> {
    let own = engine::emulator_account_id();
    vec![
        ("a team name never created".to_string(), expected_arn("never-created")),
        // `ApprovalTeamName`'s pattern accepts a single character.
        ("the shortest legal team name".to_string(), expected_arn("a")),
        (
            "the longest legal team name".to_string(),
            expected_arn(&"n".repeat(MAX_TEAM_NAME)),
        ),
        (
            "a name of dots, underscores and dashes".to_string(),
            expected_arn("Team.Alpha_1-x"),
        ),
        (
            "another region's team ARN".to_string(),
            format!("arn:aws:mpa:eu-west-1:{own}:approval-team/ghost"),
        ),
        (
            "a one-character region".to_string(),
            format!("arn:aws:mpa:a:{own}:approval-team/ghost"),
        ),
    ]
}

/// Policy ARNs that satisfy `UnqualifiedPolicyArn`'s pattern and name no catalog entry.
fn unrecorded_policy_arns() -> Vec<(String, String)> {
    vec![
        (
            "a policy name no catalog entry carries".to_string(),
            state::policy_arn(SEEDED_POLICY.0, "NeverSeeded"),
        ),
        (
            "a category no catalog entry carries".to_string(),
            state::policy_arn("NoSuchCategory", SEEDED_POLICY.1),
        ),
        (
            "the seeded policy's name in another partition".to_string(),
            format!(
                "arn:aws-us-gov:mpa:::aws:policy/{}/{}",
                SEEDED_POLICY.0, SEEDED_POLICY.1
            ),
        ),
    ]
}

/// Qualified policy ARNs that satisfy `QualifiedPolicyArn`'s pattern and name no version
/// the catalog holds. Rows differ along the version qualifier (a version id the policy
/// does not hold, a multi-digit one, `$DEFAULT`), the policy name and category, and the
/// partition.
fn unrecorded_policy_version_arns() -> Vec<(String, String)> {
    let seeded = state::policy_arn(SEEDED_POLICY.0, SEEDED_POLICY.1);
    vec![
        (
            "a version the seeded policy does not hold".to_string(),
            state::policy_version_arn(&seeded, 2),
        ),
        (
            "a multi-digit version past every one held".to_string(),
            state::policy_version_arn(&seeded, 4096),
        ),
        (
            "a policy name no catalog entry carries".to_string(),
            state::policy_version_arn(&state::policy_arn(SEEDED_POLICY.0, "NeverSeeded"), 1),
        ),
        (
            "a category no catalog entry carries".to_string(),
            state::policy_version_arn(&state::policy_arn("NoSuchCategory", SEEDED_POLICY.1), 1),
        ),
        (
            "the default qualifier of a policy no catalog entry carries".to_string(),
            format!(
                "{}/{}",
                state::policy_arn(SEEDED_POLICY.0, "NeverSeeded"),
                state::DEFAULT_POLICY_VERSION
            ),
        ),
        (
            "the seeded policy's first version in another partition".to_string(),
            format!(
                "arn:aws-us-gov:mpa:::aws:policy/{}/{}/1",
                SEEDED_POLICY.0, SEEDED_POLICY.1
            ),
        ),
    ]
}

/// Rule 1: the answer to a resource lookup that resolves to nothing is 404
/// `ResourceNotFoundException` with ONE service-wide message, identical across every
/// operation and every ARN.
#[tokio::test]
async fn every_resource_lookup_that_resolves_to_nothing_answers_the_same_message() {
    let harness = Harness::new();
    // A live team and the seeded policy, so the table's refusals are about what the
    // store does NOT record rather than about an empty store.
    let live = create_team(&harness, "live-team").await;

    let operations = [
        Lookup::GetApprovalTeam,
        Lookup::UpdateApprovalTeam,
        Lookup::StartActiveApprovalTeamDeletion,
        Lookup::ListPolicyVersions,
        Lookup::GetPolicyVersion,
        Lookup::GetResourcePolicy,
    ];

    // Every (status, code, message) triple the table produced: the rule is that there is
    // exactly ONE of them.
    let mut answers: BTreeSet<(u16, String, String)> = BTreeSet::new();

    for op in operations {
        let rows = match op.addresses() {
            Addressed::Team => unrecorded_team_arns(),
            Addressed::Policy => unrecorded_policy_arns(),
            Addressed::PolicyVersion => unrecorded_policy_version_arns(),
        };
        for (case, arn) in rows {
            let case = format!("{op:?} / {case}");
            let (status, body) = lookup(&harness, op, &arn).await;
            assert_eq!(
                status, 404,
                "case {case:?}: expected HTTP 404, got {status} with {body:?}"
            );
            assert_eq!(
                error_code(&body),
                "ResourceNotFoundException",
                "case {case:?}: wrong error code in {body:?}"
            );
            assert_eq!(
                message(&body),
                state::RESOURCE_NOT_FOUND_MESSAGE,
                "case {case:?}: wrong not-found message in {body:?}"
            );
            // The message is resource-opaque: nothing the request carried is in it.
            assert!(
                !message(&body).contains(&arn),
                "case {case:?}: the refusal leaked the ARN asked for: {body:?}"
            );
            answers.insert((status, error_code(&body), message(&body)));
        }
    }

    assert_eq!(
        answers.len(),
        1,
        "the not-found answer varied with the operation or the ARN: {answers:?}"
    );

    // The control: a resource the store DOES record is not refused, so the constant is
    // the answer to a failed lookup and not to every call.
    let (status, body) = lookup(&harness, Lookup::GetApprovalTeam, &live).await;
    assert_eq!(status, 200, "the live team must still be readable: {body:?}");
}

/// Rule 1, applied to `GetResourcePolicy`: the resource is resolved FIRST, so for a
/// `ResourceArn` the store records nothing under, the answer does not depend on
/// `PolicyName` or `PolicyType` at all.
#[tokio::test]
async fn get_resource_policy_resolves_the_resource_before_the_policy_name() {
    let harness = Harness::new();
    let live = create_team(&harness, "policy-reader").await;
    let missing = expected_arn("never-created");

    // Rows span the `PolicyName` class: a name nothing carries, the empty name, the name
    // that IS attached to a resource this store records, the longest name
    // (`PolicyName` is `length(max: 1000)` on the request member), and a name whose form
    // no policy ARN could hold.
    let names: Vec<String> = vec![
        "nonexistent-policy-name".to_string(),
        String::new(),
        seeded_policy_display_name(&harness),
        "p".repeat(1000),
        "a name with spaces and /slashes/".to_string(),
    ];

    let mut answers: BTreeSet<(u16, String, String)> = BTreeSet::new();
    for name in &names {
        for policy_type in POLICY_TYPES {
            let case = format!("PolicyName {name:?} / PolicyType {policy_type}");
            let (status, body) = get_resource_policy(&harness, &missing, name, policy_type).await;
            assert_eq!(
                status, 404,
                "case {case:?}: expected HTTP 404, got {status} with {body:?}"
            );
            assert_eq!(
                error_code(&body),
                "ResourceNotFoundException",
                "case {case:?}: wrong error code in {body:?}"
            );
            assert_eq!(
                message(&body),
                state::RESOURCE_NOT_FOUND_MESSAGE,
                "case {case:?}: wrong not-found message in {body:?}"
            );
            answers.insert((status, error_code(&body), message(&body)));
        }
    }
    assert_eq!(
        answers.len(),
        1,
        "the answer for an unrecorded resource varied with PolicyName/PolicyType: {answers:?}"
    );

    // The control: the same (PolicyName, PolicyType) IS resolved for a resource the store
    // records, so the refusal above is the resource lookup failing and not the matching.
    let attached_name = seeded_policy_display_name(&harness);
    let (status, body) = get_resource_policy(&harness, &live, &attached_name, "AWS_MANAGED").await;
    assert_eq!(
        status, 200,
        "the attached policy must be readable for a recorded resource: {body:?}"
    );
    assert_eq!(
        text(&body, "PolicyName"),
        attached_name,
        "the attached policy reported the wrong name: {body:?}"
    );
}

// =============================================================================
// Rule 2: the tag family's not-found message is the ResourceArn itself
// =============================================================================

/// The tag family, and how each member of it is called.
#[derive(Debug, Clone, Copy)]
enum TagCall {
    /// `PUT /tags/{ResourceArn}` with `n` tags.
    Tag(usize),
    /// `POST /tags/{ResourceArn}` with one tag key.
    Untag,
    /// `GET /tags/{ResourceArn}`.
    List,
}

/// `n` distinct tags, as a request's `Tags` map.
fn tag_map(n: usize) -> Value {
    Value::Object(
        (0..n)
            .map(|i| (format!("key-{i:03}"), Value::String(format!("value-{i:03}"))))
            .collect(),
    )
}

async fn tag_call(harness: &Harness, call: TagCall, arn: &str) -> (u16, Value) {
    let uri = format!("/tags/{}", encode_label(arn));
    match call {
        TagCall::Tag(n) => {
            harness
                .call("PUT", &uri, Some(json!({ "Tags": tag_map(n) })))
                .await
        }
        TagCall::Untag => {
            harness
                .call("POST", &uri, Some(json!({ "TagKeys": ["key-000"] })))
                .await
        }
        TagCall::List => harness.call("GET", &uri, None).await,
    }
}

/// Rule 2: on the tag family a not-found message IS the `ResourceArn` the request sent,
/// verbatim and with no surrounding prose — so the message varies with the request while
/// the rule does not.
#[tokio::test]
async fn the_tag_family_answers_a_missing_resource_with_the_resource_arn_itself() {
    let harness = Harness::new();
    let live = create_team(&harness, "live-team").await;
    let own = engine::emulator_account_id();

    // Rows differ along WHY the ARN names nothing: a team never created, a team in
    // another region, another resource kind, a near-miss of a live team's ARN, and the
    // longest and shortest ARNs these members accept.
    let rows: Vec<(&str, String)> = vec![
        ("a team name never created", expected_arn("never-created")),
        (
            "a team ARN in a region holding no such team",
            format!("arn:aws:mpa:eu-west-1:{own}:approval-team/live-team"),
        ),
        (
            "an identity-source ARN, a resource kind this service does not store",
            format!("arn:aws:mpa:{REGION}:{own}:identity-source/ssoins-0001"),
        ),
        (
            "a session ARN, a resource kind this service does not store",
            format!("arn:aws:mpa:{REGION}:{own}:session/live-team/0001"),
        ),
        ("a live team's ARN with one character added", format!("{live}x")),
        (
            "the longest team name",
            expected_arn(&"n".repeat(MAX_TEAM_NAME)),
        ),
    ];

    // `TagResource` is called with no tags, with one, and with one past the per-resource
    // maximum: existence is decided before the quota, so all three answer alike and none
    // of them is `TooManyTagsException`.
    let calls = [
        TagCall::Tag(0),
        TagCall::Tag(1),
        TagCall::Tag(state::MAX_TAGS_PER_RESOURCE + 1),
        TagCall::Untag,
        TagCall::List,
    ];

    for (row, arn) in &rows {
        for call in calls {
            let case = format!("{call:?} / {row}");
            let (status, body) = tag_call(&harness, call, arn).await;
            assert_eq!(
                status, 404,
                "case {case:?}: expected HTTP 404, got {status} with {body:?}"
            );
            assert_eq!(
                error_code(&body),
                "ResourceNotFoundException",
                "case {case:?}: wrong error code in {body:?}"
            );
            // The whole message, and nothing but the ARN.
            assert_eq!(
                message(&body),
                *arn,
                "case {case:?}: the message is not the ResourceArn verbatim: {body:?}"
            );
        }
    }

    // None of those refusals touched the resource that does exist.
    let (status, body) = tag_call(&harness, TagCall::List, &live).await;
    assert_eq!(status, 200, "the live team's tags must still be readable: {body:?}");
}

/// One row of the `UntagResource` table.
struct UntagCase {
    case: &'static str,
    /// The keys the call asks to remove.
    remove: Vec<&'static str>,
    /// What the resource must hold once it has.
    remaining: Vec<(String, String)>,
}

/// `UntagResource` round-trip: what it removes is read back through
/// `ListTagsForResource`, per key and idempotently.
#[tokio::test]
async fn untag_resource_removes_the_keys_it_names_and_nothing_else() {
    let harness = Harness::new();
    let arn = create_team(&harness, "tagged-team").await;

    let tags = |body: &Value| -> BTreeMap<String, String> {
        body.get("Tags")
            .and_then(Value::as_object)
            .map(|map| {
                map.iter()
                    .map(|(key, value)| {
                        (key.clone(), value.as_str().unwrap_or_default().to_string())
                    })
                    .collect()
            })
            .unwrap_or_default()
    };

    let pair = |key: &str, value: &str| (key.to_string(), value.to_string());

    // (case, keys to remove, what must remain)
    let rows: Vec<UntagCase> = vec![
        UntagCase {
            case: "no keys removes nothing",
            remove: vec![],
            remaining: vec![pair("a", "1"), pair("b", "2"), pair("c", "3")],
        },
        UntagCase {
            case: "one key the resource carries",
            remove: vec!["b"],
            remaining: vec![pair("a", "1"), pair("c", "3")],
        },
        UntagCase {
            case: "a key the resource does not carry is a no-op",
            remove: vec!["never-held"],
            remaining: vec![pair("a", "1"), pair("b", "2"), pair("c", "3")],
        },
        UntagCase {
            case: "several keys at once, one of them not held",
            remove: vec!["a", "c", "never-held"],
            remaining: vec![pair("b", "2")],
        },
        UntagCase {
            case: "every key the resource carries",
            remove: vec!["a", "b", "c"],
            remaining: Vec::new(),
        },
    ];

    for UntagCase {
        case,
        remove,
        remaining,
    } in rows
    {
        // Re-tag to the same starting point, which `TagResource`'s merge makes exact.
        let (status, body) = harness
            .call(
                "PUT",
                &format!("/tags/{}", encode_label(&arn)),
                Some(json!({ "Tags": { "a": "1", "b": "2", "c": "3" } })),
            )
            .await;
        assert_eq!(status, 200, "case {case:?}: TagResource returned {status} with {body:?}");

        let (status, body) = harness
            .call(
                "POST",
                &format!("/tags/{}", encode_label(&arn)),
                Some(json!({ "TagKeys": remove })),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: UntagResource returned {status} with {body:?}"
        );

        // Read back through the implemented reader: the removal is in the store, not in
        // this response.
        let (status, body) = harness
            .call("GET", &format!("/tags/{}", encode_label(&arn)), None)
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: ListTagsForResource returned {status} with {body:?}"
        );
        let expected: BTreeMap<String, String> = remaining.into_iter().collect();
        assert_eq!(
            tags(&body),
            expected,
            "case {case:?}: wrong tags remain after UntagResource({remove:?})"
        );

        // Idempotent: the same call again leaves the same tags.
        let (status, body) = harness
            .call(
                "POST",
                &format!("/tags/{}", encode_label(&arn)),
                Some(json!({ "TagKeys": remove })),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the repeated UntagResource returned {status} with {body:?}"
        );
        let (_, body) = harness
            .call("GET", &format!("/tags/{}", encode_label(&arn)), None)
            .await;
        assert_eq!(
            tags(&body),
            expected,
            "case {case:?}: the repeated UntagResource({remove:?}) changed the tags"
        );
    }
}

// =============================================================================
// Rule 3: one constant message for the malformed-ARN class
// =============================================================================

/// Every operation of this service whose input carries an Amazon Resource Name, named
/// by the operation because each of them carries exactly one such member:
/// `Arn` (`GetApprovalTeam`, `UpdateApprovalTeam`, `StartActiveApprovalTeamDeletion`,
/// `DeleteInactiveApprovalTeamVersion`, `StartApprovalTeamBaseline`),
/// `ApprovalTeamArn` (`ListSessions`), `SessionArn` (`GetSession`, `CancelSession`),
/// `PolicyVersionArn` (`GetPolicyVersion`), `PolicyArn` (`ListPolicyVersions`) and
/// `ResourceArn` (the tag family and `GetResourcePolicy`).
#[derive(Debug, Clone, Copy)]
enum ArnMember {
    GetApprovalTeam,
    UpdateApprovalTeam,
    StartActiveApprovalTeamDeletion,
    DeleteInactiveApprovalTeamVersion,
    ListSessions,
    StartApprovalTeamBaseline,
    GetSession,
    CancelSession,
    GetPolicyVersion,
    ListPolicyVersions,
    TagResource,
    UntagResource,
    ListTagsForResource,
    GetResourcePolicy,
}

impl ArnMember {
    /// The ARN grammar the MODEL declares for this member as a `@pattern`, or `None`
    /// when the member is a plain `String` and the service applies its own ARN rule in
    /// the handler instead. From
    /// `smithy_query(query="shape",shape="ApprovalTeamArn,SessionArn,QualifiedPolicyArn,UnqualifiedPolicyArn,TagResourceRequest,UntagResourceRequest,GetResourcePolicyRequest")`.
    fn modelled_pattern(self) -> Option<&'static str> {
        const TEAM: &str =
            "^arn:aws(-[^:]+)?:mpa:[a-z0-9-]{1,20}:[0-9]{12}:approval-team/[a-zA-Z0-9._-]+$";
        const SESSION: &str =
            "^arn:aws(-[^:]+)?:mpa:[a-z0-9-]{1,20}:[0-9]{12}:session/[a-zA-Z0-9._-]+/[a-zA-Z0-9_-]+$";
        const QUALIFIED_POLICY: &str =
            "^arn:.{1,63}:mpa:::aws:policy/[a-zA-Z0-9_\\.-]{1,1023}/[a-zA-Z0-9_\\.-]{1,1023}/(?:[\\d]+|\\$DEFAULT)$";
        const UNQUALIFIED_POLICY: &str =
            "^arn:.{1,63}:mpa:::aws:policy/[a-zA-Z0-9_\\.-]{1,1023}/[a-zA-Z0-9_\\.-]{1,1023}$";
        match self {
            Self::GetApprovalTeam
            | Self::UpdateApprovalTeam
            | Self::StartActiveApprovalTeamDeletion
            | Self::DeleteInactiveApprovalTeamVersion
            | Self::ListSessions
            | Self::StartApprovalTeamBaseline => Some(TEAM),
            Self::GetSession | Self::CancelSession => Some(SESSION),
            Self::GetPolicyVersion => Some(QUALIFIED_POLICY),
            Self::ListPolicyVersions => Some(UNQUALIFIED_POLICY),
            Self::TagResource
            | Self::UntagResource
            | Self::ListTagsForResource
            | Self::GetResourcePolicy => None,
        }
    }
}

/// Call the operation `member` belongs to, with `arn` in that member.
async fn call_with_arn(harness: &Harness, member: ArnMember, arn: &str) -> (u16, Value) {
    let label = encode_label(arn);
    match member {
        ArnMember::GetApprovalTeam => {
            harness.call("GET", &format!("/approval-teams/{label}"), None).await
        }
        ArnMember::UpdateApprovalTeam => {
            harness
                .call(
                    "PATCH",
                    &format!("/approval-teams/{label}"),
                    Some(json!({ "Description": "a new description" })),
                )
                .await
        }
        ArnMember::StartActiveApprovalTeamDeletion => {
            harness
                .call("POST", &format!("/approval-teams/{label}?Delete"), None)
                .await
        }
        ArnMember::DeleteInactiveApprovalTeamVersion => {
            harness
                .call("DELETE", &format!("/approval-teams/{label}/1"), None)
                .await
        }
        ArnMember::ListSessions => {
            harness
                .call("POST", &format!("/approval-teams/{label}/sessions/?List"), None)
                .await
        }
        ArnMember::StartApprovalTeamBaseline => {
            harness
                .call("POST", &format!("/approval-teams/{label}/baseline"), Some(json!({})))
                .await
        }
        ArnMember::GetSession => {
            harness.call("GET", &format!("/sessions/{label}"), None).await
        }
        ArnMember::CancelSession => {
            harness.call("PUT", &format!("/sessions/{label}"), None).await
        }
        ArnMember::GetPolicyVersion => {
            harness.call("GET", &format!("/policy-versions/{label}"), None).await
        }
        ArnMember::ListPolicyVersions => {
            harness.call("POST", &format!("/policies/{label}/?List"), None).await
        }
        ArnMember::TagResource => {
            harness
                .call("PUT", &format!("/tags/{label}"), Some(json!({ "Tags": tag_map(1) })))
                .await
        }
        ArnMember::UntagResource => {
            harness
                .call("POST", &format!("/tags/{label}"), Some(json!({ "TagKeys": ["key-000"] })))
                .await
        }
        ArnMember::ListTagsForResource => {
            harness.call("GET", &format!("/tags/{label}"), None).await
        }
        ArnMember::GetResourcePolicy => {
            get_resource_policy(harness, arn, SEEDED_POLICY.1, "AWS_MANAGED").await
        }
    }
}

/// Every ARN-carrying member of this service.
const ARN_MEMBERS: [ArnMember; 14] = [
    ArnMember::GetApprovalTeam,
    ArnMember::UpdateApprovalTeam,
    ArnMember::StartActiveApprovalTeamDeletion,
    ArnMember::DeleteInactiveApprovalTeamVersion,
    ArnMember::ListSessions,
    ArnMember::StartApprovalTeamBaseline,
    ArnMember::GetSession,
    ArnMember::CancelSession,
    ArnMember::GetPolicyVersion,
    ArnMember::ListPolicyVersions,
    ArnMember::TagResource,
    ArnMember::UntagResource,
    ArnMember::ListTagsForResource,
    ArnMember::GetResourcePolicy,
];

/// Values that are not Amazon Resource Names at all: they fail every ARN grammar, so
/// they are the malformed-ARN class for EVERY ARN-carrying member, whether or not the
/// model declares that member's pattern. Rows differ along which part of
/// `arn:<partition>:<service>:<region>:<account>:<resource>` is missing, empty or
/// mis-cased.
fn values_that_are_not_arns() -> Vec<(&'static str, String)> {
    let own = engine::emulator_account_id();
    vec![
        ("not an ARN at all", "not-an-arn-at-all".to_string()),
        ("the prefix alone", "arn".to_string()),
        ("a partition but nothing else", "arn:aws".to_string()),
        (
            "five fields, no resource field",
            format!("arn:aws:mpa:{REGION}:{own}"),
        ),
        (
            "an empty resource field",
            format!("arn:aws:mpa:{REGION}:{own}:"),
        ),
        (
            "an empty partition",
            format!("arn::mpa:{REGION}:{own}:approval-team/t"),
        ),
        (
            "an empty service",
            format!("arn:aws::{REGION}:{own}:approval-team/t"),
        ),
        (
            "the prefix in the wrong case",
            format!("ARN:aws:mpa:{REGION}:{own}:approval-team/t"),
        ),
    ]
}

/// Rule 3, part one: a value that is not an ARN at all earns 400 `ValidationException`
/// with this service's one malformed-ARN message, on every member that carries an ARN.
#[tokio::test]
async fn a_value_that_is_not_an_arn_is_the_malformed_arn_refusal_on_every_member() {
    let harness = Harness::new();

    let mut answers: BTreeSet<(u16, String, String)> = BTreeSet::new();
    for member in ARN_MEMBERS {
        for (row, value) in values_that_are_not_arns() {
            let case = format!("{member:?} / {row}");
            let (status, body) = call_with_arn(&harness, member, &value).await;
            assert_eq!(
                status, 400,
                "case {case:?}: expected HTTP 400, got {status} with {body:?}"
            );
            assert_eq!(
                error_code(&body),
                "ValidationException",
                "case {case:?}: wrong error code in {body:?}"
            );
            // The message is the service's constant: it names neither the member nor the
            // grammar, and echoes nothing the request carried.
            assert_eq!(
                message(&body),
                state::INVALID_ARN_MESSAGE,
                "case {case:?}: wrong malformed-ARN message in {body:?}"
            );
            answers.insert((status, error_code(&body), message(&body)));
        }
    }

    assert_eq!(
        answers.len(),
        1,
        "the malformed-ARN answer varied with the member or the value: {answers:?}"
    );
}

/// Rule 3, part two: a value that IS a well-formed ARN but not the MPA ARN the member's
/// `@pattern` declares is the same refusal — applied per member, because what counts as
/// that member's grammar is.
#[tokio::test]
async fn an_arn_outside_the_members_modelled_grammar_is_the_malformed_arn_refusal() {
    let harness = Harness::new();
    let own = engine::emulator_account_id();
    let team = expected_arn("some-team");
    let session = format!("arn:aws:mpa:{REGION}:{own}:session/some-team/0001");
    let unqualified = state::policy_arn(SEEDED_POLICY.0, SEEDED_POLICY.1);
    let qualified = seeded_attachment();

    // (member, case, a well-formed ARN that fails THAT member's modelled pattern)
    let rows: Vec<(ArnMember, &str, String)> = vec![
        (
            ArnMember::GetApprovalTeam,
            "another service's ARN",
            "arn:aws:iam::123456789012:policy/foo".to_string(),
        ),
        (
            ArnMember::GetApprovalTeam,
            "an MPA session ARN in a team member",
            session.clone(),
        ),
        (
            ArnMember::UpdateApprovalTeam,
            "an account field of the wrong width",
            format!("arn:aws:mpa:{REGION}:00000000000:approval-team/t"),
        ),
        (
            ArnMember::StartActiveApprovalTeamDeletion,
            "an upper-case region",
            format!("arn:aws:mpa:US-EAST-1:{own}:approval-team/t"),
        ),
        (
            ArnMember::DeleteInactiveApprovalTeamVersion,
            "a team name holding a character the pattern excludes",
            format!("arn:aws:mpa:{REGION}:{own}:approval-team/t@1"),
        ),
        (
            ArnMember::ListSessions,
            "a policy ARN in a team member",
            unqualified.clone(),
        ),
        (
            ArnMember::StartApprovalTeamBaseline,
            "an empty team name",
            format!("arn:aws:mpa:{REGION}:{own}:approval-team/"),
        ),
        (
            ArnMember::GetSession,
            "a team ARN in a session member",
            team.clone(),
        ),
        (
            ArnMember::CancelSession,
            "a session ARN with no session id segment",
            format!("arn:aws:mpa:{REGION}:{own}:session/some-team"),
        ),
        (
            ArnMember::GetPolicyVersion,
            "an unqualified policy ARN where a version is required",
            unqualified.clone(),
        ),
        (
            ArnMember::GetPolicyVersion,
            "another service's policy ARN",
            "arn:aws:iam::123456789012:policy/foo".to_string(),
        ),
        (
            ArnMember::GetPolicyVersion,
            "a version segment that is neither digits nor $DEFAULT",
            format!("{unqualified}/LATEST"),
        ),
        (
            ArnMember::ListPolicyVersions,
            "a qualified policy ARN where no version is allowed",
            qualified.clone(),
        ),
        (
            ArnMember::ListPolicyVersions,
            "an account-bearing policy ARN",
            format!("arn:aws:mpa::{own}:aws:policy/{}/{}", SEEDED_POLICY.0, SEEDED_POLICY.1),
        ),
    ];

    for (member, case, value) in rows {
        let case = format!("{member:?} / {case}");
        assert!(
            member.modelled_pattern().is_some(),
            "case {case:?}: this row is only about members whose ARN grammar the model declares"
        );
        let (status, body) = call_with_arn(&harness, member, &value).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} with {body:?}"
        );
        assert_eq!(
            error_code(&body),
            "ValidationException",
            "case {case:?}: wrong error code in {body:?}"
        );
        assert_eq!(
            message(&body),
            state::INVALID_ARN_MESSAGE,
            "case {case:?}: wrong malformed-ARN message in {body:?}"
        );
    }
}

/// The GRAMMAR each ARN-valued member is now screened with accepts the form that member's
/// modelled `@pattern` admits, and only that form.
///
/// The rows are the four ARN families this model declares a pattern for, crossed: each
/// family's value is accepted by its own grammar and refused by every other one, so a
/// member cannot be addressed with an ARN of another kind. The end-to-end answer for a
/// value outside a member's grammar is the table above; this pins the predicates those
/// refusals are decided by.
#[test]
fn every_modelled_arn_grammar_accepts_only_its_own_members_form() {
    let own = engine::emulator_account_id();
    // One conforming value per family, each built to its member's modelled pattern.
    let team = format!("arn:aws:mpa:{REGION}:{own}:approval-team/t");
    let session = format!("arn:aws:mpa:{REGION}:{own}:session/t/s-1");
    let unqualified = state::policy_arn(SEEDED_POLICY.0, SEEDED_POLICY.1);
    let qualified = format!("{unqualified}/1");
    // `IdcInstanceArn`'s pattern: `^arn:.+:sso:::instance/(?:sso)?ins-[a-zA-Z0-9-.]{16}$`.
    let instance = "arn:aws:sso:::instance/ins-0123456789abcdef".to_string();

    let families: [(&str, &str); 5] = [
        ("approval team", &team),
        ("session", &session),
        ("unqualified policy", &unqualified),
        ("qualified policy", &qualified),
        ("identity center instance", &instance),
    ];
    /// One member family's ARN grammar: the name of the family and the predicate this
    /// service screens that family's members with.
    type Grammar = (&'static str, fn(&str) -> bool);
    let grammars: [Grammar; 5] = [
        ("approval team", state::addressed_arn::is_approval_team_arn),
        ("session", state::addressed_arn::is_session_arn),
        (
            "unqualified policy",
            state::addressed_arn::is_unqualified_policy_arn,
        ),
        (
            "qualified policy",
            state::addressed_arn::is_qualified_policy_arn,
        ),
        (
            "identity center instance",
            state::addressed_arn::is_idc_instance_arn,
        ),
    ];

    for (grammar_name, grammar) in grammars {
        for (family, value) in families {
            let accepted = grammar(value);
            assert_eq!(
                accepted,
                grammar_name == family,
                "case {grammar_name:?} grammar on a {family:?} ARN: expected \
                 accepted == {}, got {accepted} for {value:?}",
                grammar_name == family
            );
        }
    }
}

// =============================================================================
// Rule 3, continued: the MEMBER the malformed-ARN sentence is published under, and
// the length bound each ARN-valued member's grammar carries
// =============================================================================

/// A `CreateApprovalTeam` body the modelled constraints accept, attaching `policy_arn` —
/// the `PolicyReference$PolicyArn` member, which carries an ARN in the request BODY rather
/// than in a URI label.
fn create_body_attaching(name: &str, policy_arn: &str) -> Value {
    let mut body = create_body(name);
    body["Policies"] = json!([{ "PolicyArn": policy_arn }]);
    body
}

/// `POST /identity-sources` with `instance_arn` in
/// `IdentitySourceParameters.IamIdentityCenter.InstanceArn` — the other ARN this service
/// takes in a request body.
async fn create_identity_source(harness: &Harness, instance_arn: &str) -> (u16, Value) {
    harness
        .call(
            "POST",
            "/identity-sources",
            Some(json!({
                "IdentitySourceParameters": {
                    "IamIdentityCenter": { "InstanceArn": instance_arn, "Region": REGION }
                }
            })),
        )
        .await
}

/// The malformed-ARN refusal as a CLIENT reads it: 400, `ValidationException`, and the
/// one sentence on the member the model declares.
///
/// `ValidationException` declares exactly one member — `Message`, `@required`,
/// `@length(max: 1000)`, with no `jsonName`
/// (`smithy_query(query="shape",shape="ValidationException")`) — so on this service's
/// `restJson1` protocol the text goes on the wire under `Message`. A body that spells it
/// any other way leaves that required member unset, and an SDK deserializing the error
/// against the modelled shape reads no message at all; so the absence of any other
/// spelling is asserted too.
fn assert_modelled_malformed_arn(case: &str, status: u16, body: &Value) {
    assert_eq!(
        status, 400,
        "case {case:?}: expected HTTP 400, got {status} with {body:?}"
    );
    assert_eq!(
        error_code(body),
        "ValidationException",
        "case {case:?}: wrong error code in {body:?}"
    );
    assert_eq!(
        text(body, "Message"),
        state::INVALID_ARN_MESSAGE,
        "case {case:?}: the refusal's text is not on the modelled Message member: {body:?}"
    );
    assert!(
        body.get("message").is_none(),
        "case {case:?}: the refusal carries a message member the model does not declare, \
         so the modelled one is absent: {body:?}"
    );
}

/// The answer to a value INSIDE its member's grammar, whatever else the service then says
/// about it: it is not the malformed-ARN refusal.
fn assert_not_malformed_arn(case: &str, status: u16, body: &Value) {
    assert!(
        !(status == 400 && message(body) == state::INVALID_ARN_MESSAGE),
        "case {case:?}: a value inside its member's grammar was refused as malformed: \
         {status} with {body:?}"
    );
}

/// Rule 3, part three: the sentence reaches the client on the MODELLED member, on every
/// member of this service that carries an ARN.
///
/// The rows cross every ARN-carrying member — the twelve a request puts in a URI label
/// ([`ARN_MEMBERS`]) and the two it carries in its body (`PolicyReference$PolicyArn` and
/// `IamIdentityCenter$InstanceArn`) — with values that are no ARN at all, so the whole
/// class is driven through one and the same answer.
#[tokio::test]
async fn the_malformed_arn_refusal_publishes_its_message_on_the_modelled_member() {
    let harness = Harness::new();

    for member in ARN_MEMBERS {
        for (row, value) in values_that_are_not_arns() {
            let case = format!("{member:?} / {row}");
            let (status, body) = call_with_arn(&harness, member, &value).await;
            assert_modelled_malformed_arn(&case, status, &body);
        }
    }

    for (row, value) in values_that_are_not_arns() {
        let case = format!("PolicyReference$PolicyArn / {row}");
        let (status, body) = harness
            .create(&create_body_attaching("modelled-member-team", &value))
            .await;
        assert_modelled_malformed_arn(&case, status, &body);

        let case = format!("IamIdentityCenter$InstanceArn / {row}");
        let (status, body) = create_identity_source(&harness, &value).await;
        assert_modelled_malformed_arn(&case, status, &body);
    }
}

/// Longest category or name segment a policy ARN may carry, from the
/// `[a-zA-Z0-9_\.-]{1,1023}` segments `UnqualifiedPolicyArn`'s pattern declares.
const MAX_POLICY_ARN_SEGMENT: usize = 1023;

/// `ApprovalTeamArn`, `SessionArn` and `IdcInstanceArn` are each `@length(min: 20,
/// max: 2048)` (`smithy_query(query="shape",shape="ApprovalTeamArn,SessionArn,
/// IdcInstanceArn")`).
const MAX_ADDRESSED_ARN: usize = 2048;

/// `UnqualifiedPolicyArn` and `QualifiedPolicyArn` are each `@length(max: 1224)`
/// (`smithy_query(query="shape",shape="UnqualifiedPolicyArn,QualifiedPolicyArn")`).
const MAX_POLICY_REFERENCE: usize = 1224;

/// A policy reference exactly `characters` characters long, carrying `partition` in the
/// partition position: `UnqualifiedPolicyArn`'s pattern
/// `^arn:.{1,63}:mpa:::aws:policy/[a-zA-Z0-9_\.-]{1,1023}/[a-zA-Z0-9_\.-]{1,1023}$`, or
/// `QualifiedPolicyArn`'s when `version` names one. The length is spent on the two
/// `{1,1023}` segments, the first one filled before the second, and is counted in
/// CHARACTERS — the unit a modelled `@length` measures a string in, which is observable
/// here because the partition class admits any character.
fn policy_reference(partition: &str, characters: usize, version: Option<&str>) -> String {
    let prefix = format!("arn:{partition}:mpa:::aws:policy/");
    let suffix = version.map(|v| format!("/{v}")).unwrap_or_default();
    let segments = characters - prefix.chars().count() - suffix.chars().count() - 1;
    let category = segments.min(MAX_POLICY_ARN_SEGMENT);
    let name = segments - category;
    assert!(
        (1..=MAX_POLICY_ARN_SEGMENT).contains(&category)
            && (1..=MAX_POLICY_ARN_SEGMENT).contains(&name),
        "a {characters}-character reference does not fit the pattern's two {{1,1023}} segments"
    );
    let reference = format!(
        "{prefix}{}/{}{suffix}",
        "c".repeat(category),
        "n".repeat(name)
    );
    assert_eq!(
        reference.chars().count(),
        characters,
        "the reference built for {characters} characters holds {}",
        reference.chars().count()
    );
    reference
}

/// An ARN exactly `characters` characters long: `prefix`, then `filler` repeated, then
/// `suffix` — for a member whose pattern admits any length of the segment between the two.
/// The length is counted in CHARACTERS, so a `filler` wider than one byte builds a value
/// inside the bound whose byte count is past it.
fn padded_arn(prefix: &str, suffix: &str, filler: char, characters: usize) -> String {
    let fixed = prefix.chars().count() + suffix.chars().count();
    assert!(
        characters > fixed,
        "a {characters}-character ARN cannot be built from {prefix:?} and {suffix:?}"
    );
    let value = format!(
        "{prefix}{}{suffix}",
        filler.to_string().repeat(characters - fixed)
    );
    assert_eq!(
        value.chars().count(),
        characters,
        "the ARN built for {characters} characters holds {}",
        value.chars().count()
    );
    value
}

/// Rule 3, part four: the LENGTH bound is part of each member's grammar. A value the
/// member's `@pattern` admits at its published maximum is accepted — whatever the service
/// then answers about the resource, it is not the malformed-ARN refusal — and the same
/// value one character longer earns that refusal.
///
/// The maxima are the members' own: `ApprovalTeamArn` and `SessionArn` are
/// `@length(20..2048)`, `UnqualifiedPolicyArn` and `QualifiedPolicyArn`
/// `@length(max: 1224)` and `IdcInstanceArn` `@length(20..2048)`
/// (`smithy_query(query="shape",shape="ApprovalTeamArn,SessionArn,UnqualifiedPolicyArn,
/// QualifiedPolicyArn,IdcInstanceArn")`). The lower bound of 20 needs no row of its own:
/// no value any of these patterns admits is that short, and the shorter values are part
/// one's table.
#[tokio::test]
async fn an_arn_at_its_members_length_maximum_is_accepted_and_one_past_it_is_refused() {
    let harness = Harness::new();
    let own = engine::emulator_account_id();
    let team_base = format!("arn:aws:mpa:{REGION}:{own}:approval-team/");
    let session_base = format!("arn:aws:mpa:{REGION}:{own}:session/team/");
    // `arn:` + a padded partition + the fixed instance infix and a 16-character id, which
    // `IdcInstanceArn`'s pattern fixes exactly.
    let instance_suffix = ":sso:::instance/ins-0123456789abcdef";

    // (case, the value, its length, whether that length is inside the member's bound)
    let addressed: Vec<(&str, ArnMember, String, bool)> = vec![
        (
            "an approval team ARN at ApprovalTeamArn's maximum",
            ArnMember::GetApprovalTeam,
            padded_arn(&team_base, "", 't', MAX_ADDRESSED_ARN),
            true,
        ),
        (
            "an approval team ARN one character past it",
            ArnMember::GetApprovalTeam,
            padded_arn(&team_base, "", 't', MAX_ADDRESSED_ARN + 1),
            false,
        ),
        (
            "a session ARN at SessionArn's maximum",
            ArnMember::GetSession,
            padded_arn(&session_base, "", 's', MAX_ADDRESSED_ARN),
            true,
        ),
        (
            "a session ARN one character past it",
            ArnMember::CancelSession,
            padded_arn(&session_base, "", 's', MAX_ADDRESSED_ARN + 1),
            false,
        ),
        (
            "a qualified policy reference at QualifiedPolicyArn's maximum",
            ArnMember::GetPolicyVersion,
            policy_reference("aws", MAX_POLICY_REFERENCE, Some("1")),
            true,
        ),
        (
            "a qualified policy reference one character past it",
            ArnMember::GetPolicyVersion,
            policy_reference("aws", MAX_POLICY_REFERENCE + 1, Some("1")),
            false,
        ),
        (
            "a policy ARN at UnqualifiedPolicyArn's maximum",
            ArnMember::ListPolicyVersions,
            policy_reference("aws", MAX_POLICY_REFERENCE, None),
            true,
        ),
        (
            "a policy ARN one character past it",
            ArnMember::ListPolicyVersions,
            policy_reference("aws", MAX_POLICY_REFERENCE + 1, None),
            false,
        ),
    ];

    for (case, member, value, inside) in addressed {
        let case = format!("{member:?} / {case}");
        let (status, body) = call_with_arn(&harness, member, &value).await;
        if inside {
            assert_not_malformed_arn(&case, status, &body);
        } else {
            assert_modelled_malformed_arn(&case, status, &body);
        }
    }

    // The two ARNs a request carries in its body, the same two rows each.
    for (case, value, inside) in [
        (
            "a qualified policy reference at QualifiedPolicyArn's maximum",
            policy_reference("aws", MAX_POLICY_REFERENCE, Some("1")),
            true,
        ),
        (
            "a qualified policy reference one character past it",
            policy_reference("aws", MAX_POLICY_REFERENCE + 1, Some("1")),
            false,
        ),
    ] {
        let case = format!("PolicyReference$PolicyArn / {case}");
        let (status, body) = harness
            .create(&create_body_attaching("length-bound-team", &value))
            .await;
        if inside {
            assert_not_malformed_arn(&case, status, &body);
        } else {
            assert_modelled_malformed_arn(&case, status, &body);
        }
    }

    for (case, total, inside) in [
        (
            "an instance ARN at IdcInstanceArn's maximum",
            MAX_ADDRESSED_ARN,
            true,
        ),
        (
            "an instance ARN one character past it",
            MAX_ADDRESSED_ARN + 1,
            false,
        ),
    ] {
        let case = format!("IamIdentityCenter$InstanceArn / {case}");
        let value = padded_arn("arn:", instance_suffix, 'p', total);
        let (status, body) = create_identity_source(&harness, &value).await;
        if inside {
            assert_not_malformed_arn(&case, status, &body);
        } else {
            assert_modelled_malformed_arn(&case, status, &body);
        }
    }
}

// =============================================================================
// Rule 3, part five: the UNIT each member's length bound is counted in
// =============================================================================

/// Characters of filler a policy row spends in the partition — inside the `.{1,63}` both
/// policy patterns put there, so the rest of a row's length goes on the two
/// `[a-zA-Z0-9_\.-]{1,1023}` segments, which admit ASCII alone.
const POLICY_PARTITION_CHARACTERS: usize = 62;

/// The character WIDTHS the rows span, each as a filler for the PARTITION field — the one
/// field every ARN pattern of this service leaves open to a character outside ASCII:
/// `aws(-[^:]+)?` for `ApprovalTeamArn` and `SessionArn` (`[^:]` is any character but a
/// colon), `.{1,63}` for both policy members and `.+` for `IdcInstanceArn`. A modelled
/// `@length` counts CHARACTERS, so a value built from the wider fillers is inside its
/// member's bound while its byte count is well past it.
const PARTITION_FILLERS: [(&str, char); 4] = [
    ("one-byte characters", 'a'),
    ("two-byte characters", 'é'),
    ("three-byte characters", '✓'),
    ("four-byte characters", '𝄞'),
];

/// An approval-team ARN of exactly `characters` characters in `account`, its partition
/// padded with `filler` ([`padded_arn`]): `ApprovalTeamArn`'s pattern puts `aws(-[^:]+)?`
/// there, so after `aws-` any run of non-colon characters is one the member admits.
fn team_arn_of(account: &str, filler: char, characters: usize) -> String {
    padded_arn(
        "arn:aws-",
        &format!(":mpa:{REGION}:{account}:approval-team/t"),
        filler,
        characters,
    )
}

/// A session ARN of exactly `characters` characters in `account`, padded the same way —
/// `SessionArn`'s pattern declares the same partition field.
fn session_arn_of(account: &str, filler: char, characters: usize) -> String {
    padded_arn(
        "arn:aws-",
        &format!(":mpa:{REGION}:{account}:session/team/s-1"),
        filler,
        characters,
    )
}

/// An IAM Identity Center instance ARN of exactly `characters` characters, its `.+`
/// partition padded with `filler` and the resource segment the one `IdcInstanceArn`'s
/// pattern fixes.
fn instance_arn_of(filler: char, characters: usize) -> String {
    padded_arn(
        "arn:",
        ":sso:::instance/ins-0123456789abcdef",
        filler,
        characters,
    )
}

/// A policy reference of exactly `characters` characters whose partition is
/// [`POLICY_PARTITION_CHARACTERS`] of `filler` ([`policy_reference`], the builder part four
/// drives with the `aws` partition), qualified by `version` when one is named.
fn policy_reference_of(filler: char, characters: usize, version: Option<&str>) -> String {
    policy_reference(
        &filler.to_string().repeat(POLICY_PARTITION_CHARACTERS),
        characters,
        version,
    )
}

/// The members addressed by an `ApprovalTeamArn`, which all take that member's bound.
const TEAM_ADDRESSED: [ArnMember; 6] = [
    ArnMember::GetApprovalTeam,
    ArnMember::UpdateApprovalTeam,
    ArnMember::StartActiveApprovalTeamDeletion,
    ArnMember::DeleteInactiveApprovalTeamVersion,
    ArnMember::ListSessions,
    ArnMember::StartApprovalTeamBaseline,
];

/// The members addressed by a `SessionArn`.
const SESSION_ADDRESSED: [ArnMember; 2] = [ArnMember::GetSession, ArnMember::CancelSession];

/// One row of the unit table: the value, the bound its member declares, and whether that
/// value's CHARACTER count is inside it.
struct UnitRow {
    case: String,
    member: ArnMember,
    value: String,
    bound: usize,
    inside: bool,
}

/// The unit table: every ARN-valued member the model gives a `@pattern` and a `@length`,
/// crossed with the character widths [`PARTITION_FILLERS`] spans, at its bound and one
/// character past it.
fn unit_rows() -> Vec<UnitRow> {
    let own: &str = engine::emulator_account_id();
    let mut rows = Vec::new();
    for (width, filler) in PARTITION_FILLERS {
        for inside in [true, false] {
            let addressed = MAX_ADDRESSED_ARN + usize::from(!inside);
            let reference = MAX_POLICY_REFERENCE + usize::from(!inside);
            let at = if inside { "at" } else { "one character past" };
            for member in TEAM_ADDRESSED {
                rows.push(UnitRow {
                    case: format!("a team ARN of {width} {at} ApprovalTeamArn's maximum"),
                    member,
                    value: team_arn_of(own, filler, addressed),
                    bound: MAX_ADDRESSED_ARN,
                    inside,
                });
            }
            for member in SESSION_ADDRESSED {
                rows.push(UnitRow {
                    case: format!("a session ARN of {width} {at} SessionArn's maximum"),
                    member,
                    value: session_arn_of(own, filler, addressed),
                    bound: MAX_ADDRESSED_ARN,
                    inside,
                });
            }
            rows.push(UnitRow {
                case: format!("a qualified reference of {width} {at} QualifiedPolicyArn's maximum"),
                member: ArnMember::GetPolicyVersion,
                value: policy_reference_of(filler, reference, Some("1")),
                bound: MAX_POLICY_REFERENCE,
                inside,
            });
            rows.push(UnitRow {
                case: format!(
                    "an unqualified policy ARN of {width} {at} UnqualifiedPolicyArn's maximum"
                ),
                member: ArnMember::ListPolicyVersions,
                value: policy_reference_of(filler, reference, None),
                bound: MAX_POLICY_REFERENCE,
                inside,
            });
        }
    }
    rows
}

/// Rule 3, part five: the length bound in each member's grammar is counted in the unit a
/// modelled `@length` measures a string in — CHARACTERS. A value whose characters stay
/// inside its member's maximum is judged by the rest of the grammar and then by the
/// lookup, however many BYTES those characters take; one character past the maximum is the
/// malformed-ARN refusal, at every width.
#[tokio::test]
async fn an_arn_inside_its_members_character_length_bound_is_accepted_whatever_its_bytes() {
    let harness = Harness::new();
    let mut wider_than_the_bound_in_bytes = 0_usize;

    for row in unit_rows() {
        let UnitRow {
            case,
            member,
            value,
            bound,
            inside,
        } = row;
        let case = format!("{member:?} / {case}");
        let characters = value.chars().count();
        assert_eq!(
            characters,
            bound + usize::from(!inside),
            "case {case:?}: the row was built {characters} characters long"
        );
        if value.len() > bound {
            wider_than_the_bound_in_bytes += 1;
        }

        let (status, body) = call_with_arn(&harness, member, &value).await;
        if inside {
            assert_not_malformed_arn(&case, status, &body);
        } else {
            assert_modelled_malformed_arn(&case, status, &body);
        }
    }

    // The table only tests the UNIT if some of its rows are inside the bound in
    // characters while past it in bytes, which is what the wider fillers are for.
    assert!(
        wider_than_the_bound_in_bytes > 0,
        "no row of the table ran a value past its member's bound in bytes, so the table \
         says nothing about the unit"
    );
}

/// A value of the APPROVAL-TEAM family, in the caller's own account.
fn own_team_arn(filler: char, characters: usize) -> String {
    team_arn_of(engine::emulator_account_id(), filler, characters)
}

/// A value of the SESSION family, in the caller's own account.
fn own_session_arn(filler: char, characters: usize) -> String {
    session_arn_of(engine::emulator_account_id(), filler, characters)
}

/// A value of the QUALIFIED-POLICY family.
fn qualified_reference(filler: char, characters: usize) -> String {
    policy_reference_of(filler, characters, Some("1"))
}

/// A value of the UNQUALIFIED-POLICY family.
fn unqualified_reference(filler: char, characters: usize) -> String {
    policy_reference_of(filler, characters, None)
}

/// The same rule on the grammar predicates themselves, including the one no operation of
/// this crate addresses a resource with (`IdcInstanceArn`, carried in a create's body):
/// each grammar accepts a value at its member's maximum in characters and refuses one
/// character past it, whatever the width of those characters.
#[test]
fn every_modelled_arn_grammar_counts_its_length_bound_in_characters() {
    /// A member family: its name, its grammar, its `@length` maximum, and how a value of
    /// a given length in that family is built.
    type Family = (&'static str, fn(&str) -> bool, usize, fn(char, usize) -> String);
    let families: [Family; 5] = [
        (
            "approval team",
            state::addressed_arn::is_approval_team_arn,
            MAX_ADDRESSED_ARN,
            own_team_arn,
        ),
        (
            "session",
            state::addressed_arn::is_session_arn,
            MAX_ADDRESSED_ARN,
            own_session_arn,
        ),
        (
            "identity center instance",
            state::addressed_arn::is_idc_instance_arn,
            MAX_ADDRESSED_ARN,
            instance_arn_of,
        ),
        (
            "qualified policy",
            state::addressed_arn::is_qualified_policy_arn,
            MAX_POLICY_REFERENCE,
            qualified_reference,
        ),
        (
            "unqualified policy",
            state::addressed_arn::is_unqualified_policy_arn,
            MAX_POLICY_REFERENCE,
            unqualified_reference,
        ),
    ];

    for (family, grammar, bound, build) in families {
        for (width, filler) in PARTITION_FILLERS {
            let at_the_bound = build(filler, bound);
            // The row is about the unit only if the value's bytes and characters differ
            // where it matters: a wider filler puts the byte count past the bound.
            assert_eq!(
                at_the_bound.len() > bound,
                !filler.is_ascii(),
                "case {family:?} / {width}: the value at the bound is {} bytes for a bound \
                 of {bound}",
                at_the_bound.len()
            );
            assert!(
                grammar(&at_the_bound),
                "case {family:?} / {width}: a value at the member's maximum in characters \
                 was refused ({} bytes)",
                at_the_bound.len()
            );
            let past_the_bound = build(filler, bound + 1);
            assert!(
                !grammar(&past_the_bound),
                "case {family:?} / {width}: a value one character past the member's maximum \
                 was accepted ({} characters)",
                past_the_bound.chars().count()
            );
        }
    }
}

/// What a value inside the bound is then judged by: the ARN grammar having accepted it,
/// the answer comes from the account boundary and the lookup, exactly as it does for an
/// all-ASCII ARN — so the refusals a client reads are the resource's, not the grammar's.
#[tokio::test]
async fn a_multibyte_arn_inside_the_bound_is_answered_by_the_boundary_and_the_lookup() {
    let harness = Harness::new();
    let own: &str = engine::emulator_account_id();
    const FOREIGN_ACCOUNT: &str = "999999999999";

    for (width, filler) in PARTITION_FILLERS {
        // A team's existence IS reported, and nothing is stored under this ARN.
        let case = format!("an unknown team ARN of {width}");
        let (status, body) = call_with_arn(
            &harness,
            ArnMember::GetApprovalTeam,
            &team_arn_of(own, filler, MAX_ADDRESSED_ARN),
        )
        .await;
        assert_eq!(
            status, 404,
            "case {case:?}: expected the lookup's 404, got {status} with {body:?}"
        );
        assert_eq!(
            error_code(&body),
            "ResourceNotFoundException",
            "case {case:?}: wrong error code in {body:?}"
        );
        assert_eq!(
            message(&body),
            state::RESOURCE_NOT_FOUND_MESSAGE,
            "case {case:?}: wrong refusal wording in {body:?}"
        );

        // The account boundary is read off the ARN before any lookup.
        let case = format!("a team ARN of {width} in another account");
        let (status, body) = call_with_arn(
            &harness,
            ArnMember::GetApprovalTeam,
            &team_arn_of(FOREIGN_ACCOUNT, filler, MAX_ADDRESSED_ARN),
        )
        .await;
        assert_eq!(
            status, 403,
            "case {case:?}: expected the boundary's 403, got {status} with {body:?}"
        );
        assert_eq!(
            error_code(&body),
            "AccessDeniedException",
            "case {case:?}: wrong error code in {body:?}"
        );

        // A session's existence is NOT reported, so an unresolvable one is denied.
        let case = format!("an unknown session ARN of {width}");
        let (status, body) = call_with_arn(
            &harness,
            ArnMember::GetSession,
            &session_arn_of(own, filler, MAX_ADDRESSED_ARN),
        )
        .await;
        assert_eq!(
            status, 403,
            "case {case:?}: expected the undisclosed 403, got {status} with {body:?}"
        );
        assert_eq!(
            error_code(&body),
            "AccessDeniedException",
            "case {case:?}: wrong error code in {body:?}"
        );
        assert_eq!(
            message(&body),
            state::ACCESS_DENIED_MESSAGE,
            "case {case:?}: wrong refusal wording in {body:?}"
        );
    }
}
