// SPDX-License-Identifier: CC0-1.0

//! Whether Config MAY deliver into the Amazon S3 bucket a delivery channel names.
//!
//! A delivery channel is only usable if Config itself can reach the bucket behind it, and
//! `PutDeliveryChannel` models the refusal of a delivery the account does not permit —
//! `InsufficientDeliveryPolicyException` ("Your Amazon S3 bucket policy does not allow
//! Config to write to it"). Config makes a delivery under THE CONFIGURATION RECORDER'S OWN
//! IAM ROLE, which it assumes as its own service principal, so TWO documents can state the
//! permission an S3 call of a delivery needs: the policy in force on the named bucket, which
//! names that service principal, and the identity-based policies in force on that role,
//! which is where an identity-based grant of the delivery is written. Which of them GRANTS
//! is decided by the bucket: a bucket that CARRIES a policy is delivered into only while
//! that policy itself allows the Config service principal the call — the delivery policy
//! `InsufficientDeliveryPolicyException` is named after — and only a bucket carrying NO
//! policy at all is delivered into on the strength of the recorder role's own grant, which
//! is the same-account setup that needs no bucket policy. An explicit deny in either refuses
//! the call whatever the other says, as IAM's order has it
//! ([`delivery_call_is_permitted`] is that whole decision). A call the document in force does
//! not allow is refused, named after the first check that was denied the way the service
//! words it ([`DELIVERY_CHECKS`]).
//!
//! Config assumes that role to make a delivery at all — so a role it cannot assume withholds
//! the whole delivery before anything of the bucket is read, and is the check a refusal then
//! names ([`DeliveryCheck::AssumeRole`]). Whether a role can be assumed is the workspace's
//! ONE reading of that question (`service_common::iam_role`), put to IAM itself over the same
//! in-process callback: a role nothing can be shown about withholds nothing, so an emulator
//! with no IAM to ask refuses no channel. What that role is ALLOWED is read from IAM over
//! that same callback, as the simulation of the role's own policies
//! (`service_common::iam_role::role_action_decision_through`) rather than as a second reading
//! of those records here — and a role IAM establishes nothing about states nothing, which
//! withholds a delivery into a bucket that has no policy to grant it instead.
//!
//! What the bucket holds is read from S3 ITSELF, over the same in-process callback the
//! recorder observes resources through ([`super::s3_client`]), so this crate names no
//! other service crate; and the decision the policy gives is the workspace's ONE
//! evaluation of an IAM policy document (`service_common::iam_authorization`) rather than
//! a second reading of that grammar here. A read that
//! establishes no policy — S3 answering nothing, or answering about a bucket it does not
//! hold — grounds no refusal ([`DeliveryAuthorization::Unanswered`]): this decides what the
//! POLICY says and nothing else, a bucket's EXISTENCE being the separate requirement
//! `NoSuchBucketException` carries.
//!
//! The condition context a delivery carries is the context these evaluations pass. The
//! bucket's policy is asked about a call Config makes as its service principal, so that
//! context is the account the recorder delivers for, the ARN of the recorder it delivers
//! for, and the canned ACL Config writes a delivered object with — the three keys the bucket
//! policy AWS documents for a delivery channel constrains. The role's own policies are asked
//! about the call as the role makes it, which carries that canned ACL alone — the key the
//! identity grant AWS documents for a recorder's role conditions on — and neither of the two
//! service-principal keys, a call under the role's identity being made for no service. A
//! statement conditioned on any other key cannot be decided, and the shared evaluation reads
//! an undecided statement as granting nothing.

use ::service_common::iam_authorization::{resource_decision, Decision, Request};

use super::{recorded_resource_arn, s3_client, S3_BUCKET_RESOURCE_TYPE};

/// The service principal Config delivers as, which is the principal a delivery bucket's
/// policy has to name.
pub const CONFIG_SERVICE_PRINCIPAL: &str = "config.amazonaws.com";

/// The calls Config makes before it will take a delivery channel, in the order it makes
/// them: it assumes the configuration recorder's role, then reads the bucket's ACL, then
/// writes a delivered object. The two S3 calls are the entries of [`DELIVERY_CHECKS`], which
/// the document in force on the bucket decides ([`delivery_call_is_permitted`]); the assume
/// precedes them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeliveryCheck {
    /// `sts:AssumeRole` of the configuration recorder's IAM role, which Config performs as
    /// its own service principal: a role this account's IAM holds nothing under, or whose
    /// trust policy does not admit Config, cannot be assumed, so no delivery can be made
    /// with it.
    AssumeRole,
    /// `s3:GetBucketAcl` on the bucket itself (`arn:aws:s3:::<bucket>`), which the bucket
    /// policy AWS documents for a delivery channel grants in its
    /// `AWSConfigBucketPermissionsCheck` statement.
    BucketAcl,
    /// `s3:PutObject` on the object Config WRITES to check that it can deliver into the
    /// bucket (`ConfigWritabilityCheckFile` under this account's own delivery path,
    /// [`super::delivery_writability_check_key`]); the documented policy grants it in its
    /// `AWSConfigBucketDelivery` statement.
    ObjectWrite,
}

/// The S3 calls a delivery channel has to be PERMITTED before it is taken, in the order the
/// service makes them — which is the order a refusal names them in, since the first one
/// denied is the one reported. Each is decided from the document in force on the bucket: its
/// own policy where it carries one, and otherwise the identity-based policies of the
/// recorder's role the call is made under (see the module docs). The assume of that role
/// is not among them: it is decided by the trust policy the role carries, and is made before
/// any of these.
///
/// The two are the calls the service's own refusals NAME ("unable to get s3 bucket acl",
/// "unable to write to bucket"); the documented policy's third statement, the
/// `AWSConfigBucketExistenceCheck` grant of `s3:ListBucket`, is not one of them, so a
/// bucket whose policy withholds that alone is still taken.
pub const DELIVERY_CHECKS: [DeliveryCheck; 2] =
    [DeliveryCheck::BucketAcl, DeliveryCheck::ObjectWrite];

impl DeliveryCheck {
    /// The IAM action this check needs.
    pub fn action(self) -> &'static str {
        match self {
            Self::AssumeRole => "sts:AssumeRole",
            Self::BucketAcl => "s3:GetBucketAcl",
            Self::ObjectWrite => "s3:PutObject",
        }
    }

    /// How the service's refusal names this check once it is denied: the clause after
    /// "unable to" in [`insufficient_delivery_policy_message`]. The object write names the
    /// key prefix the channel asked for with it, since that prefix is what decides which
    /// key the write would have gone to.
    fn denied_clause(self, key_prefix: Option<&str>, role_arn: Option<&str>) -> String {
        match self {
            // The role the delivery would have been made with, named as the request's own
            // configuration recorder carries it.
            Self::AssumeRole => format!("assume role: {}", role_arn.unwrap_or_default()),
            Self::BucketAcl => "get s3 bucket acl".to_string(),
            Self::ObjectWrite => {
                let prefix = key_prefix
                    .map(str::trim)
                    .filter(|prefix| !prefix.is_empty())
                    .unwrap_or(NO_KEY_PREFIX);
                format!("write to bucket, provided s3 key prefix is '{prefix}'")
            }
        }
    }

    /// The condition context the call this check makes carries when it is made UNDER THE
    /// RECORDER'S ROLE: the canned ACL Config writes a delivered object with, for the write
    /// that carries one, and nothing for a call that carries no condition key this emulator
    /// models.
    ///
    /// The two confused-deputy keys are not among them, unlike the context the BUCKET's
    /// policy is asked in ([`delivery_context`]): a call made under the role's own identity
    /// is made for no service, so it states neither.
    fn role_context(self) -> Vec<(String, String)> {
        match self {
            Self::ObjectWrite => {
                vec![(
                    OBJECT_ACL_KEY.to_string(),
                    DELIVERY_OBJECT_ACL.to_string(),
                )]
            }
            Self::AssumeRole | Self::BucketAcl => Vec::new(),
        }
    }
}

/// The canned ACL Config writes a delivered object with, which the documented delivery
/// statement conditions on (`s3:x-amz-acl` equal to it).
const DELIVERY_OBJECT_ACL: &str = "bucket-owner-full-control";

/// The condition key naming the account whose Config delivers, and the one naming the
/// resource of Config's that the delivery is made for — the two the documented bucket
/// policy constrains beside the ACL above. IAM compares a condition key's NAME
/// case-insensitively, so one spelling of each serves a policy written in any of them.
///
/// Visible to this store's other modules because they are the two confused-deputy keys
/// EVERY call Config makes as its own service principal carries, so the reading of a
/// Lambda function's policy ([`super::evaluator_authorization`]) names the same keys.
pub(super) const SOURCE_ACCOUNT_KEY: &str = "AWS:SourceAccount";
/// See [`SOURCE_ACCOUNT_KEY`].
pub(super) const SOURCE_ARN_KEY: &str = "AWS:SourceArn";
/// See [`DELIVERY_OBJECT_ACL`].
const OBJECT_ACL_KEY: &str = "s3:x-amz-acl";

/// The code S3 answers for a bucket that carries no policy at all, which is a bucket whose
/// policy allows Config nothing.
const NO_SUCH_BUCKET_POLICY: &str = "NoSuchBucketPolicy";

/// The error code a delivery the bucket's policy withholds is reported under — the name of
/// the refusal class Config carries for a delivery policy that does not admit it, which
/// `PutDeliveryChannel` raises as a modelled error and a performed delivery reports through
/// `lastErrorCode` ([`insufficient_delivery_policy_message`] being the sentence that goes
/// with it).
pub const INSUFFICIENT_DELIVERY_POLICY_CODE: &str = "InsufficientDeliveryPolicyException";

/// The `s3KeyPrefix` a channel that configures none is reported with in
/// [`insufficient_delivery_policy_message`], as the service words that sentence for a
/// channel carrying no prefix.
const NO_KEY_PREFIX: &str = "null";

/// What the bucket behind a delivery channel says about Config delivering into it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeliveryAuthorization {
    /// Every check a delivery channel has to pass is permitted by the document in force on
    /// the bucket: its own policy where it carries one, and the recorder role's
    /// identity-based policies where it carries none.
    Permitted,
    /// The named check is withheld — the document in force on the bucket does not allow that
    /// S3 call, or one of the two documents denies it outright, or IAM does not let Config
    /// assume the recorder's role — which is
    /// `InsufficientDeliveryPolicyException`, worded after that check.
    Denied(DeliveryCheck),
    /// S3 established no policy for the bucket: it answered neither a policy nor that the
    /// bucket carries none, so there is nothing for this decision to read.
    Unanswered,
}

/// How Config words `InsufficientDeliveryPolicyException`: the bucket it could not deliver
/// into, and the call the delivery was denied — which is what tells a client WHICH grant is
/// missing.
///
/// `role_arn` is the configuration recorder's role, which the sentence names when the
/// assume of that role is the call that was denied.
pub fn insufficient_delivery_policy_message(
    bucket: &str,
    denied: DeliveryCheck,
    key_prefix: Option<&str>,
    role_arn: Option<&str>,
) -> String {
    format!(
        "Insufficient delivery policy to s3 bucket: {bucket}, unable to {}.",
        denied.denied_clause(key_prefix, role_arn)
    )
}

/// What the account says about Config delivering into the bucket `bucket` under
/// `key_prefix`: the policy in force on that bucket, read from S3 over the in-process
/// callback, together with what the recorder role's own policies state.
///
/// `source_arn` is the resource of Config's the delivery is made for — the account's
/// customer managed configuration recorder — for a policy that conditions its grant on
/// it; a channel put before any recorder names one carries none. `role_arn` is the IAM role
/// that recorder runs as, the one Config assumes to make the delivery: whether that assume is
/// possible is decided first, and the document in force on the bucket then decides each S3
/// call — the bucket's own policy where it carries one, and otherwise that role's own
/// policies, the calls being made under its identity.
pub async fn delivery_authorization(
    callback: &smithy_server_runtime::EmbeddedEmulator,
    region: &str,
    bucket: &str,
    key_prefix: Option<&str>,
    source_arn: Option<&str>,
    role_arn: Option<&str>,
) -> DeliveryAuthorization {
    // The delivery needs the recorder's role assumed, so a role IAM answers Config cannot
    // assume withholds it before the bucket is read at all — which is why this is decided
    // first and is the check such a refusal names.
    let unassumable = match role_arn.map(str::trim).filter(|role| !role.is_empty()) {
        Some(role) => {
            ::service_common::iam_role::role_is_unassumable_through(
                callback,
                region,
                role,
                CONFIG_SERVICE_PRINCIPAL,
            )
            .await
        }
        // A channel put for a recorder that names no role has no assume to make, so the
        // decision is the bucket policy's alone.
        None => false,
    };
    if unassumable {
        return DeliveryAuthorization::Denied(DeliveryCheck::AssumeRole);
    }
    let document = match policy_in_force(callback, region, bucket).await {
        PolicyInForce::Document(document) => Some(document),
        // A bucket carrying no policy states nothing about these calls, which the role's own
        // policies may still permit.
        PolicyInForce::None => None,
        PolicyInForce::Unanswered => return DeliveryAuthorization::Unanswered,
    };
    match first_withheld_delivery_check(
        callback,
        region,
        bucket,
        document.as_deref(),
        key_prefix,
        source_arn,
        role_arn,
    )
    .await
    {
        Some(denied) => DeliveryAuthorization::Denied(denied),
        None => DeliveryAuthorization::Permitted,
    }
}

/// The FIRST check of [`DELIVERY_CHECKS`] the account withholds, judged from the document IN
/// FORCE on the bucket: the bucket policy `document` where the bucket carries one, and the
/// identity-based policies of the role `role_arn` names where it carries none. `None` for a
/// delivery every check of which that document permits.
///
/// The whole decision a channel's admission turns on past the assume
/// ([`delivery_call_is_permitted`]).
async fn first_withheld_delivery_check(
    callback: &smithy_server_runtime::EmbeddedEmulator,
    region: &str,
    bucket: &str,
    document: Option<&str>,
    key_prefix: Option<&str>,
    source_arn: Option<&str>,
    role_arn: Option<&str>,
) -> Option<DeliveryCheck> {
    let account_id = ::emulator_server::emulator_account_id().to_string();
    // A bucket this crate cannot name has no resource for a statement to grant on, so there
    // is nothing for either document to be asked about.
    bucket_arn(bucket, region)?;
    // The object the write is judged against: the one Config itself puts in the bucket to
    // check that it can deliver there, under this account's own delivery path and the
    // channel's own prefix.
    let check_key = super::delivery_writability_check_key(key_prefix, &account_id);
    for check in DELIVERY_CHECKS {
        let key = match check {
            DeliveryCheck::ObjectWrite => Some(check_key.as_str()),
            _ => None,
        };
        let stated = match document {
            Some(document) => {
                bucket_policy_decision(document, check, region, bucket, key, source_arn)
            }
            None => Decision::NotStated,
        };
        let under_role = match delivery_check_resource(check, region, bucket, key) {
            Some(resource) => {
                role_delivery_decision(callback, region, role_arn, check, &resource).await
            }
            None => Decision::NotStated,
        };
        if !delivery_call_is_permitted(document.is_some(), stated, under_role) {
            return Some(check);
        }
    }
    None
}

/// Whether the account permits ONE call of a delivery, given what the policy in force on the
/// bucket says about it (`stated`), whether the bucket carries such a policy at all
/// (`bucket_carries_a_policy`), and what the recorder role's own policies say (`under_role`).
///
/// The document IN FORCE on the bucket is the one that grants: a bucket carrying a policy is
/// delivered into only while THAT policy allows the Config service principal the call, and
/// only a bucket carrying none is delivered into on the strength of the recorder role's own
/// identity grant. An explicit deny in either refuses the call whatever the other says, which
/// is IAM's order within one account.
///
/// The ONE place that order is applied, so the admission of a channel and every delivery
/// performed through it are decided the same way.
fn delivery_call_is_permitted(
    bucket_carries_a_policy: bool,
    stated: Decision,
    under_role: Decision,
) -> bool {
    if stated == Decision::Denied || under_role == Decision::Denied {
        return false;
    }
    let granting = if bucket_carries_a_policy {
        stated
    } else {
        under_role
    };
    granting == Decision::Allowed
}

/// What the identity-based policies in force on the role `role_arn` names say about the S3
/// call `check` makes on `resource`, read from IAM over the in-process callback.
///
/// [`Decision::NotStated`] — state nothing — for a recorder that names no role, and for
/// everything IAM establishes nothing with: a value naming no role of this account, a policy
/// set that does not mention the call, and an emulator with no IAM to ask. A role nothing can
/// be shown about denies nothing, exactly as for the assume above; it grants nothing either,
/// so a bucket carrying no policy has nothing to admit the delivery.
async fn role_delivery_decision(
    callback: &smithy_server_runtime::EmbeddedEmulator,
    region: &str,
    role_arn: Option<&str>,
    check: DeliveryCheck,
    resource: &str,
) -> Decision {
    let Some(role) = role_arn.map(str::trim).filter(|role| !role.is_empty()) else {
        return Decision::NotStated;
    };
    ::service_common::iam_role::role_action_decision_through(
        callback,
        region,
        role,
        check.action(),
        resource,
        &check.role_context(),
    )
    .await
    .unwrap_or(Decision::NotStated)
}

/// What the bucket policy `document` says about the S3 call `check` makes, asked about the
/// resource that call is made on and in the condition context a delivery carries.
///
/// `key` is the object a write goes to, for the check that writes one. The assume of the
/// recorder's role is not decided by a bucket's document at all, so it states nothing here.
fn bucket_policy_decision(
    document: &str,
    check: DeliveryCheck,
    region: &str,
    bucket: &str,
    key: Option<&str>,
    source_arn: Option<&str>,
) -> Decision {
    let Some(resource) = delivery_check_resource(check, region, bucket, key) else {
        return Decision::NotStated;
    };
    let account_id = ::emulator_server::emulator_account_id().to_string();
    let principals = [CONFIG_SERVICE_PRINCIPAL.to_string()];
    let context = delivery_context(&account_id, source_arn);
    let request = Request::new(check.action(), &resource, &principals).with_context(&context);
    resource_decision(document, &request)
}

/// The ARN of the resource the S3 call `check` makes is made ON: the bucket itself for the
/// ACL read, and the object `key` names for the write. `None` for a bucket this crate cannot
/// name, and for the assume of the recorder's role, which is made on no resource of the
/// bucket.
fn delivery_check_resource(
    check: DeliveryCheck,
    region: &str,
    bucket: &str,
    key: Option<&str>,
) -> Option<String> {
    let bucket_arn = bucket_arn(bucket, region)?;
    match check {
        DeliveryCheck::BucketAcl => Some(bucket_arn),
        DeliveryCheck::ObjectWrite => {
            let key = key?;
            Some(format!("{bucket_arn}/{}", key.trim_start_matches('/')))
        }
        DeliveryCheck::AssumeRole => None,
    }
}

/// Whether Config is allowed the `s3:PutObject` that WRITING the delivered object `key` of
/// `bucket` is.
///
/// This is the authorization of a delivery Config PERFORMS, rather than of the channel it
/// is performed through: the permission is read at the moment of the write, from the policy
/// then in force on the bucket (see the module docs) — a grant taken away after the channel
/// was established withholds the write just as one that never existed does, and the delivery
/// is reported as the failure it then is ([`INSUFFICIENT_DELIVERY_POLICY_CODE`]). It asks
/// about the OBJECT the write targets, so a statement covering that key permits it and one
/// that does not cover it does not.
///
/// `source_arn` is the resource of Config's the delivery is made for, for a policy that
/// conditions its grant on it, and `role_arn` the recorder's role the write is made under —
/// exactly as [`delivery_authorization`] passes them, and judged together the same way
/// ([`delivery_call_is_permitted`]).
pub async fn delivered_object_authorization(
    callback: &smithy_server_runtime::EmbeddedEmulator,
    region: &str,
    bucket: &str,
    key: &str,
    source_arn: Option<&str>,
    role_arn: Option<&str>,
) -> DeliveryAuthorization {
    let document = match policy_in_force(callback, region, bucket).await {
        PolicyInForce::Document(document) => Some(document),
        // A bucket carrying no policy states nothing about the write, which the role's own
        // policies may still permit.
        PolicyInForce::None => None,
        // S3 established nothing about the bucket's policy, so there is nothing to withhold
        // the write on — as for the channel, this decides what the POLICY says and nothing
        // else.
        PolicyInForce::Unanswered => return DeliveryAuthorization::Unanswered,
    };
    let stated = match document.as_deref() {
        Some(document) => object_write_decision(document, region, bucket, key, source_arn),
        None => Decision::NotStated,
    };
    let under_role = match delivery_check_resource(
        DeliveryCheck::ObjectWrite,
        region,
        bucket,
        Some(key),
    ) {
        Some(resource) => {
            role_delivery_decision(
                callback,
                region,
                role_arn,
                DeliveryCheck::ObjectWrite,
                &resource,
            )
            .await
        }
        None => Decision::NotStated,
    };
    if !delivery_call_is_permitted(document.is_some(), stated, under_role) {
        return DeliveryAuthorization::Denied(DeliveryCheck::ObjectWrite);
    }
    DeliveryAuthorization::Permitted
}

/// What S3 says the bucket's policy is, over the in-process callback.
enum PolicyInForce {
    /// The policy document in force on the bucket.
    Document(String),
    /// The bucket carries no policy at all.
    None,
    /// S3 established nothing: it answered neither a policy nor that the bucket carries
    /// none.
    Unanswered,
}

/// Read the policy in force on `bucket` — the ONE place this crate asks S3 that question,
/// so the channel's own authorization and the authorization of each delivery it performs
/// read the same bucket the same way.
async fn policy_in_force(
    callback: &smithy_server_runtime::EmbeddedEmulator,
    region: &str,
    bucket: &str,
) -> PolicyInForce {
    let answered = s3_client(callback, region)
        .get_bucket_policy()
        .bucket(bucket)
        .send()
        .await;
    match answered {
        Ok(answer) => PolicyInForce::Document(answer.policy.unwrap_or_default()),
        Err(error) => {
            use ::aws_smithy_types::error::metadata::ProvideErrorMetadata;
            match error.code() {
                Some(NO_SUCH_BUCKET_POLICY) => PolicyInForce::None,
                _ => PolicyInForce::Unanswered,
            }
        }
    }
}

/// The FIRST check the bucket policy `document` denies the Config service principal — each
/// asked about the resource that call is made on, in the condition context a delivery
/// carries — or `None` for a policy that allows them all.
///
/// What the BUCKET's own document says, which is what a channel's admission turns on for a
/// bucket that carries one ([`delivery_authorization`] reads this document from S3), and what
/// a client reading a delivery bucket's policy itself asks about.
pub fn denied_delivery_check(
    document: &str,
    region: &str,
    bucket: &str,
    key_prefix: Option<&str>,
    source_arn: Option<&str>,
) -> Option<DeliveryCheck> {
    let account_id = ::emulator_server::emulator_account_id().to_string();
    // A bucket this crate cannot name has no resource for a statement to grant on, so
    // nothing permits a delivery into it.
    bucket_arn(bucket, region)?;
    // The object the write is judged against: the one Config itself puts in the bucket to
    // check that it can deliver there, under this account's own delivery path and the
    // channel's own prefix.
    let check_key = super::delivery_writability_check_key(key_prefix, &account_id);
    DELIVERY_CHECKS.into_iter().find(|check| {
        let key = match check {
            DeliveryCheck::ObjectWrite => Some(check_key.as_str()),
            _ => None,
        };
        bucket_policy_decision(document, *check, region, bucket, key, source_arn)
            != Decision::Allowed
    })
}

/// What `document` says about the Config service principal writing the object `key` of
/// `bucket`: the decision itself, for a caller that has to weigh it against what the
/// recorder's role states ([`delivery_call_is_permitted`]).
///
/// The ONE reading of what the BUCKET's document says about that write, so the write Config
/// performs before it will take a channel and the write a performed delivery makes are judged
/// the same way, each about the key it goes to.
///
/// [`Decision::NotStated`] for a bucket this crate cannot name: there is no resource for a
/// statement to grant on, so the document states nothing about the write.
fn object_write_decision(
    document: &str,
    region: &str,
    bucket: &str,
    key: &str,
    source_arn: Option<&str>,
) -> Decision {
    if bucket_arn(bucket, region).is_none() {
        return Decision::NotStated;
    }
    bucket_policy_decision(
        document,
        DeliveryCheck::ObjectWrite,
        region,
        bucket,
        Some(key),
        source_arn,
    )
}

/// The condition context a delivery Config makes AS ITS SERVICE PRINCIPAL carries, which
/// every evaluation of the BUCKET's own policy passes: the account Config delivers for, the
/// canned ACL it writes a delivered object with, and the resource of Config's the delivery is
/// made for where there is one. The context a call made under the recorder's role carries is
/// that role's ([`DeliveryCheck::role_context`]).
fn delivery_context(account_id: &str, source_arn: Option<&str>) -> Vec<(String, String)> {
    let mut context = vec![
        (SOURCE_ACCOUNT_KEY.to_string(), account_id.to_string()),
        (OBJECT_ACL_KEY.to_string(), DELIVERY_OBJECT_ACL.to_string()),
    ];
    if let Some(source_arn) = source_arn {
        context.push((SOURCE_ARN_KEY.to_string(), source_arn.to_string()));
    }
    context
}

/// The ARN of a delivery channel's bucket (`arn:aws:s3:::<bucket>`), through the ONE place
/// this crate resolves an S3 bucket to its ARN — so the resource a bucket policy is judged
/// against is spelled exactly as the recorded inventory spells the same bucket. `None` for
/// a channel naming no bucket at all.
fn bucket_arn(bucket: &str, region: &str) -> Option<String> {
    recorded_resource_arn(S3_BUCKET_RESOURCE_TYPE, bucket, region)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The ARN of [`BUCKET`], which every case below writes its policy against.
    fn arn() -> String {
        bucket_arn(BUCKET, REGION).unwrap_or_default()
    }

    /// The bucket and Region every case below is about.
    const BUCKET: &str = "config-delivery-bucket";
    /// See [`BUCKET`].
    const REGION: &str = "us-west-2";

    /// The bucket policy AWS documents for a delivery channel, as a client writes it:
    /// `statements` are the `(Sid, Action, Resource)` triples it carries, each an `Allow`
    /// for the Config service principal conditioned the way the documented policy
    /// conditions it.
    fn policy(statements: &[(&str, &str, String)]) -> String {
        let account = ::emulator_server::emulator_account_id();
        let rendered: Vec<::serde_json::Value> = statements
            .iter()
            .map(|(sid, action, resource)| {
                ::serde_json::json!({
                    "Sid": sid,
                    "Effect": "Allow",
                    "Principal": { "Service": CONFIG_SERVICE_PRINCIPAL },
                    "Action": action,
                    "Resource": resource,
                    "Condition": { "StringEquals": { "AWS:SourceAccount": account } },
                })
            })
            .collect();
        ::serde_json::json!({ "Version": "2012-10-17", "Statement": rendered }).to_string()
    }

    /// The three statements the documented policy carries, in full.
    fn documented_statements() -> Vec<(&'static str, &'static str, String)> {
        let bucket_arn = arn();
        vec![
            ("AWSConfigBucketPermissionsCheck", "s3:GetBucketAcl", bucket_arn.clone()),
            ("AWSConfigBucketExistenceCheck", "s3:ListBucket", bucket_arn.clone()),
            ("AWSConfigBucketDelivery", "s3:PutObject", format!("{bucket_arn}/*")),
        ]
    }

    /// A policy is sufficient only while it grants Config every call it makes on the
    /// bucket, and the check it DENIES is the one reported: the rows drop each statement of
    /// the documented policy in turn, and drop the policy altogether.
    #[test]
    fn the_check_a_policy_denies_is_the_one_reported() {
        let documented = documented_statements();
        assert_eq!(
            denied_delivery_check(&policy(&documented), REGION, BUCKET, None, None),
            None,
            "the documented policy denies no check, got a refusal"
        );
        // Dropping the ACL grant denies the first check, dropping the delivery grant the
        // second, and dropping the existence grant denies neither: the service's own
        // refusals name only those two calls.
        let cases: [(&str, &str, Option<DeliveryCheck>); 3] = [
            (
                "no permissions check",
                "AWSConfigBucketPermissionsCheck",
                Some(DeliveryCheck::BucketAcl),
            ),
            (
                "no delivery grant",
                "AWSConfigBucketDelivery",
                Some(DeliveryCheck::ObjectWrite),
            ),
            ("no existence check", "AWSConfigBucketExistenceCheck", None),
        ];
        for (case, dropped, denied) in cases {
            let kept: Vec<(&str, &str, String)> = documented
                .iter()
                .filter(|(sid, _, _)| *sid != dropped)
                .cloned()
                .collect();
            let document = policy(&kept);
            assert_eq!(
                denied_delivery_check(&document, REGION, BUCKET, None, None),
                denied,
                "case {case:?}: expected {denied:?} to be denied, got otherwise with \
                 {document}"
            );
        }
        assert_eq!(
            denied_delivery_check("", REGION, BUCKET, None, None),
            Some(DeliveryCheck::BucketAcl),
            "a bucket carrying no policy denies the first check Config makes"
        );
    }

    /// The delivery statement has to cover the KEY Config WRITES to check the bucket, which
    /// is `ConfigWritabilityCheckFile` under this account's own delivery path and the
    /// channel's own prefix: the rows differ along the prefix the channel configures and the
    /// resource the policy names.
    #[test]
    fn the_delivery_statement_has_to_cover_the_key_config_writes() {
        let bucket_arn = arn();
        let account = ::emulator_server::emulator_account_id();
        let cases: [(&str, Option<&str>, String, bool); 6] = [
            (
                "every object of the bucket, no prefix",
                None,
                format!("{bucket_arn}/*"),
                true,
            ),
            (
                "the account's own Config path, no prefix",
                None,
                format!("{bucket_arn}/AWSLogs/{account}/Config/*"),
                true,
            ),
            (
                "the account's own Config path behind the channel's prefix",
                Some("audit"),
                format!("{bucket_arn}/audit/AWSLogs/{account}/Config/*"),
                true,
            ),
            (
                "the check object itself",
                None,
                format!("{bucket_arn}/AWSLogs/{account}/Config/ConfigWritabilityCheckFile"),
                true,
            ),
            (
                "one Region's delivered objects alone, which the check is not among",
                None,
                format!("{bucket_arn}/AWSLogs/{account}/Config/{REGION}/*"),
                false,
            ),
            (
                "another account's Config path",
                None,
                format!("{bucket_arn}/AWSLogs/999999999999/Config/*"),
                false,
            ),
        ];

        for (case, prefix, resource, permitted) in cases {
            let mut statements = documented_statements();
            statements.pop();
            statements.push(("AWSConfigBucketDelivery", "s3:PutObject", resource));
            let document = policy(&statements);
            let denied = denied_delivery_check(&document, REGION, BUCKET, prefix, None);
            assert_eq!(
                denied.is_none(),
                permitted,
                "case {case:?}: expected permitted={permitted}, got {denied:?} with \
                 {document}"
            );
        }
    }

    /// The grant has to name CONFIG: a policy granting the same three actions to another
    /// principal, or denying them to Config, permits no delivery.
    #[test]
    fn only_a_grant_to_config_permits_a_delivery() {
        let bucket_arn = arn();
        let cases: [(&str, ::serde_json::Value, &str, bool); 4] = [
            (
                "the Config service principal",
                ::serde_json::json!({ "Service": CONFIG_SERVICE_PRINCIPAL }),
                "Allow",
                true,
            ),
            (
                "every principal",
                ::serde_json::json!("*"),
                "Allow",
                true,
            ),
            (
                "another service principal",
                ::serde_json::json!({ "Service": "cloudtrail.amazonaws.com" }),
                "Allow",
                false,
            ),
            (
                "Config, denied",
                ::serde_json::json!({ "Service": CONFIG_SERVICE_PRINCIPAL }),
                "Deny",
                false,
            ),
        ];

        for (case, principal, effect, permitted) in cases {
            let document = ::serde_json::json!({
                "Version": "2012-10-17",
                "Statement": [{
                    "Effect": effect,
                    "Principal": principal,
                    "Action": ["s3:GetBucketAcl", "s3:ListBucket", "s3:PutObject"],
                    "Resource": [bucket_arn.clone(), format!("{bucket_arn}/*")],
                }],
            })
            .to_string();
            let denied = denied_delivery_check(&document, REGION, BUCKET, None, None);
            assert_eq!(
                denied.is_none(),
                permitted,
                "case {case:?}: expected permitted={permitted}, got {denied:?} with \
                 {document}"
            );
        }
    }

    /// The role every case below names as the configuration recorder's.
    const ROLE_ARN: &str = "arn:aws:iam::000000000000:role/the-config-role";

    /// The sentence the refusal carries names the bucket and the CALL that was denied: the
    /// assume of the recorder's role as that role, the ACL read as itself, and the object
    /// write with the key prefix the channel asked for, which is what decides the key that
    /// write would have gone to.
    #[test]
    fn the_refusal_names_the_bucket_and_the_denied_call() {
        let cases: [(&str, DeliveryCheck, Option<&str>, String); 5] = [
            (
                "the assume of the recorder's role",
                DeliveryCheck::AssumeRole,
                None,
                format!("assume role: {ROLE_ARN}"),
            ),
            (
                "the ACL read",
                DeliveryCheck::BucketAcl,
                None,
                "get s3 bucket acl".to_string(),
            ),
            (
                "the ACL read, with a prefix configured",
                DeliveryCheck::BucketAcl,
                Some("audit"),
                "get s3 bucket acl".to_string(),
            ),
            (
                "the object write, no prefix",
                DeliveryCheck::ObjectWrite,
                None,
                "write to bucket, provided s3 key prefix is 'null'".to_string(),
            ),
            (
                "the object write, a prefix",
                DeliveryCheck::ObjectWrite,
                Some("audit"),
                "write to bucket, provided s3 key prefix is 'audit'".to_string(),
            ),
        ];
        for (case, denied, prefix, clause) in cases {
            let message =
                insufficient_delivery_policy_message(BUCKET, denied, prefix, Some(ROLE_ARN));
            let expected =
                format!("Insufficient delivery policy to s3 bucket: {BUCKET}, unable to {clause}.");
            assert_eq!(
                message, expected,
                "case {case:?}: expected {expected:?}, got {message:?}"
            );
        }
    }
}
