// SPDX-License-Identifier: CC0-1.0

//! WHAT a role credential this service vends IS: a session of the IAM role the resource the
//! call names carries.
//!
//! A queue is created with "the IAM role ARN that workers will use while running jobs for
//! this queue" (`smithy_query(query="shape", shape="CreateQueueRequest")`, member
//! `roleArn`), and a fleet with "the IAM role ARN for the role that the fleet's workers will
//! use" (`smithy_query(query="shape", shape="CreateFleetRequest")`, member `roleArn`), so a
//! credential this service vends for one of them is a session of THAT role: what the holder
//! may then do is what the role's own policies allow — "the temporary security
//! credentials … have the permissions of the role" (`sts:AssumeRole`).
//!
//! The session is recorded through the token service's own role-session mint
//! ([`sts_store::mint_role_session`]), because the service that MINTS a session is not the
//! service that serves the calls made with it: a later request signed with the credential is
//! resolved as a session of the queue's role wherever it lands, and
//! `sts:GetCallerIdentity` under it answers the assumed-role ARN of that role. Minting a bare
//! credential instead would hand out one that speaks for nobody, which every service serves
//! as the ambient account identity — the opposite of a role-scoped credential.
//!
//! Neither the access key id nor either secret is chosen here: all three come from the
//! emulator's credential store, which is the only thing that creates credential material,
//! and the sessions a repeated call records are bounded by the registry that holds them (the
//! mint makes room in it before any credential material is created).
//!
//! An operation that documents a NARROWER credential than the queue role itself vends one
//! through the same mint, passing the session policy that narrows it
//! ([`vend_scoped_role_session`]): a session policy is the one mechanism AWS caps a vended
//! session's permissions with, and it is recorded on the session the token service holds, so
//! the service that later serves a call made with the credential reads the cap off the
//! session rather than from anything this service tells it.
//!
//! LOCK ORDER: this reaches the token service's and IAM's stores, so it is called with THIS
//! service's own store guard given up.

use std::time::SystemTime;

use ::emulator_server::CredentialStore;
use ::service_com_amazonaws_sts_awssecuritytokenservicev20110615::state as sts_store;

/// How long a role session this service vends lasts.
///
/// AWS documents no duration for the credentials these operations return, so this is the
/// emulator's chosen span: the default session duration STS documents for a role session
/// ("by default, the value is set to 3600 seconds", `AssumeRoleRequest$DurationSeconds`),
/// which is what a caller that asks for no duration gets. Nothing sleeps for it — the
/// instant is recorded on the session and reported as the credential's `expiration`.
pub const QUEUE_ROLE_SESSION_SECONDS: i32 = 3600;

/// The policy language version every document this module writes declares, which is the
/// current one IAM publishes ("2012-10-17 … the current version of the policy language",
/// IAM User Guide, *IAM JSON policy elements: Version*).
const POLICY_VERSION: &str = "2012-10-17";

/// The action patterns a READ-ONLY scope admits: the verbs an AWS action name begins with
/// when it only reads.
///
/// IAM publishes no cross-service "read-only" wildcard, so a cap that has to hold for every
/// service the queue role can reach is written over the action NAME — the verb an AWS API
/// name starts with, which is what IAM's own read and list access levels are read off. A
/// pattern matches the whole `service:Action` spelling
/// ([`::service_common::iam_authorization`] decides a statement's `Action` element that way),
/// so `*:Get*` admits `logs:GetLogEvents` and nothing admits `logs:PutLogEvents`.
const READ_ONLY_ACTION_PATTERNS: &[&str] = &[
    "*:Get*",
    "*:List*",
    "*:Describe*",
    "*:BatchGet*",
    "*:Head*",
    "*:Lookup*",
    "*:Search*",
    "*:Select*",
    "*:Query*",
    "*:Filter*",
    "*:View*",
];

/// The session policy a read-only vend caps its session with: an `Allow` of the read verbs
/// alone, on every resource.
///
/// A session policy GRANTS nothing — "the resulting session's permissions are the
/// intersection of the role's identity-based policies and the session policies"
/// (`AssumeRoleRequest$Policy`, the token service's model) — so this document leaves the
/// queue role's own reads untouched and caps everything else away, which is what makes the
/// credential read-only rather than the role itself.
fn read_only_scope_document() -> String {
    ::serde_json::json!({
        "Version": POLICY_VERSION,
        "Statement": [{
            "Effect": "Allow",
            "Action": READ_ONLY_ACTION_PATTERNS,
            "Resource": "*",
        }],
    })
    .to_string()
}

/// The scope a read-only vend records on its session: [`read_only_scope_document`] as the
/// one inline session policy the mint passed.
pub fn read_only_session_policies() -> sts_store::SessionPolicies {
    sts_store::SessionPolicies {
        inline: Some(read_only_scope_document()),
        managed_arns: Vec::new(),
        // The credential stands for the queue's role and keeps that role's permissions, which
        // the inline document above narrows: an empty scope would withhold nothing rather
        // than grant nothing, which is what this flag tells apart
        // ([`sts_store::SessionPolicies::none_means_no_permissions`]).
        none_means_no_permissions: false,
        ..sts_store::SessionPolicies::default()
    }
}

/// Vend a session of `role_arn` named `session_name`, as the credentials a response carries.
///
/// `None` when no session of that role can be recorded at all — a value that names no IAM
/// role, an engine carrying no token-service store, or a bounded session registry with no
/// room left. The caller then vends NOTHING and refuses the request: a credential this
/// emulator cannot scope to the role is a credential that would act as the whole account.
pub fn vend_role_session<Eng: Send + Sync + 'static>(
    engine: &Eng,
    store: &CredentialStore,
    now: SystemTime,
    role_arn: &str,
    session_name: &str,
) -> Option<crate::ops::types::AwsCredentials> {
    vend_scoped_role_session(
        engine,
        store,
        now,
        role_arn,
        session_name,
        // The role's own policies are what is in force on the credential: this vend passes no
        // session policy of its own.
        sts_store::SessionPolicies::default(),
    )
}

/// Vend a session of `role_arn` named `session_name` whose permissions `policies` CAP, as the
/// credentials a response carries.
///
/// The one mint behind [`vend_role_session`] and every scoped vend of this service, so a
/// session a response hands out is recorded the same way whatever scope it carries: an
/// operation that documents a narrower credential than the queue role itself passes the
/// document that narrows it, and nothing else about the session changes.
///
/// `None` for the same reasons [`vend_role_session`] answers `None`.
pub fn vend_scoped_role_session<Eng: Send + Sync + 'static>(
    engine: &Eng,
    store: &CredentialStore,
    now: SystemTime,
    role_arn: &str,
    session_name: &str,
    policies: sts_store::SessionPolicies,
) -> Option<crate::ops::types::AwsCredentials> {
    let role = sts_store::parse_role_arn(role_arn)?;
    // The role's own id when the account's IAM holds the role, and the id STS derives from
    // the ARN otherwise: a queue may name a role provisioned out of band.
    let iam_role_id = iam_role_id(engine, role_arn);
    let role_id = iam_role_id
        .clone()
        .unwrap_or_else(|| sts_store::role_id(role_arn));
    let session_arn = sts_store::sts_arn(
        &role.account,
        &format!("assumed-role/{}/{session_name}", role.name),
    );
    let identity = sts_store::Identity {
        user_id: format!("{role_id}:{session_name}"),
        account: role.account.clone(),
        arn: session_arn,
    };
    let registry = sts_store::service_state(engine)?;
    let minted = sts_store::mint_role_session(
        engine,
        store,
        &registry,
        now,
        sts_store::NewSession {
            // The credential stands for the queue's role, so the role's own policies are
            // what is in force on it; a scope this vend passed caps them.
            policies,
            role_arn: Some(role_arn.to_string()),
            // The id the account's IAM holds the role under, as this mint read it: the
            // session speaks for THAT principal, so deleting the role — or creating one
            // again under the same name, which is a new id behind the same ARN — takes this
            // session with it. `None` for a role the account's IAM holds no record of, which
            // names no principal of the account that could be taken away
            // (`sts_store::Session::role_id`).
            role_id: iam_role_id,
            ..sts_store::NewSession::new(
                identity,
                sts_store::SessionKind::AssumedRole,
                QUEUE_ROLE_SESSION_SECONDS,
            )
        },
    )
    .ok()?;
    Some(crate::ops::types::AwsCredentials {
        access_key_id: minted.credentials.access_key_id,
        secret_access_key: minted.credentials.secret_access_key,
        session_token: minted.credentials.session_token,
        expiration: super::timestamp(minted.session.expires_at),
    })
}

/// The id the account's IAM holds for the role `role_arn`, and `None` when that store holds
/// no such role.
fn iam_role_id<Eng: Send + Sync + 'static>(engine: &Eng, role_arn: &str) -> Option<String> {
    sts_store::iam_state(engine).and_then(|iam| {
        let store = iam.lock();
        store
            .roles
            .values()
            .find(|role| role.arn == role_arn)
            .map(|role| role.role_id.clone())
    })
}

/// The 409 this service answers a worker that asks for a queue's role while it is working on
/// nothing of that queue.
///
/// A worker holds the queue role only while the service has it working on that queue: the
/// credentials are for the jobs it runs for the queue, so a worker the scheduler holds no
/// open session of that queue for is asking for a role it has no work to use it under. The
/// worker is the resource in conflict — it is the resource whose own state refuses the call —
/// and the reason is the plain conflict rather than a status value: `WorkerStatus` is not what
/// decides this, the sessions the worker holds are.
pub fn worker_not_working_on_queue(
    worker_id: &str,
    queue_id: &str,
) -> crate::ops::types::ConflictException {
    crate::ops::types::ConflictException {
        // The sentence this service words the refusal with: the worker and the queue it was
        // asked about, and nothing else. The trailing period is part of it.
        message: format!("Worker {worker_id} is not working on queue {queue_id}."),
        // From `smithy_query(query="shape", shape="ConflictExceptionReason")`:
        // CONFLICT_EXCEPTION, CONCURRENT_MODIFICATION, RESOURCE_ALREADY_EXISTS,
        // RESOURCE_IN_USE, STATUS_CONFLICT.
        reason: "CONFLICT_EXCEPTION".to_string(),
        resource_id: worker_id.to_string(),
        resource_type: super::RESOURCE_TYPE_WORKER.to_string(),
        context: None,
    }
}

/// The 400 this service answers a request for a queue's role on a queue that carries none.
///
/// A queue's role is optional ("the IAM role ARN that workers will use while running jobs for
/// this queue", `CreateQueueRequest$roleArn`, which the model leaves out of that request's
/// required members), and a credential these operations vend IS a session of that role, so a
/// queue created without one has nothing to vend. Where the response's `credentials` member is
/// `@required` there is no 200 that carries nothing, so the call is refused — and refused for
/// what cannot be satisfied: the queue the request names EXISTS (so nothing is missing to
/// report as not found) and the caller's own permissions are not what is lacking (so this is
/// not a permission refusal), leaving the request itself as the thing this queue's
/// configuration cannot answer.
pub fn queue_has_no_role() -> crate::ops::types::ValidationException {
    crate::ops::types::ValidationException {
        // The sentence names the PARAMETER the queue does not carry, spelled as the request
        // member of the queue it is missing from, and interpolates nothing of the request or
        // of state: which queue was asked about is the caller's own fact, and what the
        // refusal reports is the configuration the call needed and did not find. The
        // trailing period is part of it.
        message: QUEUE_ROLE_NOT_PROVIDED_MESSAGE.to_string(),
        // From `smithy_query(query="shape", shape="ValidationExceptionReason")`:
        // UNKNOWN_OPERATION, CANNOT_PARSE, FIELD_VALIDATION_FAILED, OTHER. No member of the
        // request failed validation — every one of them is well formed and names a resource
        // this service holds — so the reason is the one the model carries for a refusal no
        // field names, and there is no `fieldList` to report.
        reason: "OTHER".to_string(),
        field_list: None,
        context: None,
    }
}

/// The whole sentence a request for a role-less queue's role is refused with: the parameter
/// the queue does not carry, named as the member of the queue that would hold it.
///
/// Fixed text: it names the missing parameter and nothing of the request or of this service's
/// state, so two callers asking about two different queues read the same sentence.
pub const QUEUE_ROLE_NOT_PROVIDED_MESSAGE: &str =
    "Required parameter Queue.queueRoleArn is not provided.";
