// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for `ModifyVerifiedAccessGroupPolicy` and the reader it writes for,
//! `GetVerifiedAccessGroupPolicy`, driven over the wire the service actually speaks — `ec2Query`,
//! through the crate's shared [`super::ec2_query`] harness.
//!
//! The rule under test: a policy modification REPLACES, ON THE STORED VERIFIED ACCESS GROUP THE
//! REQUEST NAMES, EXACTLY THE POLICY MEMBERS THE REQUEST CARRIES — the policy document, whether
//! that document is in force, and the server-side-encryption options — leaves every member it
//! does not carry as it stands, and answers the policy the store then holds, so a later read of
//! the same group reports what the modification left behind. Around that:
//!
//! 1. every shape a modification request can take applies exactly what it carries, and nothing
//!    else about the group (its id, its ARN, its owner, its instance, its description, its
//!    creation time) moves; a read reports the stored policy, twice over, because reading it
//!    changes nothing;
//! 2. the modification is of the ONE group the request names: the groups beside it keep the
//!    policies they held;
//! 3. one `ClientToken` names one modification — a repeat applies nothing further, and the same
//!    token carrying a DIFFERENT request is refused rather than applied twice — and a token past
//!    the bound this service accepts is refused before anything is written;
//! 4. a group id the account holds no group for is refused HTTP 400
//!    `InvalidVerifiedAccessGroupId.NotFound` by both operations, naming the id the request gave,
//!    and NOTHING is written; a `DryRun` reports the outcome the request would have had and
//!    writes nothing either.
//!
//! Each table row is a distinct input along what the rule generalises over — which members the
//! request carries, whether the group already held a value for them, how long and of which
//! characters the document is, which encryption options are named, in which form the unknown id
//! is given — so no row is the specification.
//!
//! Every group under test is created through `CreateVerifiedAccessGroup` itself; the Verified
//! Access instances those groups hang off are seeded through
//! [`ec2::state::ComAmazonawsEc2Amazonec2State::insert_verified_access_instance`], the writer
//! seam `CreateVerifiedAccessInstance` lands on too — the way the
//! [`super::get_verified_access_group_policy`] suite seeds its own.

use ec2::ops::types::VerifiedAccessInstance;
use ec2::state::{ComAmazonawsEc2Amazonec2State as Ec2State, MAX_CLIENT_TOKEN_CHARS};
use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{as_timestamp, call, element, error_code, error_message, member};

/// The Region every call here is signed for.
const REGION: &str = "eu-west-1";

/// A Cedar policy that admits a group of users — the document most rows start from.
const ALLOW_POLICY: &str =
    "permit(principal, action, resource) when { context.identity.groups.contains(\"sales\") };";

/// A second, differently shaped document: a row that replaces one document with another, and the
/// request a replayed client token must be told apart from.
const DENY_POLICY: &str =
    "forbid(principal, action, resource) unless { context.http_request.method == \"GET\" };";

/// A document whose text carries the characters a form body and an XML response each have to
/// carry through: an ampersand, quotes and a multi-byte character.
const AWKWARD_POLICY: &str =
    "permit(principal, action, resource) when { context.identity.tags == \"ventes & support — équipe\" };";

/// The ARN of a customer managed key, for the rows that name encryption options. The key belongs
/// to another service, so the store keeps it as given.
const KMS_KEY_ARN: &str =
    "arn:aws:kms:eu-west-1:000000000000:key/8d7f6e5d-4c3b-2a19-8765-43210fedcba9";

/// A well-formed Verified Access group id this store holds no group for, in EC2's long id form.
const UNKNOWN_GROUP_ID: &str = "vagr-0123456789abcdef0";

/// The same, in EC2's short id form — an id of the right family and the other published width.
const UNKNOWN_SHORT_GROUP_ID: &str = "vagr-01234567";

/// An id of ANOTHER Verified Access resource family: it names no group however well it reads as
/// an id.
const ENDPOINT_SHAPED_ID: &str = "vae-0123456789abcdef0";

/// A `(key, value)` request parameter.
fn p(key: &str, value: impl Into<String>) -> (String, String) {
    (key.to_string(), value.into())
}

/// One request's form parameters, as the ec2Query harness takes them.
type Params = Vec<(String, String)>;

/// A policy document far longer than a line: the document is the caller's text, so one of many
/// statements has to round-trip whole as well.
fn long_policy() -> String {
    let mut document = String::new();
    for index in 0..40 {
        document.push_str(&format!(
            "permit(principal, action, resource) when {{ context.group == \"team{index}\" }};"
        ));
    }
    document
}

/// Stand up an emulator holding two Verified Access instances a group can be created on.
fn emulator() -> (MultiServiceRouter, std::sync::Arc<engine::InMemoryEngine>, Vec<String>) {
    let (router, engine) = super::ec2_query::emulator();
    let instance_ids = {
        let store = engine.state::<Ec2State>();
        let mut guard = store.lock();
        ["the sales applications", "the support applications"]
            .into_iter()
            .map(|description| {
                guard.insert_verified_access_instance(
                    VerifiedAccessInstance {
                        description: Some(description.to_string()),
                        ..VerifiedAccessInstance::default()
                    },
                    None,
                )
            })
            .collect()
    };
    (router, engine, instance_ids)
}

/// Create a group on `instance_id` carrying `extra` beside the instance it names, and answer the
/// id it was minted under.
async fn create_group(
    case: &str,
    router: &MultiServiceRouter,
    instance_id: &str,
    extra: &[(String, String)],
) -> String {
    let mut params: Params = vec![
        p("VerifiedAccessInstanceId", instance_id.to_string()),
        p("Description", "the group under test"),
    ];
    params.extend_from_slice(extra);
    let (status, body) = call(router, REGION, "CreateVerifiedAccessGroup", &params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: the group under test must be created, got {status} with body {body}"
    );
    element(&body, "verifiedAccessGroupId")
        .unwrap_or_else(|| panic!("case {case:?}: the create must mint a group id: {body}"))
}

/// One `ModifyVerifiedAccessGroupPolicy` call on `group_id`, with `params` beside the id.
async fn modify(
    router: &MultiServiceRouter,
    group_id: &str,
    params: &[(String, String)],
) -> (u16, String) {
    let mut body = vec![p("VerifiedAccessGroupId", group_id)];
    body.extend_from_slice(params);
    call(router, REGION, "ModifyVerifiedAccessGroupPolicy", &body).await
}

/// One `GetVerifiedAccessGroupPolicy` call for `group_id`.
async fn read(router: &MultiServiceRouter, group_id: &str) -> (u16, String) {
    call(
        router,
        REGION,
        "GetVerifiedAccessGroupPolicy",
        &[p("VerifiedAccessGroupId", group_id)],
    )
    .await
}

/// `(the policy document, whether the policy is in force)` as the response `body` reports them —
/// an absent or empty document reads as `None`, which is what a group no document was ever given
/// for reports.
fn reported_policy(body: &str) -> (Option<String>, Option<String>) {
    (
        member(body, "policyDocument").filter(|document| !document.is_empty()),
        member(body, "policyEnabled"),
    )
}

/// Assert that `body` reports `expected_document` and `expected_enabled` as the policy.
fn assert_policy(
    case: &str,
    which: &str,
    body: &str,
    expected_document: Option<&str>,
    expected_enabled: &str,
) {
    let (document, enabled) = reported_policy(body);
    assert_eq!(
        document.as_deref(),
        expected_document,
        "case {case:?}: {which}: expected the policy document {expected_document:?}, got \
         {document:?} in {body}"
    );
    assert_eq!(
        enabled.as_deref(),
        Some(expected_enabled),
        "case {case:?}: {which}: expected policyEnabled {expected_enabled:?}, got {enabled:?} \
         in {body}"
    );
}

/// Assert that the `sseSpecification` of `body` reports `expected` as
/// `(customerManagedKeyEnabled, the key ARN)`.
///
/// The block's own element carries the response namespace, so it is found by its opening tag
/// rather than by an exact `<sseSpecification>`; its two members are the only elements of those
/// names in any body this suite reads.
fn assert_sse(case: &str, which: &str, body: &str, expected: (&str, Option<&str>)) {
    assert!(
        body.contains("<sseSpecification"),
        "case {case:?}: {which} must report the encryption options, got {body}"
    );
    let customer_managed = element(body, "customerManagedKeyEnabled");
    assert_eq!(
        customer_managed.as_deref(),
        Some(expected.0),
        "case {case:?}: {which}: expected customerManagedKeyEnabled {:?}, got \
         {customer_managed:?} in {body}",
        expected.0
    );
    let key_arn = element(body, "kmsKeyArn").filter(|arn| !arn.is_empty());
    assert_eq!(
        key_arn.as_deref(),
        expected.1,
        "case {case:?}: {which}: expected the key ARN {:?}, got {key_arn:?} in {body}",
        expected.1
    );
}

/// `(the stored document, whether it is in force)` the STORE kept for `group_id`, read off the
/// state the handlers share — `None` when the store holds no such group.
fn stored_policy(
    engine: &engine::InMemoryEngine,
    group_id: &str,
) -> Option<(Option<String>, bool)> {
    let state = engine.state::<Ec2State>();
    let guard = state.lock();
    guard
        .verified_access_groups
        .get(group_id)
        .map(|record| (record.policy_document.clone(), record.policy_enabled))
}

/// The members of a stored group no policy modification may touch, in one comparable bundle: the
/// service's own ids, the owning account, the instance the group is on, its description and the
/// instant it was created.
fn untouched_facts(engine: &engine::InMemoryEngine, group_id: &str) -> Vec<Option<String>> {
    let state = engine.state::<Ec2State>();
    let guard = state.lock();
    let group = guard
        .verified_access_groups
        .get(group_id)
        .map(|record| record.view.clone())
        .unwrap_or_else(|| panic!("the store must hold the group {group_id} under test"));
    vec![
        group.verified_access_group_id,
        group.verified_access_group_arn,
        group.owner,
        group.verified_access_instance_id,
        group.description,
        group.creation_time,
        group.deletion_time,
    ]
}

/// `(the creation time, the last updated time)` the store holds for `group_id`, as the instants
/// they name.
fn stamps(engine: &engine::InMemoryEngine, group_id: &str) -> (Option<f64>, Option<f64>) {
    let state = engine.state::<Ec2State>();
    let guard = state.lock();
    let group = guard
        .verified_access_groups
        .get(group_id)
        .map(|record| record.view.clone())
        .unwrap_or_else(|| panic!("the store must hold the group {group_id} under test"));
    (
        group.creation_time.as_deref().and_then(as_timestamp),
        group.last_updated_time.as_deref().and_then(as_timestamp),
    )
}

/// What the whole store holds that a refused or dry-run call must not disturb: every group's
/// policy, and the caller-chosen bytes charged against the store's budget.
#[allow(clippy::type_complexity)]
fn snapshot(engine: &engine::InMemoryEngine) -> (Vec<(String, Option<String>, bool, Option<String>)>, usize) {
    let state = engine.state::<Ec2State>();
    let guard = state.lock();
    let groups = guard
        .verified_access_groups
        .iter()
        .map(|(group_id, record)| {
            (
                group_id.clone(),
                record.policy_document.clone(),
                record.policy_enabled,
                record.view.last_updated_time.clone(),
            )
        })
        .collect();
    (groups, guard.stored_bytes())
}

/// RULE 1: each shape a policy modification can take applies exactly the members it carries,
/// leaves the ones it does not carry as they were, answers the policy the store then holds, and
/// `GetVerifiedAccessGroupPolicy` reports that same policy — twice over, because reading it
/// changes nothing. Nothing else about the group moves.
#[tokio::test]
async fn a_policy_modification_applies_what_it_carries_and_a_read_reports_it() {
    let (router, engine, instance_ids) = emulator();
    // (case, what the create carried, what the modification carries, the document the group must
    // then hold, whether its policy must then be in force, the encryption options it must then
    // report).
    type Row = (
        &'static str,
        Params,
        Params,
        Option<String>,
        &'static str,
        (&'static str, Option<&'static str>),
    );
    let rows: Vec<Row> = vec![
        (
            "a document given to a group created without one",
            Vec::new(),
            vec![p("PolicyDocument", ALLOW_POLICY)],
            Some(ALLOW_POLICY.to_string()),
            "false",
            ("false", None),
        ),
        (
            "a document and the status that puts it in force",
            Vec::new(),
            vec![
                p("PolicyDocument", DENY_POLICY),
                p("PolicyEnabled", "true"),
            ],
            Some(DENY_POLICY.to_string()),
            "true",
            ("false", None),
        ),
        (
            "the status alone, turning off the policy a create was given",
            vec![p("PolicyDocument", ALLOW_POLICY)],
            vec![p("PolicyEnabled", "false")],
            Some(ALLOW_POLICY.to_string()),
            "false",
            ("false", None),
        ),
        (
            "one document replaced by another, the status left alone",
            vec![p("PolicyDocument", ALLOW_POLICY)],
            vec![p("PolicyDocument", DENY_POLICY)],
            Some(DENY_POLICY.to_string()),
            "true",
            ("false", None),
        ),
        (
            "a document of awkward characters, on a group that had none",
            Vec::new(),
            vec![
                p("PolicyDocument", AWKWARD_POLICY),
                p("PolicyEnabled", "true"),
            ],
            Some(AWKWARD_POLICY.to_string()),
            "true",
            ("false", None),
        ),
        (
            "a document far longer than a line",
            vec![p("PolicyDocument", ALLOW_POLICY)],
            vec![p("PolicyDocument", long_policy())],
            Some(long_policy()),
            "true",
            ("false", None),
        ),
        (
            "a blank document replacing a real one: no policy at all",
            vec![p("PolicyDocument", ALLOW_POLICY)],
            vec![p("PolicyDocument", "   \t ")],
            None,
            "false",
            ("false", None),
        ),
        (
            "the encryption options alone, the policy left alone",
            vec![p("PolicyDocument", ALLOW_POLICY)],
            vec![
                p("SseSpecification.CustomerManagedKeyEnabled", "true"),
                p("SseSpecification.KmsKeyArn", KMS_KEY_ARN),
            ],
            Some(ALLOW_POLICY.to_string()),
            "true",
            ("true", Some(KMS_KEY_ARN)),
        ),
        (
            "the encryption options turned back to the service's own key",
            vec![
                p("PolicyDocument", ALLOW_POLICY),
                p("SseSpecification.CustomerManagedKeyEnabled", "true"),
                p("SseSpecification.KmsKeyArn", KMS_KEY_ARN),
            ],
            vec![p("SseSpecification.CustomerManagedKeyEnabled", "false")],
            Some(ALLOW_POLICY.to_string()),
            "true",
            ("false", None),
        ),
        (
            "a request carrying no policy member at all",
            vec![p("PolicyDocument", DENY_POLICY)],
            Vec::new(),
            Some(DENY_POLICY.to_string()),
            "true",
            ("false", None),
        ),
        (
            "a request carrying no policy member on a group that holds none",
            Vec::new(),
            Vec::new(),
            None,
            "false",
            ("false", None),
        ),
    ];

    for (case, created_with, modified_with, expected_document, expected_enabled, expected_sse) in
        rows
    {
        let group_id = create_group(case, &router, &instance_ids[0], &created_with).await;
        let before = untouched_facts(&engine, &group_id);

        let (status, body) = modify(&router, &group_id, &modified_with).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from ModifyVerifiedAccessGroupPolicy, got {status} \
             with body {body}"
        );
        assert_policy(
            case,
            "the modification's answer",
            &body,
            expected_document.as_deref(),
            expected_enabled,
        );
        assert_sse(case, "the modification's answer", &body, expected_sse);

        // The reader reports the policy the modification left behind, and still does when it is
        // asked a second time: a read changes nothing a later caller sees.
        for which in ["the first read", "the second read"] {
            let (status, body) = read(&router, &group_id).await;
            assert_eq!(
                status, 200,
                "case {case:?}: {which}: expected HTTP 200 from GetVerifiedAccessGroupPolicy, \
                 got {status} with body {body}"
            );
            assert_policy(
                case,
                which,
                &body,
                expected_document.as_deref(),
                expected_enabled,
            );
        }

        // The answer is the STORED policy: the document the store kept is the one the request
        // carried, or the one it left alone, and the status the store kept is what backs the
        // reported one.
        let (stored_document, stored_enabled) = stored_policy(&engine, &group_id)
            .unwrap_or_else(|| panic!("case {case:?}: the store must hold the group under test"));
        let stored_reportable = stored_document
            .clone()
            .filter(|document| !document.trim().is_empty());
        assert_eq!(
            stored_reportable.as_deref(),
            expected_document.as_deref(),
            "case {case:?}: expected the store to hold the document the call answered with, got \
             {stored_document:?}"
        );
        assert_eq!(
            stored_enabled && stored_reportable.is_some(),
            expected_enabled == "true",
            "case {case:?}: expected the stored status to back the reported one, got \
             {stored_enabled} over {stored_document:?}"
        );
        assert_eq!(
            untouched_facts(&engine, &group_id),
            before,
            "case {case:?}: a policy modification must leave every other fact of the group as it \
             was"
        );
        // The group's own `LastUpdatedTime` is stamped by the write, so it names an instant no
        // earlier than the one the group was created at.
        let (created_at, updated_at) = stamps(&engine, &group_id);
        assert!(
            created_at.is_some()
                && updated_at.is_some()
                && updated_at >= created_at,
            "case {case:?}: expected the last updated time to be stamped at or after the \
             creation time, got {created_at:?} and {updated_at:?}"
        );
    }
}

/// RULE 2: the modification is of the ONE group the request names.
#[tokio::test]
async fn only_the_group_the_request_names_is_modified() {
    let case = "three groups, one of them modified";
    let (router, engine, instance_ids) = emulator();
    // (which seeded instance the group hangs off, the document it is created with).
    let rows: Vec<(usize, Option<&str>)> =
        vec![(0, Some(ALLOW_POLICY)), (1, Some(DENY_POLICY)), (1, None)];

    let mut created: Vec<String> = Vec::new();
    for (instance, document) in rows {
        let extra: Params = document
            .map(|document| vec![p("PolicyDocument", document)])
            .unwrap_or_default();
        created.push(create_group(case, &router, &instance_ids[instance], &extra).await);
    }

    let before: Vec<Option<(Option<String>, bool)>> = created
        .iter()
        .map(|group_id| stored_policy(&engine, group_id))
        .collect();

    let (status, body) = modify(
        &router,
        &created[1],
        &[
            p("PolicyDocument", AWKWARD_POLICY),
            p("PolicyEnabled", "false"),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200, got {status} with body {body}"
    );

    for (index, group_id) in created.iter().enumerate() {
        let (status, body) = read(&router, group_id).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 for {group_id}, got {status} with body {body}"
        );
        let expected = if index == 1 {
            (Some(AWKWARD_POLICY.to_string()), false)
        } else {
            let (document, enabled) = before[index].clone().unwrap_or((None, false));
            (document, enabled)
        };
        let (document, enabled) = reported_policy(&body);
        assert_eq!(
            (document, enabled.as_deref() == Some("true")),
            expected,
            "case {case:?}: expected the group {group_id} to report {expected:?}, got {body}"
        );
    }
}

/// RULE 3: one `ClientToken` names one modification.
#[tokio::test]
async fn one_client_token_names_one_modification() {
    let case = "a modification replayed under its own token";
    let (router, engine, instance_ids) = emulator();
    let group_id = create_group(case, &router, &instance_ids[0], &[]).await;
    let other_group_id = create_group(case, &router, &instance_ids[1], &[]).await;
    let token = "0f8b7a6c-5d4e-3f21-9876-543210fedcba";
    let request = vec![
        p("PolicyDocument", ALLOW_POLICY),
        p("PolicyEnabled", "true"),
        p("ClientToken", token),
    ];

    let (status, first) = modify(&router, &group_id, &request).await;
    assert_eq!(
        status, 200,
        "case {case:?}: the first modification must succeed, got {status} with body {first}"
    );
    let after_first = snapshot(&engine);

    // A repeat of the SAME request applies nothing further — not even a second
    // `LastUpdatedTime` — and answers the policy as it stands.
    let (status, replay) = modify(&router, &group_id, &request).await;
    assert_eq!(
        status, 200,
        "case {case:?}: a replay must be accepted, got {status} with body {replay}"
    );
    assert_eq!(
        reported_policy(&replay),
        reported_policy(&first),
        "case {case:?}: a replay must answer what the first call answered, got {replay} after \
         {first}"
    );
    assert_eq!(
        snapshot(&engine),
        after_first,
        "case {case:?}: a replay must write nothing further"
    );

    // The SAME token carrying a DIFFERENT request is the mismatch EC2 refuses.
    // (case, the differing request).
    let mismatches: Vec<(&str, Params)> = vec![
        (
            "the same token with another document",
            vec![
                p("PolicyDocument", DENY_POLICY),
                p("PolicyEnabled", "true"),
                p("ClientToken", token),
            ],
        ),
        (
            "the same token with another status",
            vec![
                p("PolicyDocument", ALLOW_POLICY),
                p("PolicyEnabled", "false"),
                p("ClientToken", token),
            ],
        ),
        (
            "the same token with encryption options the first request did not carry",
            vec![
                p("PolicyDocument", ALLOW_POLICY),
                p("PolicyEnabled", "true"),
                p("SseSpecification.CustomerManagedKeyEnabled", "true"),
                p("ClientToken", token),
            ],
        ),
    ];
    for (mismatch_case, differing) in mismatches {
        let (status, body) = modify(&router, &group_id, &differing).await;
        assert_eq!(
            status, 400,
            "case {mismatch_case:?}: expected HTTP 400, got {status} with body {body}"
        );
        assert_eq!(
            error_code(&body),
            "IdempotentParameterMismatch",
            "case {mismatch_case:?}: expected the mismatch EC2 refuses with, got {body}"
        );
        assert_eq!(
            snapshot(&engine),
            after_first,
            "case {mismatch_case:?}: a refused modification must write nothing"
        );
    }

    // The same token naming ANOTHER group is another request too.
    let (status, body) = modify(&router, &other_group_id, &request).await;
    assert_eq!(
        status, 400,
        "case {case:?}: the same token on another group is another request, got {status} with \
         body {body}"
    );
    assert_eq!(
        error_code(&body),
        "IdempotentParameterMismatch",
        "case {case:?}: expected the mismatch EC2 refuses with, got {body}"
    );
    assert_eq!(
        snapshot(&engine),
        after_first,
        "case {case:?}: a refused modification must write nothing"
    );
}

/// RULE 3, continued: a client token past the bound this service accepts is refused before
/// anything is written, and one AT the bound is accepted.
#[tokio::test]
async fn a_client_token_past_the_bound_is_refused() {
    let (router, engine, instance_ids) = emulator();
    // (case, how many characters the token has, the status and the code it is answered with).
    let rows: Vec<(&str, usize, u16, &str)> = vec![
        ("a token of a single character", 1, 200, ""),
        (
            "a token exactly at the bound",
            MAX_CLIENT_TOKEN_CHARS,
            200,
            "",
        ),
        (
            "a token one character past the bound",
            MAX_CLIENT_TOKEN_CHARS + 1,
            400,
            "InvalidParameterValue",
        ),
        (
            "a token far past the bound",
            MAX_CLIENT_TOKEN_CHARS * 4,
            400,
            "InvalidParameterValue",
        ),
    ];

    for (case, characters, expected_status, expected_code) in rows {
        let group_id = create_group(case, &router, &instance_ids[0], &[]).await;
        let before = snapshot(&engine);
        let token = "t".repeat(characters);

        let (status, body) = modify(
            &router,
            &group_id,
            &[p("PolicyDocument", ALLOW_POLICY), p("ClientToken", token)],
        )
        .await;
        assert_eq!(
            status, expected_status,
            "case {case:?}: expected HTTP {expected_status}, got {status} with body {body}"
        );
        if expected_status == 200 {
            assert_policy(
                case,
                "the accepted modification",
                &body,
                Some(ALLOW_POLICY),
                "false",
            );
        } else {
            assert_eq!(
                error_code(&body),
                expected_code,
                "case {case:?}: expected {expected_code}, got {body}"
            );
            assert_eq!(
                error_message(&body),
                format!("clientToken accepts at most {MAX_CLIENT_TOKEN_CHARS} characters"),
                "case {case:?}: expected the bound to be named, got {:?}",
                error_message(&body)
            );
            assert_eq!(
                snapshot(&engine),
                before,
                "case {case:?}: a refused modification must write nothing"
            );
        }
    }
}

/// RULE 4: an id the account holds no group for is refused by BOTH operations, whatever form it
/// takes, and nothing is written.
#[tokio::test]
async fn an_id_that_names_no_group_is_refused() {
    // (case, the id the request names, whether it is the id of a real instance of this account).
    let rows: Vec<(&str, &str, bool)> = vec![
        ("a well-formed long id nothing minted", UNKNOWN_GROUP_ID, false),
        ("the same in the short id form", UNKNOWN_SHORT_GROUP_ID, false),
        ("an id of another Verified Access family", ENDPOINT_SHAPED_ID, false),
        ("text that is no EC2 id at all", "not-an-id", false),
        (
            "the id of the Verified Access instance the groups hang off",
            "",
            true,
        ),
    ];

    for (case, named, use_instance_id) in rows {
        let (router, engine, instance_ids) = emulator();
        // A group this account really holds, so the refusal is about the id the request named
        // rather than about an empty store.
        create_group(
            case,
            &router,
            &instance_ids[0],
            &[p("PolicyDocument", ALLOW_POLICY)],
        )
        .await;
        let group_id = if use_instance_id {
            instance_ids[0].clone()
        } else {
            named.to_string()
        };
        let before = snapshot(&engine);

        for (action, (status, body)) in [
            (
                "ModifyVerifiedAccessGroupPolicy",
                modify(
                    &router,
                    &group_id,
                    &[p("PolicyDocument", DENY_POLICY), p("PolicyEnabled", "true")],
                )
                .await,
            ),
            ("GetVerifiedAccessGroupPolicy", read(&router, &group_id).await),
        ] {
            assert_eq!(
                status, 400,
                "case {case:?}: expected HTTP 400 from {action} for {group_id}, got {status} \
                 with body {body}"
            );
            assert_eq!(
                error_code(&body),
                "InvalidVerifiedAccessGroupId.NotFound",
                "case {case:?}: expected the group's own NotFound code from {action}, got {body}"
            );
            assert_eq!(
                error_message(&body),
                format!("The verified-access-group ID '{group_id}' does not exist"),
                "case {case:?}: expected {action} to name the id the request gave, got {:?}",
                error_message(&body)
            );
        }
        assert_eq!(
            snapshot(&engine),
            before,
            "case {case:?}: a refused call must leave the store exactly as it was"
        );
    }
}

/// RULE 4, continued: a `DryRun` reports the outcome the request would have had and writes
/// nothing.
#[tokio::test]
async fn a_dry_run_reports_the_outcome_the_request_would_have_had() {
    // (case, whether the group the request names is one this account holds, the status and the
    // code the flag is answered with).
    let rows: Vec<(&str, bool, u16, &str)> = vec![
        ("a group this account holds", true, 412, "DryRunOperation"),
        (
            "an id nothing minted",
            false,
            400,
            "InvalidVerifiedAccessGroupId.NotFound",
        ),
    ];

    for (case, held, expected_status, expected_code) in rows {
        let (router, engine, instance_ids) = emulator();
        let group_id = create_group(
            case,
            &router,
            &instance_ids[0],
            &[p("PolicyDocument", ALLOW_POLICY)],
        )
        .await;
        let named = if held {
            group_id.clone()
        } else {
            UNKNOWN_GROUP_ID.to_string()
        };
        let before = snapshot(&engine);

        let (status, body) = modify(
            &router,
            &named,
            &[
                p("PolicyDocument", DENY_POLICY),
                p("PolicyEnabled", "false"),
                p("DryRun", "true"),
            ],
        )
        .await;
        assert_eq!(
            status, expected_status,
            "case {case:?}: expected HTTP {expected_status}, got {status} with body {body}"
        );
        assert_eq!(
            error_code(&body),
            expected_code,
            "case {case:?}: expected {expected_code}, got {body}"
        );
        assert_eq!(
            snapshot(&engine),
            before,
            "case {case:?}: a dry run must write nothing"
        );

        // `DryRun=false` is not a dry run: it is an ordinary modification, which writes.
        let (status, body) = modify(
            &router,
            &group_id,
            &[
                p("PolicyDocument", DENY_POLICY),
                p("PolicyEnabled", "false"),
                p("DryRun", "false"),
            ],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: DryRun=false is an ordinary call, got {status} with body {body}"
        );
        assert_policy(
            case,
            "the ordinary modification",
            &body,
            Some(DENY_POLICY),
            "false",
        );
        assert_eq!(
            stored_policy(&engine, &group_id),
            Some((Some(DENY_POLICY.to_string()), false)),
            "case {case:?}: the ordinary modification must be what the store then holds"
        );
    }
}
