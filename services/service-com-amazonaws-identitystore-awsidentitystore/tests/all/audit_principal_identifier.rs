// SPDX-License-Identifier: CC0-1.0

//! The two rules this service's attribution is held to: the audit MEMBERS a response
//! reports, and the access RECORD a state-changing call leaves.
//!
//! RULE (the reported members): every audit member this service reports — `CreatedBy` and
//! `UpdatedBy` on a user,
//! a group and a group membership — carries the IDENTIFIER of the principal whose
//! credential the request was signed with: the unique id that identifies a principal on
//! AWS, the value the account's identity service reports for that credential. It is never
//! an ARN (an ARN addresses a principal, it does not identify one) and never anything
//! spelled out of the credential's access key id, which no identity service resolves to a
//! principal.
//!
//! RULE (the access record): a call of this service that is served by a handler which
//! CHANGES stored state leaves exactly ONE record on the emulator's audit trace target
//! ([`AUDIT_TARGET`]), naming the operation that ran, the caller the request presented,
//! the identity store it addressed, the class and id of the resource it named, the
//! attribute paths it asked for and how the call ended — whichever way the handler
//! returned, so an attempted change that was refused is attributed too. A call that only
//! REPORTS leaves none, because it changes nothing to attribute. The record is metadata:
//! it carries no `@sensitive` value, and nothing about it reaches the answer or the
//! store. Its cases are the second half of this file, below [`audit_capture`].
//!
//! Driven end to end over HTTP through [`crate::harness`]: nothing reaches into the state
//! struct, so a value that is not the one the write persisted cannot pass.
//!
//! The suites are TABLES whose rows differ along what the rule generalises over: which
//! resource carries the member (user, group, membership), which READER reports it (a
//! describe and the listing of the same resource, which cannot disagree) and the access
//! key id the call presents — its text, its length and its case — because the rule is that
//! none of that reaches the value.
//!
//! Only ONE principal exists in this suite's engine: it mounts this service alone, so the
//! account holds no identity record for any key a row presents and every one of them
//! speaks for the principal of the credential the emulator publishes. That two callers
//! which ARE two identities are recorded as two principals — an IAM user holding its own
//! access key, a role session — is a question about three services at once and is pinned
//! by the cross-service suite `identitystore_records_the_calling_principal` in
//! `core/router/tests/all/`.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, OnceLock};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{
    emulator, ok, ok_as, refused_as, string, MISSING_STORE, NOT_FOUND, STORE,
};

/// The type prefixes an AWS principal unique id carries, from IAM's "unique identifier
/// prefixes": `AIDA` for an IAM user and `AROA` for a role (the two principals a request
/// to this emulator can speak for). Stated here so a row asserts the CLASS of identifier
/// rather than one value.
const PRINCIPAL_ID_PREFIXES: [&str; 2] = ["AIDA", "AROA"];

/// How long an AWS unique id is: a four-character type prefix plus 17 more characters.
const PRINCIPAL_ID_LEN: usize = 21;

/// Assert `value` is a principal identifier of the class AWS reports: an AWS unique id —
/// one of [`PRINCIPAL_ID_PREFIXES`] followed by 17 characters of the uppercase
/// alphanumeric alphabet those ids are drawn from — optionally followed by `:<session
/// name>`, which is how a role SESSION is identified.
///
/// Shared with [`crate::identity_store_resolution_and_updates`], which reads the same
/// members from the create/update rules' point of view.
pub fn assert_principal_identifier(value: &str, case: &str) {
    assert!(
        !value.starts_with("arn:"),
        "case {case:?}: a principal identifier is not an ARN, got {value:?}"
    );
    let (principal, session) = match value.split_once(':') {
        Some((principal, session)) => (principal, Some(session)),
        None => (value, None),
    };
    assert!(
        PRINCIPAL_ID_PREFIXES
            .iter()
            .any(|prefix| principal.starts_with(prefix)),
        "case {case:?}: expected one of the AWS unique-id prefixes \
         {PRINCIPAL_ID_PREFIXES:?}, got {value:?}"
    );
    assert_eq!(
        principal.chars().count(),
        PRINCIPAL_ID_LEN,
        "case {case:?}: expected an AWS unique id of {PRINCIPAL_ID_LEN} characters, \
         got {value:?}"
    );
    assert!(
        principal
            .chars()
            .all(|character| character.is_ascii_uppercase() || character.is_ascii_digit()),
        "case {case:?}: expected an AWS unique id's uppercase alphanumeric alphabet, \
         got {value:?}"
    );
    if let Some(session) = session {
        assert!(
            !session.is_empty(),
            "case {case:?}: a role session identifier names its session, got {value:?}"
        );
    }
}

/// The access key ids the rows present. They differ in TEXT, LENGTH and CASE, which is
/// what the rule generalises over: none of it may reach the recorded principal.
const CALLERS: [(&str, &str); 4] = [
    ("the default caller", "AKIDIDENTITYSTORE"),
    ("a 20-character key id", "AKIAIOSFODNN7EXAMPLE"),
    ("a short key id", "AKIDX"),
    ("a lower-case key id", "akidlowercase"),
];

/// Create a user as `akid` and answer its `UserId`.
async fn create_user(
    router: &MultiServiceRouter,
    akid: &str,
    user_name: &str,
    case: &str,
) -> String {
    let created = ok_as(
        router,
        akid,
        "CreateUser",
        json!({ "IdentityStoreId": STORE, "UserName": user_name }),
        case,
    )
    .await;
    string(&created, "UserId", case)
}

/// Create a group as `akid` and answer its `GroupId`.
async fn create_group(
    router: &MultiServiceRouter,
    akid: &str,
    display_name: &str,
    case: &str,
) -> String {
    let created = ok_as(
        router,
        akid,
        "CreateGroup",
        json!({ "IdentityStoreId": STORE, "DisplayName": display_name }),
        case,
    )
    .await;
    string(&created, "GroupId", case)
}

/// The `CreatedBy` and `UpdatedBy` a response reports for one resource.
fn audit_members(body: &Value, case: &str) -> (String, String) {
    (
        string(body, "CreatedBy", case),
        string(body, "UpdatedBy", case),
    )
}

/// Every reader of every resource reports the calling principal's identifier, in the
/// class AWS reports it, whatever access key id the call presented — and the describe and
/// the listing of one resource report the same value.
#[tokio::test]
async fn every_audit_member_reports_the_calling_principal_identifier() {
    let router = emulator();
    let mut recorded: Vec<(&str, String)> = Vec::new();

    for (index, (case, akid)) in CALLERS.iter().enumerate() {
        let user = create_user(&router, akid, &format!("audited-user-{index}"), case).await;
        let group = create_group(&router, akid, &format!("audited-group-{index}"), case).await;
        let membership = ok_as(
            &router,
            akid,
            "CreateGroupMembership",
            json!({
                "IdentityStoreId": STORE,
                "GroupId": group.clone(),
                "MemberId": { "UserId": user.clone() },
            }),
            case,
        )
        .await;
        let membership_id = string(&membership, "MembershipId", case);

        // (reader, the body the audit members are read from)
        let described_user = ok(
            &router,
            "DescribeUser",
            json!({ "IdentityStoreId": STORE, "UserId": user.clone() }),
            case,
        )
        .await;
        let listed_users = ok(
            &router,
            "ListUsers",
            json!({ "IdentityStoreId": STORE }),
            case,
        )
        .await;
        let listed_user = listed_users["Users"]
            .as_array()
            .and_then(|users| {
                users
                    .iter()
                    .find(|listed| listed["UserId"].as_str() == Some(user.as_str()))
            })
            .unwrap_or_else(|| panic!("case {case:?}: the created user is listed: {listed_users}"))
            .clone();
        let described_group = ok(
            &router,
            "DescribeGroup",
            json!({ "IdentityStoreId": STORE, "GroupId": group.clone() }),
            case,
        )
        .await;
        let listed_groups = ok(
            &router,
            "ListGroups",
            json!({ "IdentityStoreId": STORE }),
            case,
        )
        .await;
        let listed_group = listed_groups["Groups"]
            .as_array()
            .and_then(|groups| {
                groups
                    .iter()
                    .find(|listed| listed["GroupId"].as_str() == Some(group.as_str()))
            })
            .unwrap_or_else(|| {
                panic!("case {case:?}: the created group is listed: {listed_groups}")
            })
            .clone();
        let described_membership = ok(
            &router,
            "DescribeGroupMembership",
            json!({ "IdentityStoreId": STORE, "MembershipId": membership_id.clone() }),
            case,
        )
        .await;
        let listed_memberships = ok(
            &router,
            "ListGroupMemberships",
            json!({ "IdentityStoreId": STORE, "GroupId": group.clone() }),
            case,
        )
        .await;
        let listed_membership = listed_memberships["GroupMemberships"][0].clone();

        let readers = [
            ("DescribeUser", described_user),
            ("ListUsers", listed_user),
            ("DescribeGroup", described_group),
            ("ListGroups", listed_group),
            ("DescribeGroupMembership", described_membership),
            ("ListGroupMemberships", listed_membership),
        ];
        for (reader, body) in readers {
            let row = format!("{case} read by {reader}");
            let (created_by, updated_by) = audit_members(&body, &row);
            assert_principal_identifier(&created_by, &row);
            assert_principal_identifier(&updated_by, &row);
            assert_eq!(
                created_by, updated_by,
                "case {row:?}: nothing has updated the resource, so the last write is the \
                 create, got {body}"
            );
            assert!(
                !created_by.contains(akid),
                "case {row:?}: the recorded principal carries nothing of the access key id \
                 {akid:?}, got {created_by:?}"
            );
            recorded.push((*case, created_by));
        }
    }

    // Every key a row presented is one the account holds no identity record for, so all of
    // them speak for the one principal the published credential speaks for: the recorded
    // value follows the IDENTITY, not the key text.
    let first = recorded
        .first()
        .map(|(_, principal)| principal.clone())
        .expect("the table recorded at least one principal");
    for (case, principal) in &recorded {
        assert_eq!(
            principal, &first,
            "case {case:?}: every caller the account holds no identity record for speaks \
             for one principal, got {principal:?} beside {first:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// The access record a state-changing call leaves.
//
// Everything below drives the same front door as the cases above and reads the trail
// back through a `tracing` subscriber, so a record this service does not emit cannot
// pass.
// ---------------------------------------------------------------------------

/// The target an access record is emitted on, transcribed here so the assertions name it
/// independently of the recorder under test.
const AUDIT_TARGET: &str = "emulator::audit";

/// The access key id each case signs with — one per test, so the records of a sibling
/// test or a sibling suite running in parallel over the same routes are neither counted
/// here nor drained from under it. That is what lets an assertion demand EXACTLY one
/// record per call.
const WRITE_TRAIL_AKID: &str = "AKIDAUDITWRITETRAIL";
const READ_TRAIL_AKID: &str = "AKIDAUDITREADTRAIL";
const REFUSAL_AKID: &str = "AKIDAUDITREFUSALS";
const ATTRIBUTE_AKID: &str = "AKIDAUDITATTRIBUTES";
const FIRST_CALLER_AKID: &str = "AKIDAUDITFIRSTCALLER";
/// A second caller, spelled in lower case: the record names the identity the REQUEST
/// presented, whatever its text and case.
const SECOND_CALLER_AKID: &str = "akidauditsecondcaller";

/// The `ResourceType` tokens a record's `resource_type` carries, from the modelled
/// `ResourceType` enum (`smithy_query(query="shape",shape="ResourceType")`:
/// `GROUP | USER | IDENTITY_STORE | GROUP_MEMBERSHIP | RESOURCE_POLICY`). The four below
/// are the subjects this API's write paths have; no operation of it writes a resource
/// policy.
const USER_TYPE: &str = "USER";
const GROUP_TYPE: &str = "GROUP";
const MEMBERSHIP_TYPE: &str = "GROUP_MEMBERSHIP";
const IDENTITY_STORE_TYPE: &str = "IDENTITY_STORE";

/// A network configuration inside the published constraints, for the one operation whose
/// subject is the identity store itself.
fn a_network_configuration() -> Value {
    json!({ "VpceAccessRequired": true, "ApiAllowSourceIps": ["10.0.0.0/8"] })
}

/// The ARN of the store `identity_store_id` names, the other form the modelled
/// `IdentityStoreId` pattern admits
/// (`arn:aws[a-z-]*:identitystore::\d{12}:identitystore/<id>`).
fn store_arn(identity_store_id: &str) -> String {
    format!(
        "arn:aws:identitystore::{}:identitystore/{identity_store_id}",
        engine::emulator_account_id()
    )
}

// ---------------------------------------------------------------------------
// The capture: one `tracing` subscriber for this test binary.
// ---------------------------------------------------------------------------

/// One captured record, as the FIELD MAP the subscriber visited.
///
/// Kept as fields rather than as a rendered line, so an assertion compares a whole field
/// value and `operation=CreateGroup` can never pass for a `CreateGroupMembership` record.
#[derive(Clone, Debug, Default)]
struct AuditRecord(BTreeMap<String, String>);

impl AuditRecord {
    /// The value the record carries for `name`, or the empty string when it carries no
    /// such field.
    fn field(&self, name: &str) -> String {
        self.0.get(name).cloned().unwrap_or_default()
    }
}

impl tracing::field::Visit for AuditRecord {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        self.0
            .insert(field.name().to_string(), format!("{value:?}"));
    }

    fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
        self.0.insert(field.name().to_string(), value.to_string());
    }
}

/// A `tracing` subscriber that keeps every [`AUDIT_TARGET`] event so a case can read the
/// trail back.
///
/// Written against `tracing`'s own `Subscriber` trait rather than pulling in a formatting
/// subscriber, so capturing records adds no dependency. Events on every other target are
/// dropped: what these cases assert is what reached the audit target.
#[derive(Clone, Default)]
struct CapturedRecords(Arc<Mutex<Vec<AuditRecord>>>);

impl CapturedRecords {
    /// The records captured so far that calls signing with `akid` wrote, TAKEN from the
    /// buffer and leaving every other test's records in it.
    fn drain_for(&self, akid: &str) -> Vec<AuditRecord> {
        let caller = format!("{akid:?}");
        let mut held = self.0.lock().expect("the audit capture lock");
        let (mine, theirs): (Vec<AuditRecord>, Vec<AuditRecord>) = std::mem::take(&mut *held)
            .into_iter()
            .partition(|record| record.field("caller") == caller);
        *held = theirs;
        mine
    }
}

impl tracing::Subscriber for CapturedRecords {
    fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
        metadata.target() == AUDIT_TARGET && *metadata.level() <= tracing::Level::INFO
    }

    fn new_span(&self, _span: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        // This service emits events, never spans; an id is still required by the trait.
        tracing::span::Id::from_u64(1)
    }

    fn record(&self, _span: &tracing::span::Id, _values: &tracing::span::Record<'_>) {}

    fn record_follows_from(&self, _span: &tracing::span::Id, _follows: &tracing::span::Id) {}

    fn event(&self, event: &tracing::Event<'_>) {
        if event.metadata().target() != AUDIT_TARGET {
            return;
        }
        let mut record = AuditRecord::default();
        event.record(&mut record);
        self.0.lock().expect("the audit capture lock").push(record);
    }

    fn enter(&self, _span: &tracing::span::Id) {}

    fn exit(&self, _span: &tracing::span::Id) {}
}

/// This binary's capture, installed on first use as its ONE global `tracing` subscriber.
///
/// Global rather than scoped on purpose: `tracing` caches per callsite whether any
/// subscriber is interested, that cache is process-wide, and tests run in parallel on
/// other threads. A test binary admits exactly one global default, so this function owns
/// it and every case below shares it, told apart by the access key id each signs with.
fn audit_capture() -> &'static CapturedRecords {
    static CAPTURE: OnceLock<CapturedRecords> = OnceLock::new();
    CAPTURE.get_or_init(|| {
        let captured = CapturedRecords::default();
        tracing::subscriber::set_global_default(captured.clone())
            .expect("this module is the only installer of a global tracing subscriber");
        captured
    })
}

// ---------------------------------------------------------------------------
// What a record must carry.
// ---------------------------------------------------------------------------

/// The record one call owes, field for field.
struct Expect<'a> {
    /// The operation that ran, as the framework routed it.
    operation: &'a str,
    /// The access key id the request presented.
    caller: &'a str,
    /// The identity store the request addressed, as the request spelled it.
    identity_store: &'a str,
    /// The class of resource the call writes, as the modelled `ResourceType` names it.
    resource_type: &'a str,
    /// The resource the call named, or `None` for a call that never had one in hand (a
    /// create refused before it minted an id).
    resource: Option<&'a str>,
    /// The attribute paths the call asked for, in request order.
    attributes: &'a [&'a str],
    /// The revision the call left the resource at, or `None` for a call whose subject
    /// carries none.
    revision: Option<&'a str>,
    /// How the call ended.
    outcome: &'a str,
}

/// The one record a state-changing call owes, asserted field by field so a failure says
/// which half is wrong.
///
/// Every request-derived value is compared in the `Debug` form the record writes it in —
/// which is what keeps a value a caller chose from ending the line and forging a second
/// record — while the operation, the resource class and the outcome are this crate's own
/// tokens and are written plainly.
fn assert_one_record(records: &[AuditRecord], case: &str, expect: &Expect<'_>) {
    assert_eq!(
        records.len(),
        1,
        "case {case:?}: a state-changing call leaves exactly one access record, \
         got {records:?}"
    );
    let record = &records[0];
    let attributes: Vec<String> = expect
        .attributes
        .iter()
        .map(|path| (*path).to_string())
        .collect();
    let expected = [
        ("operation", expect.operation.to_string()),
        ("caller", format!("{:?}", expect.caller)),
        ("identity_store", format!("{:?}", expect.identity_store)),
        ("resource_type", expect.resource_type.to_string()),
        (
            "resource",
            format!("{:?}", expect.resource.unwrap_or_default()),
        ),
        ("attributes", format!("{attributes:?}")),
        (
            "revision",
            format!("{:?}", expect.revision.unwrap_or_default()),
        ),
        ("outcome", expect.outcome.to_string()),
    ];
    for (field, value) in expected {
        let actual = record.field(field);
        assert_eq!(
            actual, value,
            "case {case:?}: expected the record's {field} to be {value:?}, got {actual:?} \
             in {record:?}"
        );
    }
}

/// A call that changes nothing leaves nothing to attribute.
fn assert_no_record(records: &[AuditRecord], case: &str) {
    assert!(
        records.is_empty(),
        "case {case:?}: a reporting call changes nothing, so it leaves no access record, \
         got {records:?}"
    );
}

/// One row of the attribute-path table: the `AttributeOperation`s the call names, as
/// `(AttributePath, AttributeValue)` pairs, and the paths the record must then carry.
struct AttributeRow<'a> {
    case: &'a str,
    operations: &'a [(&'a str, &'a str)],
    expected: &'a [&'a str],
}

// ---------------------------------------------------------------------------
// The cases.
// ---------------------------------------------------------------------------

/// RULE: every operation of this service whose handler changes stored state leaves one
/// record naming the operation, the caller, the store, the resource and the outcome.
///
/// The rows are the NINE write paths of this crate — the three creates, the two resource
/// updates, the store's own update, and the three deletes — each driven end to end and
/// read back before the next one runs, so "exactly one record per call" is what is
/// asserted. The no-op successes are rows of their own: the idempotent repeat of each
/// delete, and the store update that was asked for no change.
#[tokio::test]
async fn every_state_changing_operation_leaves_one_access_record() {
    let capture = audit_capture();
    let router = emulator();
    let akid = WRITE_TRAIL_AKID;

    let case = "CreateUser minting a user";
    let created_user = ok_as(
        &router,
        akid,
        "CreateUser",
        json!({ "IdentityStoreId": STORE, "UserName": "write-trail-member" }),
        case,
    )
    .await;
    let user = string(&created_user, "UserId", case);
    let user_revision = string(&created_user, "Revision", case);
    assert_one_record(
        &capture.drain_for(akid),
        case,
        &Expect {
            operation: "CreateUser",
            caller: akid,
            identity_store: STORE,
            resource_type: USER_TYPE,
            resource: Some(&user),
            attributes: &[],
            revision: Some(&user_revision),
            outcome: "created",
        },
    );

    let case = "CreateGroup minting a group";
    let created_group = ok_as(
        &router,
        akid,
        "CreateGroup",
        json!({ "IdentityStoreId": STORE, "DisplayName": "write-trail-group" }),
        case,
    )
    .await;
    let group = string(&created_group, "GroupId", case);
    let group_revision = string(&created_group, "Revision", case);
    assert_one_record(
        &capture.drain_for(akid),
        case,
        &Expect {
            operation: "CreateGroup",
            caller: akid,
            identity_store: STORE,
            resource_type: GROUP_TYPE,
            resource: Some(&group),
            attributes: &[],
            revision: Some(&group_revision),
            outcome: "created",
        },
    );

    let case = "CreateGroupMembership joining the user to the group";
    let created_membership = ok_as(
        &router,
        akid,
        "CreateGroupMembership",
        json!({
            "IdentityStoreId": STORE,
            "GroupId": group.clone(),
            "MemberId": { "UserId": user.clone() },
        }),
        case,
    )
    .await;
    let membership = string(&created_membership, "MembershipId", case);
    assert_one_record(
        &capture.drain_for(akid),
        case,
        &Expect {
            operation: "CreateGroupMembership",
            caller: akid,
            identity_store: STORE,
            resource_type: MEMBERSHIP_TYPE,
            resource: Some(&membership),
            attributes: &[],
            // A membership carries no revision: the modelled `GroupMembership` has no
            // `Revision` member, so the record states none.
            revision: None,
            outcome: "created",
        },
    );

    let case = "UpdateUser applying an attribute";
    let updated_user = ok_as(
        &router,
        akid,
        "UpdateUser",
        json!({
            "IdentityStoreId": STORE,
            "UserId": user.clone(),
            "Operations": [{ "AttributePath": "displayName", "AttributeValue": "Audited" }],
        }),
        case,
    )
    .await;
    let user_revision = string(&updated_user, "Revision", case);
    assert_one_record(
        &capture.drain_for(akid),
        case,
        &Expect {
            operation: "UpdateUser",
            caller: akid,
            identity_store: STORE,
            resource_type: USER_TYPE,
            resource: Some(&user),
            attributes: &["displayName"],
            revision: Some(&user_revision),
            outcome: "updated",
        },
    );

    let case = "UpdateGroup applying an attribute";
    let updated_group = ok_as(
        &router,
        akid,
        "UpdateGroup",
        json!({
            "IdentityStoreId": STORE,
            "GroupId": group.clone(),
            "Operations": [{ "AttributePath": "description", "AttributeValue": "Audited" }],
        }),
        case,
    )
    .await;
    let group_revision = string(&updated_group, "Revision", case);
    assert_one_record(
        &capture.drain_for(akid),
        case,
        &Expect {
            operation: "UpdateGroup",
            caller: akid,
            identity_store: STORE,
            resource_type: GROUP_TYPE,
            resource: Some(&group),
            attributes: &["description"],
            revision: Some(&group_revision),
            outcome: "updated",
        },
    );

    let case = "UpdateIdentityStore writing a configuration";
    ok_as(
        &router,
        akid,
        "UpdateIdentityStore",
        json!({
            "IdentityStoreId": STORE,
            "NetworkConfiguration": a_network_configuration(),
        }),
        case,
    )
    .await;
    assert_one_record(
        &capture.drain_for(akid),
        case,
        &Expect {
            operation: "UpdateIdentityStore",
            caller: akid,
            identity_store: STORE,
            resource_type: IDENTITY_STORE_TYPE,
            resource: Some(STORE),
            attributes: &[],
            revision: None,
            outcome: "updated",
        },
    );

    let case = "UpdateIdentityStore asked for no change";
    ok_as(
        &router,
        akid,
        "UpdateIdentityStore",
        json!({ "IdentityStoreId": STORE }),
        case,
    )
    .await;
    assert_one_record(
        &capture.drain_for(akid),
        case,
        &Expect {
            operation: "UpdateIdentityStore",
            caller: akid,
            identity_store: STORE,
            resource_type: IDENTITY_STORE_TYPE,
            resource: Some(STORE),
            attributes: &[],
            revision: None,
            outcome: "unchanged",
        },
    );

    // The three deletes, each driven twice: the call that removes the resource, and the
    // idempotent repeat that finds it gone and changes nothing.
    let deletes = [
        (
            "DeleteGroupMembership",
            MEMBERSHIP_TYPE,
            membership.clone(),
            json!({ "IdentityStoreId": STORE, "MembershipId": membership.clone() }),
        ),
        (
            "DeleteUser",
            USER_TYPE,
            user.clone(),
            json!({ "IdentityStoreId": STORE, "UserId": user.clone() }),
        ),
        (
            "DeleteGroup",
            GROUP_TYPE,
            group.clone(),
            json!({ "IdentityStoreId": STORE, "GroupId": group.clone() }),
        ),
    ];
    for (operation, resource_type, resource, body) in deletes {
        for (case, outcome) in [
            (format!("{operation} removing the resource"), "deleted"),
            (
                format!("{operation} repeated on a resource already gone"),
                "unchanged",
            ),
        ] {
            ok_as(&router, akid, operation, body.clone(), &case).await;
            assert_one_record(
                &capture.drain_for(akid),
                &case,
                &Expect {
                    operation,
                    caller: akid,
                    identity_store: STORE,
                    resource_type,
                    resource: Some(&resource),
                    attributes: &[],
                    revision: None,
                    outcome,
                },
            );
        }
    }
}

/// RULE: a call that only REPORTS leaves no record — it changes nothing to attribute.
///
/// The rows are every reporting operation of this service: the three describes, the four
/// listings, the three identifier resolutions, the membership check, and the two that
/// report the identity store itself.
#[tokio::test]
async fn a_reporting_operation_leaves_no_access_record() {
    let capture = audit_capture();
    let router = emulator();
    let akid = READ_TRAIL_AKID;
    let setup = "the resources the reads report";
    let user_name = "read-trail-member";
    let display_name = "read-trail-group";

    let created_user = ok_as(
        &router,
        akid,
        "CreateUser",
        json!({ "IdentityStoreId": STORE, "UserName": user_name }),
        setup,
    )
    .await;
    let user = string(&created_user, "UserId", setup);
    let created_group = ok_as(
        &router,
        akid,
        "CreateGroup",
        json!({ "IdentityStoreId": STORE, "DisplayName": display_name }),
        setup,
    )
    .await;
    let group = string(&created_group, "GroupId", setup);
    let created_membership = ok_as(
        &router,
        akid,
        "CreateGroupMembership",
        json!({
            "IdentityStoreId": STORE,
            "GroupId": group.clone(),
            "MemberId": { "UserId": user.clone() },
        }),
        setup,
    )
    .await;
    let membership = string(&created_membership, "MembershipId", setup);
    // The creates above are writes, and each left its own record: drained, so what the
    // rows below assert is the trail of the READS alone.
    assert_eq!(
        capture.drain_for(akid).len(),
        3,
        "setup: the three creates are writes, so each left one record"
    );

    let reads = [
        (
            "DescribeUser",
            json!({ "IdentityStoreId": STORE, "UserId": user.clone() }),
        ),
        ("ListUsers", json!({ "IdentityStoreId": STORE })),
        (
            "DescribeGroup",
            json!({ "IdentityStoreId": STORE, "GroupId": group.clone() }),
        ),
        ("ListGroups", json!({ "IdentityStoreId": STORE })),
        (
            "DescribeGroupMembership",
            json!({ "IdentityStoreId": STORE, "MembershipId": membership.clone() }),
        ),
        (
            "ListGroupMemberships",
            json!({ "IdentityStoreId": STORE, "GroupId": group.clone() }),
        ),
        (
            "ListGroupMembershipsForMember",
            json!({ "IdentityStoreId": STORE, "MemberId": { "UserId": user.clone() } }),
        ),
        (
            "GetUserId",
            json!({
                "IdentityStoreId": STORE,
                "AlternateIdentifier": {
                    "UniqueAttribute": {
                        "AttributePath": "userName",
                        "AttributeValue": user_name,
                    },
                },
            }),
        ),
        (
            "GetGroupId",
            json!({
                "IdentityStoreId": STORE,
                "AlternateIdentifier": {
                    "UniqueAttribute": {
                        "AttributePath": "displayName",
                        "AttributeValue": display_name,
                    },
                },
            }),
        ),
        (
            "GetGroupMembershipId",
            json!({
                "IdentityStoreId": STORE,
                "GroupId": group.clone(),
                "MemberId": { "UserId": user.clone() },
            }),
        ),
        (
            "IsMemberInGroups",
            json!({
                "IdentityStoreId": STORE,
                "MemberId": { "UserId": user.clone() },
                "GroupIds": [group.clone()],
            }),
        ),
        (
            "DescribeIdentityStore",
            json!({ "IdentityStoreId": STORE }),
        ),
        ("ListIdentityStores", json!({})),
    ];
    for (operation, body) in reads {
        ok_as(&router, akid, operation, body, operation).await;
        assert_no_record(&capture.drain_for(akid), operation);
    }
}

/// RULE: an ATTEMPTED change is attributed like any other — a call the handler refused
/// leaves one record naming the refusal, whatever refused it and whichever operation it
/// was.
///
/// The rows span the nine write paths refused on the identity store they addressed, plus
/// two refused on the resource itself: a stale revision precondition and a uniqueness
/// claim another resource already holds.
#[tokio::test]
async fn a_refused_state_change_leaves_a_record_too() {
    let capture = audit_capture();
    let router = emulator();
    let akid = REFUSAL_AKID;
    let setup = "the resources a refused call names";

    let created_user = ok_as(
        &router,
        akid,
        "CreateUser",
        json!({ "IdentityStoreId": STORE, "UserName": "refusal-trail-member" }),
        setup,
    )
    .await;
    let user = string(&created_user, "UserId", setup);
    let created_group = ok_as(
        &router,
        akid,
        "CreateGroup",
        json!({ "IdentityStoreId": STORE, "DisplayName": "refusal-trail-group" }),
        setup,
    )
    .await;
    let group = string(&created_group, "GroupId", setup);
    let created_membership = ok_as(
        &router,
        akid,
        "CreateGroupMembership",
        json!({
            "IdentityStoreId": STORE,
            "GroupId": group.clone(),
            "MemberId": { "UserId": user.clone() },
        }),
        setup,
    )
    .await;
    let membership = string(&created_membership, "MembershipId", setup);
    let _ = capture.drain_for(akid);

    // Every write, addressed to an identity store this account does not have: the
    // resources it names exist, so the refusal is the store's.
    let missing_store_rows: Vec<(&str, &str, Option<String>, Value)> = vec![
        (
            "CreateUser",
            USER_TYPE,
            None,
            json!({ "IdentityStoreId": MISSING_STORE, "UserName": "refused-member" }),
        ),
        (
            "CreateGroup",
            GROUP_TYPE,
            None,
            json!({ "IdentityStoreId": MISSING_STORE, "DisplayName": "refused-group" }),
        ),
        (
            "CreateGroupMembership",
            MEMBERSHIP_TYPE,
            None,
            json!({
                "IdentityStoreId": MISSING_STORE,
                "GroupId": group.clone(),
                "MemberId": { "UserId": user.clone() },
            }),
        ),
        (
            "UpdateUser",
            USER_TYPE,
            Some(user.clone()),
            json!({
                "IdentityStoreId": MISSING_STORE,
                "UserId": user.clone(),
                "Operations": [{ "AttributePath": "title", "AttributeValue": "Refused" }],
            }),
        ),
        (
            "UpdateGroup",
            GROUP_TYPE,
            Some(group.clone()),
            json!({
                "IdentityStoreId": MISSING_STORE,
                "GroupId": group.clone(),
                "Operations": [{ "AttributePath": "description", "AttributeValue": "Refused" }],
            }),
        ),
        (
            "UpdateIdentityStore",
            IDENTITY_STORE_TYPE,
            None,
            json!({
                "IdentityStoreId": MISSING_STORE,
                "NetworkConfiguration": a_network_configuration(),
            }),
        ),
        (
            "DeleteUser",
            USER_TYPE,
            Some(user.clone()),
            json!({ "IdentityStoreId": MISSING_STORE, "UserId": user.clone() }),
        ),
        (
            "DeleteGroup",
            GROUP_TYPE,
            Some(group.clone()),
            json!({ "IdentityStoreId": MISSING_STORE, "GroupId": group.clone() }),
        ),
        (
            "DeleteGroupMembership",
            MEMBERSHIP_TYPE,
            Some(membership.clone()),
            json!({ "IdentityStoreId": MISSING_STORE, "MembershipId": membership.clone() }),
        ),
    ];
    for (operation, resource_type, resource, body) in missing_store_rows {
        let case = format!("{operation} addressed to a store this account does not have");
        refused_as(
            &router,
            akid,
            operation,
            body,
            NOT_FOUND,
            "ResourceNotFoundException",
            &case,
        )
        .await;
        assert_one_record(
            &capture.drain_for(akid),
            &case,
            &Expect {
                operation,
                caller: akid,
                identity_store: MISSING_STORE,
                resource_type,
                resource: resource.as_deref(),
                attributes: match operation {
                    "UpdateUser" => &["title"],
                    "UpdateGroup" => &["description"],
                    _ => &[],
                },
                revision: None,
                outcome: "refused",
            },
        );
    }

    // A refusal that is the RESOURCE's rather than the store's: a precondition naming a
    // revision the user is not at.
    let case = "UpdateUser refused on a stale revision";
    refused_as(
        &router,
        akid,
        "UpdateUser",
        json!({
            "IdentityStoreId": STORE,
            "UserId": user.clone(),
            "Revision": "9999",
            "Operations": [{ "AttributePath": "title", "AttributeValue": "Refused" }],
        }),
        409,
        "ConflictException",
        case,
    )
    .await;
    assert_one_record(
        &capture.drain_for(akid),
        case,
        &Expect {
            operation: "UpdateUser",
            caller: akid,
            identity_store: STORE,
            resource_type: USER_TYPE,
            resource: Some(&user),
            attributes: &["title"],
            revision: None,
            outcome: "refused",
        },
    );

    // And a create refused on a uniqueness claim the store already holds.
    let case = "CreateGroup refused on a display name another group holds";
    refused_as(
        &router,
        akid,
        "CreateGroup",
        json!({ "IdentityStoreId": STORE, "DisplayName": "refusal-trail-group" }),
        409,
        "ConflictException",
        case,
    )
    .await;
    assert_one_record(
        &capture.drain_for(akid),
        case,
        &Expect {
            operation: "CreateGroup",
            caller: akid,
            identity_store: STORE,
            resource_type: GROUP_TYPE,
            resource: None,
            attributes: &[],
            revision: None,
            outcome: "refused",
        },
    );
}

/// RULE: the record names the CALLER the request presented and the identity store the
/// request ADDRESSED — not a fixed value, and not another call's.
///
/// The rows are two callers whose key ids differ in text, length and case, each
/// addressing the same store both ways the modelled `IdentityStoreId` admits: the bare id
/// and the store's ARN.
#[tokio::test]
async fn the_record_names_the_caller_and_the_store_the_request_addressed() {
    let capture = audit_capture();
    let router = emulator();

    for (caller_case, akid) in [
        ("the first caller", FIRST_CALLER_AKID),
        ("a lower-case key id", SECOND_CALLER_AKID),
    ] {
        for (form_case, addressed) in [
            ("the bare identity store id", STORE.to_string()),
            ("the identity store's ARN", store_arn(STORE)),
        ] {
            let case = format!("{caller_case} addressing {form_case}");
            let created = ok_as(
                &router,
                akid,
                "CreateUser",
                json!({
                    "IdentityStoreId": addressed.clone(),
                    "UserName": format!("caller-trail-{akid}-{}", form_case.len()),
                }),
                &case,
            )
            .await;
            let user = string(&created, "UserId", &case);
            let revision = string(&created, "Revision", &case);
            assert_one_record(
                &capture.drain_for(akid),
                &case,
                &Expect {
                    operation: "CreateUser",
                    caller: akid,
                    identity_store: &addressed,
                    resource_type: USER_TYPE,
                    resource: Some(&user),
                    attributes: &[],
                    revision: Some(&revision),
                    outcome: "created",
                },
            );
        }
    }
}

/// RULE: an update's record carries the attribute paths the call asked for — their names
/// in request order and without repeats, never the values written, because a user's and a
/// group's attributes are `@sensitive`.
///
/// The rows differ along what that generalises over: how many paths one call names, their
/// order, a path named twice in two spellings (SCIM attribute names are case-insensitive,
/// RFC 7643 § 2.1, so the two name one attribute), a dotted sub-attribute path, and the
/// other resource an update applies to.
#[tokio::test]
async fn an_update_records_the_attribute_paths_it_was_asked_for() {
    let capture = audit_capture();
    let router = emulator();
    let akid = ATTRIBUTE_AKID;
    let setup = "the resources the updates apply to";

    let created_user = ok_as(
        &router,
        akid,
        "CreateUser",
        json!({ "IdentityStoreId": STORE, "UserName": "attribute-trail-member" }),
        setup,
    )
    .await;
    let user = string(&created_user, "UserId", setup);
    let created_group = ok_as(
        &router,
        akid,
        "CreateGroup",
        json!({ "IdentityStoreId": STORE, "DisplayName": "attribute-trail-group" }),
        setup,
    )
    .await;
    let group = string(&created_group, "GroupId", setup);
    let _ = capture.drain_for(akid);

    let rows: &[AttributeRow<'static>] = &[
        AttributeRow {
            case: "one path",
            operations: &[("title", "Auditor")],
            expected: &["title"],
        },
        AttributeRow {
            case: "two paths, recorded in request order",
            operations: &[("nickName", "Nick"), ("locale", "en-GB")],
            expected: &["nickName", "locale"],
        },
        AttributeRow {
            case: "the same two paths, the other way round",
            operations: &[("locale", "en-US"), ("nickName", "Nicky")],
            expected: &["locale", "nickName"],
        },
        AttributeRow {
            case: "one path named twice in two spellings",
            operations: &[("Title", "First"), ("title", "Second")],
            expected: &["Title"],
        },
        AttributeRow {
            case: "a dotted sub-attribute path",
            operations: &[("name.givenName", "Ada")],
            expected: &["name.givenName"],
        },
    ];
    for row in rows {
        let case = row.case;
        let body = json!({
            "IdentityStoreId": STORE,
            "UserId": user.clone(),
            "Operations": row
                .operations
                .iter()
                .map(|(path, value)| json!({ "AttributePath": path, "AttributeValue": value }))
                .collect::<Vec<Value>>(),
        });
        let updated = ok_as(&router, akid, "UpdateUser", body, case).await;
        let revision = string(&updated, "Revision", case);
        assert_one_record(
            &capture.drain_for(akid),
            case,
            &Expect {
                operation: "UpdateUser",
                caller: akid,
                identity_store: STORE,
                resource_type: USER_TYPE,
                resource: Some(&user),
                attributes: row.expected,
                revision: Some(&revision),
                outcome: "updated",
            },
        );
    }

    // The same rule on the other resource an update applies to.
    let case = "a group's two paths";
    let updated = ok_as(
        &router,
        akid,
        "UpdateGroup",
        json!({
            "IdentityStoreId": STORE,
            "GroupId": group.clone(),
            "Operations": [
                { "AttributePath": "description", "AttributeValue": "Audited" },
                { "AttributePath": "displayName", "AttributeValue": "attribute-trail-renamed" },
            ],
        }),
        case,
    )
    .await;
    let revision = string(&updated, "Revision", case);
    assert_one_record(
        &capture.drain_for(akid),
        case,
        &Expect {
            operation: "UpdateGroup",
            caller: akid,
            identity_store: STORE,
            resource_type: GROUP_TYPE,
            resource: Some(&group),
            attributes: &["description", "displayName"],
            revision: Some(&revision),
            outcome: "updated",
        },
    );
}
