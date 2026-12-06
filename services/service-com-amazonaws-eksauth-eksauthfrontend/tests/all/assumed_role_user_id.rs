// SPDX-License-Identifier: CC0-1.0

//! THE ASSUMED-ROLE USER ID of a vended pod identity session: the role's own id, a colon
//! and the role session name, which is "a unique identifier that contains the role ID, a
//! colon (:), and the role session name" (`AssumeRoleForPodIdentityResponse$assumedRoleUser`
//! → `AssumedRoleUser$assumeRoleId`).
//!
//! That one value is read in two places, and this suite drives both through the one
//! operation that vends a session:
//!
//! * it is what the exchange REPORTS in `assumedRoleUser.assumeRoleId`;
//! * it is what `aws:userid` holds while the TARGET role of an association that chains
//!   into one decides whether the association's role may assume it — the same condition
//!   key a request signed with such a session is judged by.
//!
//! So the rows below pin the composition from both sides: a trust policy that narrows its
//! grant to one `aws:userid` admits the chain exactly when the value it names is the id of
//! the ASSOCIATION's role followed by the session name, and the id reported for the
//! session that chain vends is the id of the role at the END of the chain followed by that
//! same session name. Every role id compared against comes from IAM's own `CreateRole`
//! response, or from the id this service minted for a role IAM holds no record of — never
//! from a constant.

use std::sync::Arc;

use service_com_amazonaws_eksauth_eksauthfrontend::state::{
    service_state, ProgrammedAssociation, ServiceAccountTokenRequest, DEFAULT_REGION,
};

use crate::assume_role_for_pod_identity::Harness;
use crate::assumed_role_user_is_the_session_identity::assumed_role_user_arn_of;
use crate::identity_authorization::{credential_scope, form_encode, ACCOUNT_KEY};

/// The cluster these rows run in, registered by programming its associations — its own,
/// so the shared harness's seeded clusters are left exactly as they were.
const CLUSTER: &str = "assumed-role-user-id-cluster";
/// The Kubernetes namespace every row's service account lives in.
const NAMESPACE: &str = "default";

/// The role every chaining row's association binds its service account to — the role the
/// chain assumes FROM, and so the role whose id `aws:userid` carries.
const ASSOCIATION_ROLE: &str = "userid-association-role";
/// A role held by the account that no chain here assumes from: the id one row's target
/// role narrows to instead, so a row admitted on just any role's id would be caught.
const UNRELATED_ROLE: &str = "userid-unrelated-role";

/// The service account whose association chains nowhere: the direct half of the rule,
/// where the session vended is one of the association's OWN role.
const DIRECT_SERVICE_ACCOUNT: &str = "userid-direct-sa";

/// What one exchange answered.
#[derive(Debug)]
struct Reply {
    status: u16,
    /// `x-amzn-errortype`, which is how restJson1 resolves an error shape.
    errortype: Option<String>,
    body: serde_json::Value,
    raw: String,
}

impl Reply {
    /// `<status> <shape>`, for comparing a refusal in one assertion.
    fn verdict(&self) -> String {
        let shape = self.errortype.as_deref().unwrap_or("<no errortype header>");
        format!("{} {}", self.status, shape.split(':').next().unwrap_or(shape))
    }

    /// `assumedRoleUser.assumeRoleId`, as the response reports it.
    fn assume_role_id(&self) -> &str {
        self.body["assumedRoleUser"]["assumeRoleId"]
            .as_str()
            .unwrap_or_default()
    }

    /// `assumedRoleUser.arn`, as the response reports it: the `sts` assumed-role identity
    /// of the session the exchange minted.
    fn assumed_role_user_arn(&self) -> &str {
        self.body["assumedRoleUser"]["arn"].as_str().unwrap_or_default()
    }
}

/// Exchange a token `CLUSTER` issues for `service_account` in [`NAMESPACE`], projected
/// into that service account's own pod.
async fn exchange(harness: &Harness, service_account: &str) -> Reply {
    let token = harness.token_request(
        CLUSTER,
        ServiceAccountTokenRequest::for_pod(
            NAMESPACE,
            service_account,
            &pod_name(service_account),
        ),
    );
    let (status, errortype, raw) = harness
        .send(CLUSTER, serde_json::json!({ "token": token }))
        .await;
    Reply {
        status,
        errortype,
        body: serde_json::from_str(&raw).unwrap_or(serde_json::Value::Null),
        raw,
    }
}

/// The pod `service_account`'s token is projected into, which the session name carries.
fn pod_name(service_account: &str) -> String {
    format!("{service_account}-pod")
}

/// The text of the first `<name>…</name>` element of an awsQuery response. `pub(crate)` for
/// the same reason as [`iam_call`].
pub(crate) fn xml_text(body: &str, name: &str) -> Option<String> {
    let open = format!("<{name}>");
    let close = format!("</{name}>");
    let start = body.find(&open)? + open.len();
    let end = body[start..].find(&close)? + start;
    Some(body[start..end].to_string())
}

/// Call IAM's own awsQuery endpoint over the same engine, and answer the response body —
/// so every role, and every trust policy a chain is decided by, is the one IAM wrote.
///
/// `pub(crate)` because a sibling suite makes its IAM fixtures through IAM's own operations
/// too — every module of `tests/all` is one test binary, so the request shape is shared
/// rather than copied.
pub(crate) async fn iam_call(
    harness: &Harness,
    action: &str,
    parameters: &[(&str, &str)],
) -> String {
    let mut body = format!("Action={action}&Version=2010-05-08");
    for (name, value) in parameters {
        body.push('&');
        body.push_str(name);
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("https://iam.amazonaws.com/")
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", credential_scope(ACCOUNT_KEY, "iam"))
        .body(bytes::Bytes::from(body))
        .expect("a well-formed awsQuery request");
    let response = harness.router.dispatch(request).await;
    let status = response.status().as_u16();
    let text = String::from_utf8_lossy(response.body()).to_string();
    assert_eq!(
        status, 200,
        "setup: IAM {action} must succeed, got {status} {text}"
    );
    text
}

/// Create the role `name` with `trust` as its trust policy, and answer the role id IAM
/// minted for it.
///
/// `pub(crate)` for the same reason as [`iam_call`]: a sibling suite needs roles IAM really
/// holds, and the ids IAM minted for them, too.
pub(crate) async fn create_role(harness: &Harness, name: &str, trust: &str) -> String {
    let body = iam_call(
        harness,
        "CreateRole",
        &[("RoleName", name), ("AssumeRolePolicyDocument", trust)],
    )
    .await;
    xml_text(&body, "RoleId")
        .unwrap_or_else(|| panic!("setup: CreateRole {name:?} reports a role id, got {body}"))
}

/// Replace the trust policy IAM holds for `name` — how a row's target role is narrowed to
/// a user id once every id that user id could name exists.
async fn set_trust_policy(harness: &Harness, name: &str, trust: &str) {
    iam_call(
        harness,
        "UpdateAssumeRolePolicy",
        &[("RoleName", name), ("PolicyDocument", trust)],
    )
    .await;
}

/// The ARN of the role `name` in the account this emulator keeps IAM records for.
/// `pub(crate)` for the same reason as [`iam_call`].
pub(crate) fn role_arn(name: &str) -> String {
    format!("arn:aws:iam::{}:role/{name}", engine::emulator_account_id())
}

/// A trust policy admitting `sts:AssumeRole` to `principal`, with no condition at all.
/// `pub(crate)` for the same reason as [`iam_call`].
pub(crate) fn open_trust_policy(principal: &str) -> String {
    serde_json::json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "AWS": principal },
            "Action": "sts:AssumeRole",
        }],
    })
    .to_string()
}

/// The same policy, narrowed by one `Condition` clause over `aws:userid` — the condition
/// key an assumed-role session answers with its own user id.
fn trust_policy_on_user_id(principal: &str, operator: &str, value: &str) -> String {
    serde_json::json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "AWS": principal },
            "Action": "sts:AssumeRole",
            "Condition": { operator: { "aws:userid": value } },
        }],
    })
    .to_string()
}

/// Which user id a row's target role narrows its trust to. The ids are only known once
/// IAM has minted them, so a row names the role whose id it wants rather than the value.
#[derive(Debug, Clone, Copy)]
enum UserIdClause {
    /// `<association role id>:*` — the assuming role's own id, then any session of it.
    AssociationRoleAnySession,
    /// `<association role id>:eks-*` — and the session name EKS Pod Identity composes,
    /// which begins `eks-`.
    AssociationRoleEksSession,
    /// `*:*` — any session of any role, so the clause decides only that the key holds two
    /// colon-separated halves at all.
    AnyRoleAnySession,
    /// `<association role id>` alone, with no session half: the id is not the user id.
    AssociationRoleAlone,
    /// `*:<association role id>` — the two halves the other way round.
    HalvesSwapped,
    /// `<another held role's id>:*` — a role this chain does not assume from.
    UnrelatedRoleAnySession,
    /// `<the target role's OWN id>:*` — the role being assumed INTO, which is not the
    /// identity the assume is made under.
    TargetRoleAnySession,
}

impl UserIdClause {
    /// The condition value, from the ids IAM minted.
    fn value(self, association_role_id: &str, unrelated_role_id: &str, target_role_id: &str) -> String {
        match self {
            Self::AssociationRoleAnySession => format!("{association_role_id}:*"),
            Self::AssociationRoleEksSession => format!("{association_role_id}:eks-*"),
            Self::AnyRoleAnySession => "*:*".to_string(),
            Self::AssociationRoleAlone => association_role_id.to_string(),
            Self::HalvesSwapped => format!("*:{association_role_id}"),
            Self::UnrelatedRoleAnySession => format!("{unrelated_role_id}:*"),
            Self::TargetRoleAnySession => format!("{target_role_id}:*"),
        }
    }
}

/// One chaining row: the target role, the `aws:userid` clause its trust policy carries,
/// and whether that clause admits the chain.
#[derive(Debug, Clone, Copy)]
struct ChainRow {
    case: &'static str,
    /// The target role's name, one per row so each row carries its own trust policy.
    target_role: &'static str,
    /// The service account whose association chains into it, one per row so no row is
    /// answered from a neighbour's association.
    service_account: &'static str,
    /// The IAM condition operator the clause is written with.
    operator: &'static str,
    clause: UserIdClause,
    /// Whether the chain is admitted, and so a session of the target role vended.
    served: bool,
}

/// The rows span what the value generalises over: which half of it the clause tests, the
/// role whose id the first half must be, whether the session half is there at all, and
/// the order of the two halves.
const CHAIN_ROWS: &[ChainRow] = &[
    ChainRow {
        case: "the assuming role's id, then any session of it",
        target_role: "userid-target-any-session",
        service_account: "userid-any-session-sa",
        operator: "StringLike",
        clause: UserIdClause::AssociationRoleAnySession,
        served: true,
    },
    ChainRow {
        case: "the assuming role's id, then a pod identity session name",
        target_role: "userid-target-eks-session",
        service_account: "userid-eks-session-sa",
        operator: "StringLike",
        clause: UserIdClause::AssociationRoleEksSession,
        served: true,
    },
    ChainRow {
        case: "any session of any role",
        target_role: "userid-target-any-role",
        service_account: "userid-any-role-sa",
        operator: "StringLike",
        clause: UserIdClause::AnyRoleAnySession,
        served: true,
    },
    ChainRow {
        case: "the assuming role's id alone, with no session half",
        target_role: "userid-target-role-id-alone",
        service_account: "userid-role-id-alone-sa",
        operator: "StringEquals",
        clause: UserIdClause::AssociationRoleAlone,
        served: false,
    },
    ChainRow {
        case: "the two halves the other way round",
        target_role: "userid-target-swapped",
        service_account: "userid-swapped-sa",
        operator: "StringLike",
        clause: UserIdClause::HalvesSwapped,
        served: false,
    },
    ChainRow {
        case: "another held role's id",
        target_role: "userid-target-unrelated",
        service_account: "userid-unrelated-sa",
        operator: "StringLike",
        clause: UserIdClause::UnrelatedRoleAnySession,
        served: false,
    },
    ChainRow {
        case: "the target role's own id",
        target_role: "userid-target-own-id",
        service_account: "userid-own-id-sa",
        operator: "StringLike",
        clause: UserIdClause::TargetRoleAnySession,
        served: false,
    },
];

/// The modelled verdict of a chain the target role's trust policy withholds
/// (`AccessDeniedException` `@httpError(400)`).
const ACCESS_DENIED_VERDICT: &str = "400 AccessDeniedException";

/// The role session name an assumed-role user id names: everything after its colon.
/// `pub(crate)` for the same reason as [`iam_call`]: the suite that reads the assumed-role
/// user's ARN needs the session name the same id carries.
pub(crate) fn session_name_of(assume_role_id: &str) -> &str {
    assume_role_id
        .split_once(':')
        .map_or("", |(_role_id, session_name)| session_name)
}

/// One association as the control plane published it, for `program` below.
fn programmed(
    index: usize,
    service_account: &str,
    role_arn: &str,
    target_role_arn: Option<String>,
) -> ProgrammedAssociation {
    let account = engine::emulator_account_id();
    let association_id = format!("a-userid{index:04}");
    ProgrammedAssociation {
        association_arn: format!(
            "arn:aws:eks:{DEFAULT_REGION}:{account}:podidentityassociation/{CLUSTER}/{association_id}"
        ),
        association_id,
        namespace: NAMESPACE.to_string(),
        service_account: service_account.to_string(),
        role_arn: role_arn.to_string(),
        policy: None,
        target_role_arn,
        external_id: None,
        disable_session_tags: None,
        workload_identity_provider_arn: None,
    }
}

/// Program `associations` onto [`CLUSTER`], registering it, and insist every one of them
/// was recorded.
fn program(harness: &Harness, associations: &[ProgrammedAssociation]) {
    let state = service_state(&*harness.engine).expect("the in-memory engine carries this state");
    let count = state
        .lock()
        .program_pod_identity_associations(CLUSTER, DEFAULT_REGION, associations);
    assert_eq!(
        count,
        associations.len(),
        "setup: every association must be programmed, got {count}"
    );
}

/// A harness with IAM registered beside this service on the same engine — where the trust
/// policy a chain is decided by lives. `pub(crate)` for the same reason as [`iam_call`].
pub(crate) fn harness_with_iam() -> Harness {
    let mut harness = Harness::seeded();
    harness.router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(Arc::clone(
            &harness.engine,
        )),
    );
    harness
}

/// THE RULE, from both sides at once: the assumed-role user id of a session is the role's
/// id, a colon and the session name — and that one value is both what `aws:userid` holds
/// while a target role's trust policy judges the chain, and what the exchange reports as
/// `assumedRoleUser.assumeRoleId` for the session it vends.
#[tokio::test]
async fn one_assumed_role_user_id_answers_the_trust_policy_and_the_response() {
    let harness = harness_with_iam();
    let account = engine::emulator_account_id();
    let root = format!("arn:aws:iam::{account}:root");

    // The two roles whose ids a clause may name beside the target's own.
    let association_role_id = create_role(&harness, ASSOCIATION_ROLE, &open_trust_policy(&root)).await;
    let unrelated_role_id = create_role(&harness, UNRELATED_ROLE, &open_trust_policy(&root)).await;
    let association_role_arn = role_arn(ASSOCIATION_ROLE);

    // Every target role, created open and then narrowed to its row's clause — which can
    // only be written once IAM has minted the id that clause names.
    let mut target_role_ids = Vec::new();
    for row in CHAIN_ROWS {
        target_role_ids
            .push(create_role(&harness, row.target_role, &open_trust_policy(&root)).await);
    }
    for (row, target_role_id) in CHAIN_ROWS.iter().zip(&target_role_ids) {
        let value = row
            .clause
            .value(&association_role_id, &unrelated_role_id, target_role_id);
        set_trust_policy(
            &harness,
            row.target_role,
            &trust_policy_on_user_id(&association_role_arn, row.operator, &value),
        )
        .await;
    }

    // What the EKS control plane holds for the cluster: one chaining association per row,
    // plus the chainless one the direct half of the rule is read from.
    let mut associations = vec![programmed(
        0,
        DIRECT_SERVICE_ACCOUNT,
        &association_role_arn,
        None,
    )];
    for (index, row) in CHAIN_ROWS.iter().enumerate() {
        associations.push(programmed(
            index + 1,
            row.service_account,
            &association_role_arn,
            Some(role_arn(row.target_role)),
        ));
    }
    program(&harness, &associations);

    // The direct half: a session of the association's OWN role reports that role's id and
    // the session name, and the session's ARN names the same session.
    let direct = exchange(&harness, DIRECT_SERVICE_ACCOUNT).await;
    assert_eq!(
        direct.status, 200,
        "case {DIRECT_SERVICE_ACCOUNT:?}: expected the exchange to be served, got {:?}",
        direct.raw
    );
    let direct_session = session_name_of(direct.assume_role_id()).to_string();
    assert_eq!(
        direct.assume_role_id(),
        format!("{association_role_id}:{direct_session}"),
        "case {DIRECT_SERVICE_ACCOUNT:?}: expected the role id, a colon and the session \
         name, got {:?}",
        direct.assume_role_id()
    );
    let prefix = format!("eks-{CLUSTER}-{}-", pod_name(DIRECT_SERVICE_ACCOUNT));
    assert!(
        direct_session.starts_with(&prefix),
        "case {DIRECT_SERVICE_ACCOUNT:?}: expected the session name {prefix}<uuid>, got \
         {direct_session:?}"
    );

    // The chained half: the clause decides on the very same value, and the session vended
    // for an admitted chain reports the id of the role at the END of the chain.
    for (row, target_role_id) in CHAIN_ROWS.iter().zip(&target_role_ids) {
        let reply = exchange(&harness, row.service_account).await;
        if !row.served {
            assert_eq!(
                reply.verdict(),
                ACCESS_DENIED_VERDICT,
                "case {:?}: expected the chain to be refused, got {reply:?}",
                row.case
            );
            continue;
        }
        assert_eq!(
            reply.status, 200,
            "case {:?}: expected the chain to be admitted, got {:?}",
            row.case, reply.raw
        );
        let session = session_name_of(reply.assume_role_id()).to_string();
        assert_eq!(
            reply.assume_role_id(),
            format!("{target_role_id}:{session}"),
            "case {:?}: expected the target role's id, a colon and the session name, got \
             {:?}",
            row.case,
            reply.assume_role_id()
        );
        assert_eq!(
            reply.assumed_role_user_arn(),
            assumed_role_user_arn_of(&role_arn(row.target_role), &session),
            "case {:?}: expected the assumed-role ARN of this session of the target role, \
             got {:?}",
            row.case,
            reply.assumed_role_user_arn()
        );
        assert_ne!(
            reply.assume_role_id(),
            format!("{association_role_id}:{session}"),
            "case {:?}: the session vended is one of the TARGET role, so the id reported \
             is not the assuming role's",
            row.case
        );
    }
}

/// One direct row: the role the association binds, and where its id comes from.
#[derive(Debug, Clone, Copy)]
struct DirectRow {
    case: &'static str,
    service_account: &'static str,
    /// The partition the role's ARN names, which the session's own ARN is spelled in.
    partition: &'static str,
    /// The path the role sits under, `""` for a role at the root of the account.
    path: &'static str,
    role_name: &'static str,
    /// Whether IAM holds a record of the role: the id is IAM's own then, and the one this
    /// service minted for the role otherwise.
    held_by_iam: bool,
}

/// The rows span what the FIRST half of the user id is read from: a role IAM holds, a role
/// no IAM record exists for, a role under a path (IAM addresses it by its name, so the
/// path is no part of the session) and a role of another partition.
const DIRECT_ROWS: &[DirectRow] = &[
    DirectRow {
        case: "a role IAM holds a record of",
        service_account: "direct-held-sa",
        partition: "aws",
        path: "",
        role_name: "userid-direct-held-role",
        held_by_iam: true,
    },
    DirectRow {
        case: "a role IAM holds no record of",
        service_account: "direct-unheld-sa",
        partition: "aws",
        path: "",
        role_name: "userid-direct-unheld-role",
        held_by_iam: false,
    },
    DirectRow {
        case: "a role under a path",
        service_account: "direct-path-sa",
        partition: "aws",
        path: "team/",
        role_name: "userid-direct-path-role",
        held_by_iam: false,
    },
    DirectRow {
        case: "a role of another partition",
        service_account: "direct-gov-sa",
        partition: "aws-us-gov",
        path: "",
        role_name: "userid-direct-gov-role",
        held_by_iam: false,
    },
];

/// THE RULE on the direct path, over every source the role's id can come from: the
/// reported user id is that id, a colon and the session name — the same composition the
/// chain is judged by.
#[tokio::test]
async fn the_reported_user_id_is_the_roles_own_id_and_the_session_name() {
    let harness = harness_with_iam();
    let account = engine::emulator_account_id();
    let root = format!("arn:aws:iam::{account}:root");

    let associations: Vec<ProgrammedAssociation> = DIRECT_ROWS
        .iter()
        .enumerate()
        .map(|(index, row)| {
            let arn = format!(
                "arn:{}:iam::{account}:role/{}{}",
                row.partition, row.path, row.role_name
            );
            programmed(index, row.service_account, &arn, None)
        })
        .collect();
    program(&harness, &associations);

    for (row, association) in DIRECT_ROWS.iter().zip(&associations) {
        // The id to compare against, from a source that is not this operation: IAM's own
        // record of the role where it holds one, and the id this service minted for the
        // role otherwise.
        let expected_id = if row.held_by_iam {
            create_role(&harness, row.role_name, &open_trust_policy(&root)).await
        } else {
            let state =
                service_state(&*harness.engine).expect("the in-memory engine carries this state");
            let guard = state.lock();
            guard
                .role_ids
                .get(&association.role_arn)
                .cloned()
                .unwrap_or_else(|| {
                    panic!(
                        "case {:?}: the service records an id for every role it associates",
                        row.case
                    )
                })
        };

        let reply = exchange(&harness, row.service_account).await;
        assert_eq!(
            reply.status, 200,
            "case {:?}: expected the exchange to be served, got {:?}",
            row.case, reply.raw
        );
        let session = session_name_of(reply.assume_role_id()).to_string();
        assert_eq!(
            reply.assume_role_id(),
            format!("{expected_id}:{session}"),
            "case {:?}: expected the role's own id, a colon and the session name, got {:?}",
            row.case,
            reply.assume_role_id()
        );
        assert_eq!(
            reply.assumed_role_user_arn(),
            assumed_role_user_arn_of(&association.role_arn, &session),
            "case {:?}: expected the assumed-role ARN of this session of the role the \
             association names, got {:?}",
            row.case,
            reply.assumed_role_user_arn()
        );
    }
}
