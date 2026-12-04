// SPDX-License-Identifier: CC0-1.0

//! How Clean Rooms CLASSIFIES a refusal: which modelled error shape, which HTTP status,
//! and what the message is composed from.
//!
//! Three rules are under test, each asserted over a TABLE whose rows differ along what
//! the rule generalises over rather than re-running one recorded request:
//!
//! 1. `CreateMembership` by an account that already holds a membership in the
//!    collaboration is an input-validation refusal — `ValidationException` (400) —
//!    naming the account the membership would have been created for and the INVITED
//!    state a member has to be in for one to be creatable. It is terminal, not the
//!    retryable resource conflict a 409 announces.
//! 2. A `collaborationIdentifier` the caller is not authorized to is an authorization
//!    refusal — `AccessDeniedException` (403) — on every operation that takes one, and
//!    the three indistinguishable cases (never created, deleted, caller not part of it)
//!    get the same answer: authorization to a collaboration lives in the collaboration
//!    and disappears with it, and `GetCollaboration` models no not-found error at all.
//!    Its message is the authorization-failure form: the calling principal, the action
//!    and the resource.
//! 3. A membership lookup that finds nothing reports a message composed from the
//!    requested `membershipIdentifier` AND the resolved caller account, because
//!    membership ids are account-scoped.
//! 4. A request a MODELLED input constraint refuses is a `ValidationException` (400)
//!    whose body carries all three members that shape declares: the `reason` naming the
//!    failure's class, one `fieldList` entry per offending member, and a `message` that
//!    states those entries' sentences inside this API's "invalid request parameter"
//!    envelope.
//!
//! Every request goes over the wire through the same `MultiServiceRouter` the production
//! router uses.

use serde_json::{json, Value};

use super::cleanrooms_collaboration_lifecycle::{
    account_id, collaboration_owned_elsewhere, error_code, error_message, minimal_collaboration,
    Emulator, ALL_LOG_STATUSES, ALL_MEMBER_ABILITIES, REGION,
};

/// An account id that is not the caller's, used to make a stored collaboration one the
/// caller is not part of. Twelve digits, the form `AccountId` declares.
const FOREIGN_ACCOUNT: &str = "210987654321";

/// Syntactically valid collaboration/membership ids (the model's `UUID` form) that no
/// create in these tests mints.
const NEVER_MINTED_IDS: [&str; 3] = [
    "00000000-0000-0000-0000-000000000000",
    "ffffffff-ffff-ffff-ffff-ffffffffffff",
    "0123456f-89ab-cdef-0123-456789abcdef",
];

/// One row of the duplicate-join table: a collaboration to create, the membership
/// request to repeat, and how many times to repeat it.
struct JoinCase {
    label: &'static str,
    collaboration: Value,
    membership: Value,
    repeats: usize,
}

fn join_cases() -> Vec<JoinCase> {
    vec![
        JoinCase {
            label: "minimal collaboration, minimal membership, one repeat",
            collaboration: minimal_collaboration("dup-minimal"),
            membership: json!({ "queryLogStatus": "ENABLED" }),
            repeats: 1,
        },
        JoinCase {
            label: "every member ability, membership with logs/metrics/tags, three repeats",
            collaboration: json!({
                "name": "dup-rich",
                "description": "duplicate join",
                "creatorDisplayName": "rich-creator",
                "creatorMemberAbilities": ALL_MEMBER_ABILITIES,
                "members": [],
                "queryLogStatus": ALL_LOG_STATUSES[1],
            }),
            membership: json!({
                "queryLogStatus": ALL_LOG_STATUSES[0],
                "jobLogStatus": ALL_LOG_STATUSES[1],
                "isMetricsEnabled": true,
                "tags": { "team": "data" },
                "paymentConfiguration": {
                    "queryCompute": { "isResponsible": true },
                },
            }),
            repeats: 3,
        },
        JoinCase {
            label: "collaboration with another declared member, two repeats",
            collaboration: json!({
                "name": "dup-with-members",
                "creatorDisplayName": "creator",
                "creatorMemberAbilities": ["CAN_QUERY", "CAN_RECEIVE_RESULTS"],
                "members": [{
                    "accountId": FOREIGN_ACCOUNT,
                    "displayName": "invited",
                    "memberAbilities": [],
                }],
                "queryLogStatus": ALL_LOG_STATUSES[0],
            }),
            membership: json!({
                "queryLogStatus": ALL_LOG_STATUSES[1],
                "isMetricsEnabled": false,
            }),
            repeats: 2,
        },
    ]
}

#[tokio::test]
async fn a_repeat_join_is_refused_as_input_validation_naming_the_account() {
    let emulator = Emulator::new();

    for case in join_cases() {
        let (status, created) = emulator.create_collaboration(case.collaboration.clone()).await;
        assert_eq!(
            status, 200,
            "case {:?}: CreateCollaboration failed with {status}: {created}",
            case.label
        );
        let collaboration_id = created["collaboration"]["id"].as_str().unwrap().to_string();

        let mut body = case.membership.clone();
        body["collaborationIdentifier"] = json!(collaboration_id);
        let (status, joined) = emulator.create_membership(body.clone()).await;
        assert_eq!(
            status, 200,
            "case {:?}: the first join must succeed, got {status} with {joined}",
            case.label
        );
        let membership = joined["membership"].clone();
        let membership_id = membership["id"].as_str().unwrap().to_string();

        for attempt in 1..=case.repeats {
            let (status, refusal) = emulator.create_membership(body.clone()).await;
            assert_eq!(
                status, 400,
                "case {:?} attempt {attempt}: expected 400, got {status} with {refusal}",
                case.label
            );
            assert_eq!(
                error_code(&refusal),
                "ValidationException",
                "case {:?} attempt {attempt}: expected ValidationException, got {refusal}",
                case.label
            );
            // Composed from the caller account the membership would be created for and
            // the state that account must be in for a membership to be creatable.
            let message = error_message(&refusal);
            assert_eq!(
                message,
                format!(
                    "Cannot create membership for account: {}. Memberships can only be created \
                     for members in INVITED state",
                    account_id()
                ),
                "case {:?} attempt {attempt}: the message must name the account and the \
                 INVITED-state precondition, got {message:?}",
                case.label
            );
            // And the refusal is terminal: nothing was created, nothing was replaced.
            let (status, fetched) = emulator.get_membership(&membership_id).await;
            assert_eq!(
                status, 200,
                "case {:?} attempt {attempt}: the first membership must survive, got {status} \
                 with {fetched}",
                case.label
            );
            assert_eq!(
                fetched["membership"], membership,
                "case {:?} attempt {attempt}: a refused join must not change the membership, \
                 got {:?}",
                case.label, fetched["membership"]
            );
        }

        // One membership exists for the pair, whatever the number of attempts.
        let (_, list) = emulator.call("GET", "/memberships", None).await;
        let held: Vec<&str> = list["membershipSummaries"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|summary| summary["collaborationId"] == json!(collaboration_id))
            .map(|summary| summary["id"].as_str().unwrap())
            .collect();
        assert_eq!(
            held,
            vec![membership_id.as_str()],
            "case {:?}: exactly one membership must exist for the pair, got {held:?}",
            case.label
        );
    }
}

#[tokio::test]
async fn a_collaboration_the_caller_cannot_reach_is_refused_as_access_denied() {
    let emulator = Emulator::new();

    // A collaboration the caller IS authorized to, as the control for every row: the
    // gate must refuse only what it should.
    let (_, reachable) = emulator
        .create_collaboration(minimal_collaboration("reachable"))
        .await;
    let reachable_id = reachable["collaboration"]["id"]
        .as_str()
        .unwrap()
        .to_string();

    // Rows span the three ways a collaboration identifier is unreachable, plus the
    // repeat of a delete (DeleteCollaboration is @idempotent, so the second one also
    // succeeds and the read after it answers the same).
    let mut unreachable: Vec<(String, String)> = NEVER_MINTED_IDS
        .iter()
        .map(|id| (format!("never minted {id}"), id.to_string()))
        .collect();

    for (label, deletes) in [("deleted once", 1usize), ("deleted twice", 2)] {
        let (_, created) = emulator
            .create_collaboration(minimal_collaboration(label))
            .await;
        let id = created["collaboration"]["id"].as_str().unwrap().to_string();
        // Joined first, so the row also covers the cascade: the membership survives the
        // collaboration while the collaboration itself becomes unreachable.
        let (status, joined) = emulator
            .create_membership(json!({
                "collaborationIdentifier": id,
                "queryLogStatus": "ENABLED",
            }))
            .await;
        assert_eq!(
            status, 200,
            "case {label:?}: the join must succeed, got {status} with {joined}"
        );
        let membership_id = joined["membership"]["id"].as_str().unwrap().to_string();
        for pass in 1..=deletes {
            let (status, body) = emulator.delete_collaboration(&id).await;
            // `@idempotent` with no 404 declared: with nothing stored under the id there
            // is no owner to refuse on behalf of, so a repeat delete answers the same 204.
            assert_eq!(
                status, 204,
                "case {label:?} delete {pass}: expected 204, got {status} with {body}"
            );
        }
        let (status, body) = emulator.get_membership(&membership_id).await;
        assert_eq!(
            status, 200,
            "case {label:?}: the membership must survive its collaboration, got {status} \
             with {body}"
        );
        assert_eq!(
            body["membership"]["status"].as_str(),
            Some("COLLABORATION_DELETED"),
            "case {label:?}: expected status COLLABORATION_DELETED, got {:?}",
            body["membership"]["status"]
        );
        unreachable.push((label.to_string(), id));
    }

    // A stored collaboration the caller is not part of: created over the wire, then
    // re-owned in the store so neither its creator nor its members name this account.
    {
        let (_, created) = emulator
            .create_collaboration(minimal_collaboration("owned-elsewhere"))
            .await;
        let id = created["collaboration"]["id"].as_str().unwrap().to_string();
        let store = emulator.store();
        let mut store = store.lock();
        let record = store
            .collaborations
            .get_mut(&id)
            .expect("the collaboration just created");
        record.creator_account_id = FOREIGN_ACCOUNT.to_string();
        record.members.clear();
        drop(store);
        unreachable.push(("stored but not this account's".to_string(), id));
    }

    for (label, collaboration_id) in unreachable {
        // GetCollaboration: the model declares no not-found error, so the refusal is
        // the authorization one.
        let (status, body) = emulator.get_collaboration(&collaboration_id).await;
        assert_eq!(
            status, 403,
            "case GetCollaboration {label:?}: expected 403, got {status} with {body}"
        );
        assert_eq!(
            error_code(&body),
            "AccessDeniedException",
            "case GetCollaboration {label:?}: expected AccessDeniedException, got {body}"
        );
        let message = error_message(&body);
        assert_eq!(
            message,
            format!(
                "User: arn:aws:iam::{account}:user/emulator is not authorized to perform: \
                 cleanrooms:GetCollaboration on resource: \
                 arn:aws:cleanrooms:{REGION}:{account}:collaboration/{collaboration_id}",
                account = account_id()
            ),
            "case GetCollaboration {label:?}: the message must name the principal, the action \
             and the collaboration ARN, got {message:?}"
        );

        // CreateMembership resolves the same identifier through the same gate.
        let (status, body) = emulator
            .create_membership(json!({
                "collaborationIdentifier": collaboration_id,
                "queryLogStatus": "DISABLED",
            }))
            .await;
        assert_eq!(
            status, 403,
            "case CreateMembership {label:?}: expected 403, got {status} with {body}"
        );
        assert_eq!(
            error_code(&body),
            "AccessDeniedException",
            "case CreateMembership {label:?}: expected AccessDeniedException, got {body}"
        );

        // The reachable collaboration is unaffected by every refusal above.
        let (status, body) = emulator.get_collaboration(&reachable_id).await;
        assert_eq!(
            status, 200,
            "case {label:?}: the authorized collaboration must still answer, got {status} \
             with {body}"
        );
        assert_eq!(
            body["collaboration"]["id"].as_str(),
            Some(reachable_id.as_str()),
            "case {label:?}: expected {reachable_id}, got {:?}",
            body["collaboration"]["id"]
        );
    }
}

#[tokio::test]
async fn a_membership_lookup_refusal_names_the_id_and_the_caller_account() {
    let emulator = Emulator::new();

    // Rows: ids no create minted, and an id that WAS minted and then deleted — the
    // second kind proves the message is composed per request rather than stored.
    let mut absent: Vec<(String, String)> = NEVER_MINTED_IDS
        .iter()
        .map(|id| (format!("never minted {id}"), id.to_string()))
        .collect();
    {
        // A collaboration this account participates in rather than created, so its own
        // membership is one it may leave (the creator's is removed only with the
        // collaboration).
        let collaboration_id = collaboration_owned_elsewhere(
            &emulator,
            "deleted-membership",
            Some(&[ALL_MEMBER_ABILITIES[0]]),
        )
        .await;
        let (_, joined) = emulator
            .create_membership(json!({
                "collaborationIdentifier": collaboration_id,
                "queryLogStatus": "ENABLED",
            }))
            .await;
        let membership_id = joined["membership"]["id"].as_str().unwrap().to_string();
        let (status, body) = emulator.delete_membership(&membership_id).await;
        assert_eq!(
            status, 204,
            "case deleted membership: expected DeleteMembership 204, got {status} with {body}"
        );
        absent.push(("minted then deleted".to_string(), membership_id));
    }

    for (label, membership_id) in absent {
        // The composition rule: the requested identifier AND the account whose
        // namespace was searched.
        let expected = format!(
            "No such membership: {membership_id} for account {}",
            account_id()
        );
        for (operation, (status, body)) in [
            ("GetMembership", emulator.get_membership(&membership_id).await),
            (
                "DeleteMembership",
                emulator.delete_membership(&membership_id).await,
            ),
        ] {
            assert_eq!(
                status, 404,
                "case {operation} {label:?}: expected 404, got {status} with {body}"
            );
            assert_eq!(
                error_code(&body),
                "ResourceNotFoundException",
                "case {operation} {label:?}: expected ResourceNotFoundException, got {body}"
            );
            assert_eq!(
                error_message(&body),
                expected,
                "case {operation} {label:?}: the message must name the requested id and the \
                 caller account, got {:?}",
                error_message(&body)
            );
        }
    }
}

// ---------------------------------------------------------------------------------------
// Rule 4: a modelled input constraint is refused in the modelled `ValidationException`
// ---------------------------------------------------------------------------------------

/// The FIXED opening of this API's "invalid request parameter" message. What sits between
/// it and the closing period is built from the request: the value each offending member
/// held, where that member sits, and the rule it broke.
const INVALID_PARAMETER_OPENING: &str = "The following request parameter is invalid: ";

/// The one `ValidationExceptionReason` that names an input field (model shape
/// `ValidationExceptionReason`: FIELD_VALIDATION_FAILED | INVALID_CONFIGURATION |
/// INVALID_QUERY | IAM_SYNCHRONIZATION_DELAY).
const FIELD_VALIDATION_FAILED: &str = "FIELD_VALIDATION_FAILED";

/// An id in the form `MembershipIdentifier` declares (len 36..36, pattern
/// `^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$`). No create here mints
/// it: every row below is refused before a handler could look it up.
const WELL_FORMED_MEMBERSHIP_ID: &str = "11111111-1111-1111-1111-111111111111";

/// Thirty-six characters, so the `@length` bound passes and the `@pattern` is what fails.
const PATTERN_BREAKING_MEMBERSHIP_ID: &str = "zzzzzzzz-zzzz-zzzz-zzzz-zzzzzzzzzzzz";

/// `MembershipIdentifier`'s `@pattern` as a refusal advertises it: the expression the model
/// declares (`smithy_query(query="operation",operation="ListProtectedJobs")`) without the
/// `^`/`$` pair it writes to demand a whole-value match.
const MEMBERSHIP_ID_PATTERN: &str =
    "[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}";

/// The requirement half of a `@pattern` clause for `pattern`.
fn must_match(pattern: &str) -> String {
    format!("Member must satisfy regular expression pattern: {pattern}")
}

/// `AnalysisTemplateArn`'s `@pattern`, as `smithy_query(query="shape",
/// shape="ProtectedJobParameters")` reports it, and the expression a refusal advertises:
/// the same text without the `^`/`$` pair the model writes to demand a whole-value match.
const ANALYSIS_TEMPLATE_ARN_PATTERN: &str =
    r"arn:aws[-a-z]*:cleanrooms:[\w]{2}-[\w]{4,9}-[\d]:[\d]{12}:membership/[\d\w-]+/analysistemplate/[\d\w-]+";

/// An analysis template ARN inside that pattern and inside `@length` 0..200.
fn passable_analysis_template_arn() -> String {
    format!(
        "arn:aws:cleanrooms:{REGION}:{}:membership/{WELL_FORMED_MEMBERSHIP_ID}/analysistemplate/\
         22222222-2222-2222-2222-222222222222",
        account_id()
    )
}

/// A `StartProtectedJob` body whose `computeConfiguration.worker.number` is `number` and
/// whose every other member satisfies the model.
fn protected_job_body(number: i64) -> Value {
    json!({
        "type": "PYSPARK",
        "jobParameters": { "analysisTemplateArn": passable_analysis_template_arn() },
        "computeConfiguration": { "worker": { "type": "CR.1X", "number": number } },
    })
}

/// One offending member, as the refusal reports it: the input parameter a `fieldList`
/// entry names, where in the request it sits, the value it held, and the rule it broke.
struct Offender {
    /// The `fieldList` entry's `name`: the input parameter, with no path and no subscript.
    name: &'static str,
    /// The member path the clause states — the dotted trail from the input inwards.
    path: &'static str,
    /// The value the request carried at that member, as the clause quotes it.
    value: String,
    /// The requirement half of the clause, which is the shared rendering of the broken
    /// constraint trait.
    requirement: String,
}

impl Offender {
    /// The sentence this member is reported with, in both the `fieldList` entry and the
    /// message.
    fn clause(&self) -> String {
        format!(
            "Value '{}' at '{}' failed to satisfy constraint: {}",
            self.value, self.path, self.requirement
        )
    }
}

/// One row of the constraint table: a request, and every member its refusal must report.
struct ConstraintCase {
    label: &'static str,
    method: &'static str,
    path: String,
    body: Option<Value>,
    offenders: Vec<Offender>,
}

fn offender(name: &'static str, path: &'static str, value: &str, requirement: String) -> Offender {
    Offender {
        name,
        path,
        value: value.to_string(),
        requirement,
    }
}

/// Rows spanning what the rule generalises over: every constraint class this model puts on
/// an input member (`@range` on both sides, `@length`, `@pattern`, an enum's value set),
/// every place a member sits (a URI label, a query parameter, a body member, a member of a
/// nested structure, a member reached through a union), and a request breaking two rules at
/// once.
fn constraint_cases() -> Vec<ConstraintCase> {
    let jobs = format!("/memberships/{WELL_FORMED_MEMBERSHIP_ID}/protectedJobs");
    vec![
        ConstraintCase {
            // `ProtectedJobWorkerComputeConfiguration$number` is @range(min 4, max 1024).
            label: "a worker count below the range minimum, reached through a union",
            method: "POST",
            path: jobs.clone(),
            body: Some(protected_job_body(3)),
            offenders: vec![offender(
                "number",
                "computeConfiguration.worker.number",
                "3",
                "Member must have value greater than or equal to 4".to_string(),
            )],
        },
        ConstraintCase {
            label: "a worker count above the range maximum",
            method: "POST",
            path: jobs.clone(),
            body: Some(protected_job_body(1025)),
            offenders: vec![offender(
                "number",
                "computeConfiguration.worker.number",
                "1025",
                "Member must have value less than or equal to 1024".to_string(),
            )],
        },
        ConstraintCase {
            label: "an analysis template ARN outside its pattern, nested in a structure",
            method: "POST",
            path: jobs.clone(),
            body: Some(json!({
                "type": "PYSPARK",
                "jobParameters": {
                    "analysisTemplateArn":
                        "arn:aws:cleanrooms:us-west-2:000000000000:analysistemplate/not-a-template",
                },
                "computeConfiguration": { "worker": { "type": "CR.4X", "number": 4 } },
            })),
            offenders: vec![offender(
                "analysisTemplateArn",
                "jobParameters.analysisTemplateArn",
                "arn:aws:cleanrooms:us-west-2:000000000000:analysistemplate/not-a-template",
                must_match(ANALYSIS_TEMPLATE_ARN_PATTERN),
            )],
        },
        ConstraintCase {
            // `ProtectedJobType`'s only value is PYSPARK.
            label: "a job type outside the modelled value set",
            method: "POST",
            path: jobs.clone(),
            body: Some(json!({
                "type": "SQL",
                "jobParameters": { "analysisTemplateArn": passable_analysis_template_arn() },
                "computeConfiguration": { "worker": { "type": "CR.1X", "number": 4 } },
            })),
            offenders: vec![offender(
                "type",
                "type",
                "SQL",
                "Member must satisfy enum value set: [PYSPARK]".to_string(),
            )],
        },
        ConstraintCase {
            // `MaxResults` is @range(min 1, max 100), carried as a query parameter.
            label: "a page size below the range minimum, in a query parameter",
            method: "GET",
            path: format!("{jobs}?maxResults=0"),
            body: None,
            offenders: vec![offender(
                "maxResults",
                "maxResults",
                "0",
                "Member must have value greater than or equal to 1".to_string(),
            )],
        },
        ConstraintCase {
            label: "a page size above the range maximum",
            method: "GET",
            path: format!("{jobs}?maxResults=101"),
            body: None,
            offenders: vec![offender(
                "maxResults",
                "maxResults",
                "101",
                "Member must have value less than or equal to 100".to_string(),
            )],
        },
        ConstraintCase {
            // `MembershipIdentifier` is @length(36, 36) AND @pattern, so a short id breaks
            // both and every broken rule is reported.
            label: "a membership id shorter than its length bound, in a URI label",
            method: "GET",
            path: "/memberships/short/protectedJobs".to_string(),
            body: None,
            offenders: vec![
                offender(
                    "membershipIdentifier",
                    "membershipIdentifier",
                    "short",
                    "Member must have length greater than or equal to 36".to_string(),
                ),
                offender(
                    "membershipIdentifier",
                    "membershipIdentifier",
                    "short",
                    must_match(MEMBERSHIP_ID_PATTERN),
                ),
            ],
        },
        ConstraintCase {
            label: "a membership id of the right length outside its pattern",
            method: "GET",
            path: format!("/memberships/{PATTERN_BREAKING_MEMBERSHIP_ID}/protectedJobs"),
            body: None,
            offenders: vec![offender(
                "membershipIdentifier",
                "membershipIdentifier",
                PATTERN_BREAKING_MEMBERSHIP_ID,
                must_match(MEMBERSHIP_ID_PATTERN),
            )],
        },
        ConstraintCase {
            label: "two members broken at once, in the label and in the body",
            method: "POST",
            path: format!("/memberships/{PATTERN_BREAKING_MEMBERSHIP_ID}/protectedJobs"),
            body: Some(protected_job_body(1)),
            offenders: vec![
                offender(
                    "membershipIdentifier",
                    "membershipIdentifier",
                    PATTERN_BREAKING_MEMBERSHIP_ID,
                    must_match(MEMBERSHIP_ID_PATTERN),
                ),
                offender(
                    "number",
                    "computeConfiguration.worker.number",
                    "1",
                    "Member must have value greater than or equal to 4".to_string(),
                ),
            ],
        },
    ]
}

/// The `fieldList` of a refusal body, as the `(name, message)` pairs a client reads it as.
fn reported_fields(label: &str, body: &Value) -> Vec<(String, String)> {
    body.get("fieldList")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("case {label:?}: expected a fieldList, got {body}"))
        .iter()
        .map(|entry| {
            let member = |name: &str| {
                entry
                    .get(name)
                    .and_then(Value::as_str)
                    .unwrap_or_else(|| {
                        panic!("case {label:?}: a fieldList entry must carry {name}, got {entry}")
                    })
                    .to_string()
            };
            (member("name"), member("message"))
        })
        .collect()
}

#[tokio::test]
async fn a_modelled_constraint_refusal_carries_the_reason_the_field_list_and_the_sentence() {
    let emulator = Emulator::new();

    for case in constraint_cases() {
        let (status, error_type, body) = emulator
            .call_with_error_type(case.method, &case.path, case.body.clone())
            .await;
        assert_eq!(
            status, 400,
            "case {:?}: expected 400 for a value outside a modelled constraint, got {status} \
             with {body}",
            case.label
        );
        assert_eq!(
            error_code(&body),
            "ValidationException",
            "case {:?}: expected the body to name ValidationException, got {body}",
            case.label
        );
        assert_eq!(
            error_type, "ValidationException",
            "case {:?}: expected x-amzn-errortype ValidationException, got {error_type:?} with \
             {body}",
            case.label
        );
        assert_eq!(
            body.get("reason").and_then(Value::as_str),
            Some(FIELD_VALIDATION_FAILED),
            "case {:?}: a member-constraint failure must report the field-validation reason, \
             got {body}",
            case.label
        );

        // One `fieldList` entry per offending member, each naming the input parameter and
        // restating that member's own sentence. Compared as a set: which member the walk
        // reaches first is not part of the rule.
        let reported = reported_fields(case.label, &body);
        let mut reported_sorted = reported.clone();
        reported_sorted.sort();
        let mut expected: Vec<(String, String)> = case
            .offenders
            .iter()
            .map(|offender| (offender.name.to_string(), offender.clause()))
            .collect();
        expected.sort();
        assert_eq!(
            reported_sorted, expected,
            "case {:?}: expected one fieldList entry per offending member, got {body}",
            case.label
        );

        // And the message is those same sentences inside this API's envelope: the fixed
        // opening, the clauses the body itself reports, and the closing period.
        let clauses: Vec<&str> = reported
            .iter()
            .map(|(_, message)| message.as_str())
            .collect();
        assert_eq!(
            error_message(&body),
            format!("{INVALID_PARAMETER_OPENING}{}.", clauses.join("; ")),
            "case {:?}: the message must state every clause inside the fixed envelope, got {:?}",
            case.label,
            error_message(&body)
        );
    }
}

#[tokio::test]
async fn a_request_inside_every_modelled_constraint_is_not_an_input_refusal() {
    let emulator = Emulator::new();

    // The control for the table above: the same operations, with every member inside its
    // declared bounds — including each bound's inside edge — are judged on what they ask
    // for, not refused on their members. None of these resolves to a stored membership, so
    // none of them is a 400.
    let jobs = format!("/memberships/{WELL_FORMED_MEMBERSHIP_ID}/protectedJobs");
    let accepted: Vec<(&str, &str, String, Option<Value>)> = vec![
        ("the minimum worker count", "POST", jobs.clone(), Some(protected_job_body(4))),
        ("the maximum worker count", "POST", jobs.clone(), Some(protected_job_body(1024))),
        ("the minimum page size", "GET", format!("{jobs}?maxResults=1"), None),
        ("the maximum page size", "GET", format!("{jobs}?maxResults=100"), None),
        ("no optional member at all", "GET", jobs.clone(), None),
    ];

    for (label, method, path, body) in accepted {
        let (status, answer) = emulator.call(method, &path, body).await;
        assert_ne!(
            status, 400,
            "case {label:?}: a request inside every modelled constraint must not be refused \
             on its members, got {status} with {answer}"
        );
        assert_ne!(
            error_code(&answer),
            "ValidationException",
            "case {label:?}: expected no input-validation refusal, got {answer}"
        );
    }
}
