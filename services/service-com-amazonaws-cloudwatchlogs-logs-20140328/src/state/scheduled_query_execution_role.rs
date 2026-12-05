// SPDX-License-Identifier: CC0-1.0

//! The IDENTITY one execution of a scheduled query is performed under: a session of the
//! query's own execution role.
//!
//! `CreateScheduledQuery$executionRoleArn` is "The ARN of the IAM role used to execute the
//! query and deliver results", so a run of a scheduled query is not this service's own call:
//! it is work performed AS that role, which is what makes the grant a client put on the role
//! the grant the run has, and what makes the run auditable as the role's. A role is never
//! acted as directly — a service that takes one on makes its calls as a SESSION of it, as
//! this service's deliveries do ([`super::scheduled_query_delivery_authorization`]) — so each
//! run of a scheduled query assumes the role it names:
//!
//! * The role is resolved AT EXECUTION TIME, against the IAM store of the same shared engine,
//!   which is where the account's roles live. A query may name a role the account does not
//!   hold yet (an execution role is routinely provisioned apart from the client that creates
//!   the query), and nothing about the query is rewritten when it is: the next run resolves
//!   the ARN again, so a role created after the query is picked up by the first run that
//!   follows its creation.
//! * The session is minted by the TOKEN SERVICE's own mint
//!   ([`sts_store::mint_role_session`]), the one path every session of this emulator is minted
//!   through, so `sts:GetCallerIdentity` under the credential reports the session and every
//!   service that authorizes a request signed with it judges it on the policies in force on
//!   the role. Nothing here constructs an access key id or a secret.
//! * The USE is recorded against the role, in the Region the run was performed in
//!   ([`iam_store::ComAmazonawsIamAwsidentitymanagementv20100508State::record_role_use`]):
//!   "Contains information about the last time that an IAM role was used. This includes the
//!   date and time and the Region in which the role was last used" (`Role$RoleLastUsed`), and
//!   the service that acted as the role is the one that knows it acted, so a reader of the
//!   role (`iam:GetRole`) reports the run that happened rather than nothing at all.
//! * The session belongs to the RUN: it is given up when the run is over
//!   ([`AssumedExecutionRole`]), in the credential store so a request presenting it no longer
//!   verifies and in the token service's registry so it names no identity either. One run
//!   holds one session, which is what keeps the sessions this service mints tied to the runs
//!   in flight.
//!
//! Where nothing can be SHOWN about the role — this emulator's IAM holds no record of it, or
//! there is no token service to mint a session with — no session is minted and the run still
//! happens: the role decides who the run is performed as, not whether the schedule fires.

use ::std::ops::RangeInclusive;
use ::std::time::{SystemTime, UNIX_EPOCH};

use ::emulator_server::CredentialStore;
use ::service_com_amazonaws_iam_awsidentitymanagementv20100508::state as iam_store;
use ::service_com_amazonaws_sts_awssecuritytokenservicev20110615::state as sts_store;

/// The name of the SESSION one run is performed under, which is the trailing segment of the
/// identity it acts as (`arn:<partition>:sts::<account>:assumed-role/<role>/<session>`): the
/// session is named for what it was opened FOR, as this service names its delivery sessions.
const EXECUTION_SESSION_NAME: &str = "CloudWatchLogsScheduledQueryExecution";

/// How long a minted session lasts.
///
/// `sts:AssumeRole` documents 3600 seconds as the default duration of a role session
/// ("`DurationSeconds` … Default: 3600 seconds"), and a session is never minted for longer
/// than the role itself admits (`Role$MaxSessionDuration`).
const SESSION_SECONDS: i32 = 3600;

/// The range `Role$MaxSessionDuration` may carry: "the maximum session duration (in seconds)
/// that you want to set for the specified role … Minimum value of 3600. Maximum value of
/// 43200" (`UpdateRole`'s own documentation of the member). A stored value outside it is not a
/// maximum AWS could have recorded, so it caps nothing and the default duration stands.
const MAX_SESSION_DURATION_RANGE: RangeInclusive<i32> = 3600..=43_200;

/// The session one run of a scheduled query is performed under, held for as long as that run
/// is being carried out.
///
/// Dropping it gives the session up in both stores that hold it, so the identity the run was
/// made as exists only while the run does.
pub struct AssumedExecutionRole<'e, Eng: Send + Sync + 'static> {
    /// The shared engine, where the token service's registry lives.
    engine: &'e Eng,
    /// The emulator's credential store, which minted the credential and is what gives it up.
    credentials: &'e CredentialStore,
    /// The access key id the session was minted under.
    access_key_id: String,
    /// The identity the run is performed as: the assumed-role session ARN
    /// `sts:GetCallerIdentity` answers for this credential, which is what a record of the run
    /// names as the identity that made it.
    pub session_arn: String,
}

impl<Eng: Send + Sync + 'static> Drop for AssumedExecutionRole<'_, Eng> {
    fn drop(&mut self) {
        sts_store::forget_audited_session(self.engine, &self.access_key_id);
        match sts_store::service_state(self.engine) {
            Some(registry) => registry
                .lock()
                .discard(&self.access_key_id, self.credentials),
            None => {
                let _ = self.credentials.delete(&self.access_key_id);
            }
        }
    }
}

/// Assume the role `role_arn` names for one run of a scheduled query performed in `region` at
/// `now`, and record the role's use.
///
/// `None` where this emulator can show nothing about the role, in which case the run is
/// performed as whatever identity this service's own in-process calls carry (see the module
/// docs). Call it with this service's own store guard RELEASED: the mint takes the token
/// service's registry, the credential store and then the IAM store.
pub fn assume_for_run<'e, Eng: Send + Sync + 'static>(
    engine: &'e Eng,
    credentials: &'e CredentialStore,
    region: &str,
    role_arn: &str,
    now: SystemTime,
) -> Option<AssumedExecutionRole<'e, Eng>> {
    let role = held_role(engine, role_arn)?;
    let registry = sts_store::service_state(engine)?;
    let identity = sts_store::Identity {
        user_id: format!("{}:{EXECUTION_SESSION_NAME}", role.id),
        account: role.account.clone(),
        arn: ::service_common::iam_role::assumed_role_session_arn(
            &role.arn,
            EXECUTION_SESSION_NAME,
        ),
    };
    let session_arn = identity.arn.clone();
    let minted = sts_store::mint_role_session(
        engine,
        credentials,
        &registry,
        now,
        sts_store::NewSession {
            role_arn: Some(role.arn.clone()),
            // The id the account's IAM holds the role under, as this mint read it: the
            // session speaks for THAT principal, so deleting the role — or creating one
            // again under the same name, which is a new id behind the same ARN — takes this
            // session with it (`sts_store::Session::role_id`).
            role_id: Some(role.id.clone()),
            ..sts_store::NewSession::new(
                identity,
                sts_store::SessionKind::AssumedRole,
                SESSION_SECONDS.min(role.max_session_duration),
            )
        },
    )
    .ok()?;
    // The role has been acted as, so the account's own record of it carries this use: the
    // instant of the run and the Region it was performed in.
    if let Some(iam) = iam_store::service_state(engine) {
        iam.lock().record_role_use(
            &role.arn,
            region,
            ::aws_smithy_types::DateTime::from_secs(unix_seconds(now)),
        );
    }
    Some(AssumedExecutionRole {
        engine,
        credentials,
        access_key_id: minted.credentials.access_key_id,
        session_arn,
    })
}

/// What the IAM store holds about one execution role, as a session of it is minted from.
struct HeldRole {
    /// The role's ARN, exactly as IAM holds it — the spelling a policy names the role by.
    arn: String,
    /// Its unique id, which the session's own user id is built from.
    id: String,
    /// The account whose IAM holds it, read off its ARN.
    account: String,
    /// `Role$MaxSessionDuration`, which caps the session minted under it — the default
    /// duration for a role whose record carries no value in the range AWS admits for it
    /// ([`MAX_SESSION_DURATION_RANGE`]).
    max_session_duration: i32,
}

/// The role `role_arn` names, when the IAM store of this engine holds one under it.
///
/// `None` when nothing is known about the role: no IAM store on this engine, a value that
/// names no IAM role of this account, or a name this account's IAM holds no role under.
fn held_role<Eng: Send + Sync + 'static>(engine: &Eng, role_arn: &str) -> Option<HeldRole> {
    let parsed = ::service_common::arn::parse(role_arn)?;
    let role_name = ::service_common::iam_role::role_name(role_arn)?;
    let iam = iam_store::service_state(engine)?;
    let held = iam.lock();
    let role = held.roles.get(&iam_store::name_key(role_name))?;
    Some(HeldRole {
        arn: role.arn.clone(),
        id: role.role_id.clone(),
        account: parsed.account.to_string(),
        max_session_duration: role
            .max_session_duration
            .filter(|duration| MAX_SESSION_DURATION_RANGE.contains(duration))
            .unwrap_or(SESSION_SECONDS),
    })
}

/// The whole epoch seconds `instant` names, which is the magnitude a role's last-use detail
/// states its instant in.
fn unix_seconds(instant: SystemTime) -> i64 {
    instant
        .duration_since(UNIX_EPOCH)
        .map(|since| i64::try_from(since.as_secs()).unwrap_or(i64::MAX))
        .unwrap_or_default()
}
