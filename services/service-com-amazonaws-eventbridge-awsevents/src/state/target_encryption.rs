// SPDX-License-Identifier: CC0-1.0

//! The customer managed key a TARGET is encrypted with — an Amazon SQS queue, an
//! Amazon SNS topic or a Kinesis data stream — and whether the identity the
//! delivery is made as may have a data key generated under it, which is what
//! handing one event to such a target needs.
//!
//! The rule the services follow: a target carrying a customer managed key has
//! every payload written to it encrypted under that key, and the target's own
//! service performs that encryption by calling `kms:GenerateDataKey` FOR THE
//! WRITER — so the key is a second authority in force over a delivery to such a
//! target, beside the document that admits the target's own action, and a key that
//! withholds the data key from the writer is a write that does not happen however
//! freely that action is granted.
//!
//! WHICH identity the data key is asked for follows from the identity the delivery
//! itself is made as, which the target kind decides: the kinds EventBridge writes
//! to as its own service principal, admitted by the target's resource-based policy,
//! ask for it as that principal ([`generate_data_key_denied`]), and the kinds it
//! invokes AS the role the target names ask for it as that role
//! ([`role_generate_data_key_refusal`]) — whose identity-based policies are then in
//! force over the use beside the key's own policy.
//!
//! The decision is KMS's OWN ([`kms_authorization::authorize_use`]) over the
//! key record the KMS service's own handlers wrote, so `PutKeyPolicy` moves it
//! with nothing else changed and the two services cannot disagree about what a
//! key policy says.

use ::service_com_amazonaws_kms_trentservice::state as kms_store;
use ::service_com_amazonaws_kms_trentservice::state::authorization as kms_authorization;

/// The attribute Amazon SNS and Amazon SQS both report an encrypted resource's
/// key under: "the ID of an Amazon Web Services managed customer master key
/// (CMK) for Amazon SNS or a custom CMK" (`GetTopicAttributes`'s
/// `KmsMasterKeyId`), and "the ID of an Amazon Web Services managed customer
/// master key (CMK) for Amazon SQS or a custom CMK"
/// (`GetQueueAttributes`'s `KmsMasterKeyId`).
pub const KMS_MASTER_KEY_ATTRIBUTE: &str = "KmsMasterKeyId";

/// The KMS operation encrypting ONE delivered message performs: "GenerateDataKey
/// returns a unique symmetric data key for use outside of KMS", which is how a
/// service encrypts a payload under a customer managed key.
const GENERATE_DATA_KEY_OPERATION: &str = "GenerateDataKey";

/// The KMS store in the SAME shared engine, which is where the key a target is
/// encrypted with lives. `None` means the engine carries no such store — a
/// deployment with no KMS to ask, which is evidence of nothing.
pub fn kms_state<Eng: Send + Sync + 'static>(
    engine: &Eng,
) -> Option<::engine::ServiceState<KmsState>> {
    kms_store::service_state(engine)
}

/// The KMS store, as its own service's state struct — the one `CreateKey` and
/// `PutKeyPolicy` write.
pub type KmsState = ::service_com_amazonaws_kms_trentservice::ComAmazonawsKmsTrentserviceState;

/// Whether the key `identifier` names withholds `kms:GenerateDataKey` from this
/// service, so a message EventBridge hands to the target `resource_arn` names
/// cannot be encrypted at all.
///
/// The use is one the target's own service makes on the writer's behalf rather
/// than one this account asked KMS for directly, so it is judged as arriving
/// THROUGH that service ([`kms_authorization::RequestedUse::through_service`]) —
/// `via_service` is that service's endpoint, which is what a key policy scoped by
/// `kms:ViaService` is written against. The principal it is judged FOR is this
/// service's own ([`super::SERVICE_PRINCIPAL`]), acting for the target, because
/// EventBridge delivers as itself and not as any identity of the account. Such a
/// principal holds no identity-based policies, so the KEY's own policy is the
/// only authority over the use: a key carrying only the policy `CreateKey`
/// generates for the account root admits it nothing until a statement names it.
///
/// `false` wherever nothing of the kind can be shown, so a delivery is never
/// withheld on a guess: an engine carrying no KMS store, an identifier naming no
/// key this Region holds, an Amazon Web Services managed key (whose policy AWS
/// manages for the service that owns it), and a key that cannot be used in a
/// cryptographic operation right now at all — that is a different failure from a
/// permission the key withholds, and this reports only the permission.
///
/// Call it with no store of this service locked: the KMS guard is taken here and
/// released before it answers.
pub fn generate_data_key_denied(
    kms: Option<&::engine::ServiceState<KmsState>>,
    region: &str,
    identifier: &str,
    resource_arn: &str,
    via_service: &str,
) -> bool {
    let Some(kms) = kms else {
        // Visible to an operator: a lookup nothing answered lets the delivery
        // through, so without this line it would be indistinguishable from a key
        // whose policy KMS said admits this service.
        ::tracing::warn!(
            "no KMS service is mounted beside EventBridge; an encrypted target's key is accepted"
        );
        return false;
    };
    let caller =
        kms_authorization::Caller::service_principal(super::SERVICE_PRINCIPAL, resource_arn);
    let store = kms.lock();
    let kms_store::KeyRef::Found(key) = store.resolve(region, identifier) else {
        return false;
    };
    if key.key_manager != kms_store::KEY_MANAGER_CUSTOMER || !key.is_usable() {
        return false;
    }
    kms_authorization::authorize_use(
        &caller,
        &store,
        region,
        key,
        kms_authorization::RequestedUse::through_service(GENERATE_DATA_KEY_OPERATION, via_service),
        // No encryption context is presented, so a grant constrained to one does
        // not permit this use: the authority it carries is not claimed rather
        // than assumed.
        None,
        None,
    )
    .is_err()
}

/// Why the ROLE `role_arn` names may not have a data key generated under the key
/// `identifier` names, as KMS words that refusal — or `None` when the authorities
/// in force admit the use.
///
/// The decision KMS takes for a delivery EventBridge makes AS the target's role
/// ("for EC2 instances, Kinesis data streams, Step Functions state machines and
/// API Gateway APIs, EventBridge relies on IAM roles that you specify in the
/// `RoleARN` argument in `PutTargets`"), which is the identity the target's own
/// service encrypts the payload for. Both authorities over such a use are weighed,
/// as [`kms_authorization::role_caller_in`] carries them: the key's own policy —
/// which grants the role outright where a statement names it and delegates to the
/// role's own documents where it names the account — and the role's
/// identity-based policies, with an explicit deny in either refusing the use. The
/// use is one the target's service makes on the writer's behalf rather than one
/// this account asked KMS for directly, so it is judged as arriving THROUGH that
/// service, whose regional endpoint `via_service` is ([`via_service`]).
///
/// `reported_as` is the identity the refusal NAMES: a role is never acted as
/// directly but through a session of it
/// ([`super::delivery_session_principal`]), so the sentence names that session
/// while the decision stays the role's — the spelling a key policy's statements
/// and `aws:PrincipalArn` are written against.
///
/// `None` wherever nothing of the kind can be shown, so a delivery is never
/// withheld on a guess: an engine carrying no KMS or IAM store, a role whose
/// permissions this emulator cannot read at all ([`super::role_documents`]), an
/// identifier naming no key this Region holds, an Amazon Web Services managed key
/// (whose policy AWS manages for the service that owns it), and a key that cannot
/// be used in a cryptographic operation right now at all — that is a different
/// failure from a permission the authorities withhold, and this reports only the
/// permission.
///
/// Call it with no store of this service locked: the IAM guard is taken for the
/// read of the role's documents alone and released before the KMS one, so no two
/// stores are held at once.
pub fn role_generate_data_key_refusal(
    kms: Option<&::engine::ServiceState<KmsState>>,
    iam: Option<&::engine::ServiceState<super::IamState>>,
    region: &str,
    identifier: &str,
    role_arn: &str,
    reported_as: &str,
    via_service: &str,
) -> Option<String> {
    let (kms, iam) = (kms?, iam?);
    let caller = {
        let store = iam.lock();
        // A role the account does not hold, one carrying an attachment whose
        // document this account cannot read, and one carrying more documents than
        // the delivery gate reads are each evidence of nothing: an unread document
        // might be the one that grants the data key.
        super::role_documents(role_arn, &store)?;
        let mut caller = kms_authorization::role_caller_in(&store, role_arn);
        // Only the SENTENCE is re-spelled as the session; every spelling the
        // decision reads stays the role's.
        caller.arn = reported_as.to_string();
        caller
    };
    let store = kms.lock();
    let kms_store::KeyRef::Found(key) = store.resolve(region, identifier) else {
        return None;
    };
    if key.key_manager != kms_store::KEY_MANAGER_CUSTOMER || !key.is_usable() {
        return None;
    }
    kms_authorization::authorize_use(
        &caller,
        &store,
        region,
        key,
        kms_authorization::RequestedUse::through_service(GENERATE_DATA_KEY_OPERATION, via_service),
        // No encryption context is presented, for the reason
        // [`generate_data_key_denied`] gives.
        None,
        None,
    )
    .err()
}

/// The endpoint of the service `vendor` names in `region`, as a key policy's
/// `kms:ViaService` key spells it: `<vendor>.<region>.amazonaws.com`.
///
/// One spelling for every target kind, so the deliveries this module decides —
/// a queue's, a topic's and a data stream's — present the via-service the same
/// way.
pub fn via_service(vendor: &str, region: &str) -> String {
    format!("{vendor}.{region}.amazonaws.com")
}
