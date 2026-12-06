// SPDX-License-Identifier: CC0-1.0

//! The customer managed KMS key a revision is encrypted under: what that key has to BE
//! before a create will store the revision, the key material a revision's code is sealed
//! with, and what the account's event history records about every call this service makes
//! on the key.
//!
//! # The rule
//!
//! `kmsKeyArn` is "the Amazon Resource Name (ARN) of the AWS Key Management Service (AWS
//! KMS) key used to encrypt the revision's code and environment variables"
//! (`smithy_query(query="doc",shape="CreateWebFunctionRevisionRequest",member="kmsKeyArn")`,
//! and the same member on `RevisionConfig`). Building a revision therefore ENCRYPTS under
//! that key, as ENVELOPE encryption: the key is asked for a data key, the revision's
//! material is sealed with it, and the data key is opened again whenever the revision's
//! code has to run. Both legs are cryptographic operations under the named key, and "you
//! must use a symmetric encryption KMS key to encrypt data keys. You cannot use an
//! asymmetric KMS key" (the key service's own `GenerateDataKey` documentation).
//!
//! So a create naming such a key names either a key this service can wrap a data key
//! with, or a key it never could. The member's `@length` and `@pattern` can say only that
//! the value is SHAPED like a key ARN, so the key itself is judged before anything is
//! stored ([`refusal`]), and the request is refused with the create's own modelled
//! `ValidationException` (HTTP 400) — the call that can still be corrected — rather than
//! accepted into a revision nothing could build or serve:
//!
//! * a key the key service holds none of, reported as that service's own sentence for an
//!   identifier naming no key;
//! * an ASYMMETRIC key, whose material is a key pair performing public-key cryptography,
//!   so no data key is ever generated under it ([`asymmetric_key_message`]). The KIND of
//!   key is judged ahead of the state it is in, because the kind is what the key IS: no
//!   state its owner could move it into would make it usable here;
//! * a key of any other kind no data key can be wrapped with — an HMAC key, a key whose
//!   usage is not encryption and decryption ([`unsymmetric_key_message`]);
//! * a key of the right kind whose own key state admits no cryptographic operation at
//!   that moment — disabled, awaiting deletion, awaiting key material — reported as the
//!   tree's one sentence for that class
//!   ([`::service_common::kms_key::key_state_sentence`]), which is refused only for as long
//!   as the key stays in it.
//!
//! The facts are the KEY SERVICE's own, read off the key record its handlers wrote over
//! the shared engine, so `CreateKey`, `DisableKey` and `ScheduleKeyDeletion` move this
//! judgement with nothing else changed and the two services cannot disagree about what a
//! key admits. An engine carrying no key service, a key of another account and a key
//! identifier that names no Region of this emulator establish nothing and refuse nothing.
//!
//! # Whose calls they are, and what the records say
//!
//! None of these calls is one the client made itself, and they do not all belong to the
//! same identity:
//!
//! * the ones that SERVE the client's own call — the `DescribeKey` that judged the key and
//!   the `GenerateDataKey` that sealed the revision's material — were made while serving
//!   it, so CloudTrail records them with the CALLER's `userIdentity` and `invokedBy`
//!   naming this service ([`::service_common::on_behalf_of_calls::record_on_behalf_of`]);
//! * the ones that are THIS SERVICE's own use of the key — the `Decrypt` that opens a
//!   revision's material so its code can run, and the dry-run `Decrypt` the create probes
//!   that very use with — belong to no principal of the account: what the key's policy has
//!   to admit for a revision to be served is a decrypt by the SERVICE, so CloudTrail
//!   records both with the service as the identity
//!   ([`::service_common::on_behalf_of_calls::record_by_service_principal`]).
//!
//! Every record names the key it was made on in its `Resources`, so a lookup by that key
//! reports them, and every one is made under the single encryption-context entry this
//! service makes every call on a revision's key under
//! ([`REVISION_ENCRYPTION_CONTEXT_NAME`]) — the entry that binds a revision's material to
//! the one revision it was sealed for, and that a key policy may be conditioned on to
//! confine the key's use to one revision.
//!
//! No record carries key material: the `responseElements` of each is null, exactly as
//! CloudTrail leaves the material of a cryptographic operation out of event history. The
//! plaintext data key is never stored either — it is drawn, used, and dropped with the
//! call it was drawn for; what a revision keeps is the SEALED copy
//! ([`SealedRevisionKey`]), which only its own key opens.
//!
//! The DRY RUN performs nothing: "checks if your request will succeed"
//! (`DecryptRequest$DryRun`), so it asks whether the open would be served and opens
//! nothing, and a dry run is then always answered by the one exception that says so —
//! which is the class its record states even though it is the answer this service asked
//! for.

use std::collections::HashMap;
use std::time::SystemTime;

use ::service_com_amazonaws_kms_trentservice::state as kms_store;
use ::service_common::management_events::{AuditedResource, ManagementEventLog};
use ::service_common::on_behalf_of_calls::{
    record_by_service_principal, record_by_service_principal_in, record_on_behalf_of,
    CalledServiceRefusal, OnBehalfOfCall, ServicePrincipalApiCall,
};

/// The name of the encryption-context entry every call this service makes on a revision's
/// key carries: the REVISION the material belongs to, under the key
/// `aws:lambda:WebFunctionRevisionArn`.
///
/// The encryption context is "a collection of non-secret key-value pairs that represent
/// additional authenticated data", so the entry binds the data key a revision's material
/// is sealed with to the one revision it was sealed for: material sealed for one revision
/// cannot be opened by presenting another's context. It is the one entry such a call
/// carries, which is why a record of the call names exactly it.
pub const REVISION_ENCRYPTION_CONTEXT_NAME: &str = "aws:lambda:WebFunctionRevisionArn";

/// The service principal this service's own calls on a revision's key are made as, and
/// the `invokedBy` of a record of a call it made for a caller: this service's endpoint
/// prefix in the `<prefix>.amazonaws.com` form CloudTrail stamps on such a record
/// (`smithy_query(query="service_info")` -> `endpointPrefix: lambda`).
pub const SERVICE_PRINCIPAL: &str = "lambda.amazonaws.com";

/// The `eventSource` of the service these calls are made TO, in that same form.
const KMS_EVENT_SOURCE: &str = "kms.amazonaws.com";

/// The resource type a record of a call on a KMS key names it by, in the
/// `AWS::<service>::<resource>` form CloudTrail reports in an event's `Resources`.
const KMS_KEY_RESOURCE_TYPE: &str = "AWS::KMS::Key";

/// The key-service operation that reports what a key IS, as that service's model names
/// it: the lookup every judgement here is made from.
const DESCRIBE_KEY_OPERATION: &str = "DescribeKey";

/// The key-service operation that WRAPS a data key: the first leg of the envelope
/// encryption a revision's material is sealed with.
const GENERATE_DATA_KEY_OPERATION: &str = "GenerateDataKey";

/// The key-service operation that OPENS it again, which is the other leg.
const DECRYPT_OPERATION: &str = "Decrypt";

/// The data key spec this service asks for: a 256-bit symmetric key, which is what a
/// symmetric encryption KMS key wraps (`GenerateDataKeyRequest$KeySpec`'s own value set is
/// `AES_128 | AES_256`).
const DATA_KEY_SPEC: &str = "AES_256";

/// How many bytes that spec is: 256 bits.
const DATA_KEY_BYTES: usize = 32;

/// The exception class the key service answers a DRY RUN under: "the request was rejected
/// because the DryRun parameter was specified", which that service's model binds to every
/// cryptographic operation taking one.
const DRY_RUN_REFUSAL_CODE: &str = "DryRunOperationException";

/// The dry-run modifier a probe of the OPEN carries: the probe presents no ciphertext, so
/// the key service is asked for the authorization check alone — "when set to
/// IGNORE_CIPHERTEXT, KMS performs only authorization validation"
/// (`DecryptRequest$DryRunModifiers`, whose `CiphertextBlob` is "required in all cases
/// except when DryRun is true and DryRunModifiers is set to IGNORE_CIPHERTEXT"). It is the
/// one value that list admits.
const DRY_RUN_MODIFIER_IGNORE_CIPHERTEXT: &str = "IGNORE_CIPHERTEXT";

/// Whether a probe asks the key service to PERFORM the operation or only to say whether it
/// would succeed: only to say so, because a probe that opened anything would need a
/// ciphertext it does not have.
const PROBED_AS_A_DRY_RUN: bool = true;

/// A cryptographic operation on a KMS key READS the key: it changes nothing the account
/// holds, which is what CloudTrail records as the event's `readOnly`. The lookup that
/// reports what a key is reads it too.
const A_KEY_CALL_IS_READ_ONLY: bool = true;

/// The key identifier a request NAMES, and `None` for a request that names no customer
/// managed key at all — an absent member, and the blank value the member's own pattern
/// admits — which is a revision encrypted under no customer managed key and has nothing to
/// judge, nothing to seal and nothing to record.
fn named_key(kms_key_arn: Option<&str>) -> Option<&str> {
    kms_key_arn
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

/// How this service words the refusal of a create whose `kmsKeyArn` names an ASYMMETRIC
/// KMS key — one whose material is a key pair, so no data key is ever wrapped with it.
///
/// FIXED text around ONE variable part: the key the request named, as the key service
/// resolved it, because that is the reference the client has to correct.
#[must_use]
pub fn asymmetric_key_message(key_arn: &str) -> String {
    format!(
        "The KMS key {key_arn} you provided is an asymmetric key. Lambda requires a symmetric \
         encryption KMS key to encrypt a revision's code and environment variables."
    )
}

/// How it words the refusal of a create whose `kmsKeyArn` names a key of any OTHER kind no
/// data key can be wrapped with: an HMAC key, a key whose usage is not encryption and
/// decryption.
///
/// Worded as the asymmetric refusal is ([`asymmetric_key_message`]) — the key, what is
/// wrong with it, then the requirement — because both refuse the same member for the same
/// reason: the key could not wrap a data key.
#[must_use]
pub fn unsymmetric_key_message(key_arn: &str) -> String {
    format!(
        "The KMS key {key_arn} you provided is not a symmetric encryption key. Lambda requires \
         a symmetric encryption KMS key to encrypt a revision's code and environment variables."
    )
}

/// The encryption context every call on the key of the revision `revision_arn` is made
/// under (see [`REVISION_ENCRYPTION_CONTEXT_NAME`]).
#[must_use]
pub fn encryption_context(revision_arn: &str) -> HashMap<String, String> {
    HashMap::from([(
        REVISION_ENCRYPTION_CONTEXT_NAME.to_string(),
        revision_arn.to_string(),
    )])
}

/// The data key one revision's material is sealed with, as the revision carries it.
///
/// It names the data key rather than holding it: the sealed copy is the copy the key
/// service answered with, which only that revision's own key opens under the context it
/// was sealed under, so a revision records which data key its code belongs to without
/// holding any usable material.
#[derive(Clone, PartialEq, Eq)]
pub struct SealedRevisionKey {
    /// The ARN of the KMS key the data key is sealed under, as the key service resolved
    /// it.
    pub key_arn: String,
    /// The revision the data key was drawn for: the value of the
    /// [`REVISION_ENCRYPTION_CONTEXT_NAME`] entry the sealed copy authenticates, which the
    /// open has to present again.
    pub revision_arn: String,
    /// The Region the key lives in, which is where the open is made and the Region the
    /// record of it is filed in.
    pub region: String,
    /// The sealed copy of the data key, as the key service answered it.
    sealed: Vec<u8>,
}

/// Written by hand rather than derived: what is diagnosable about a revision's data key is
/// which key and revision it belongs to, never the bytes of the sealed copy — a revision
/// that is printed must not print one.
impl std::fmt::Debug for SealedRevisionKey {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SealedRevisionKey")
            .field("key_arn", &self.key_arn)
            .field("revision_arn", &self.revision_arn)
            .field("region", &self.region)
            .finish_non_exhaustive()
    }
}

/// The two shared stores a revision's key leg is performed against, held so the DATA PLANE
/// can reach them: an endpoint's listener answers requests long after the call that
/// published it returned, and it is handed this service's own store alone.
///
/// Established where the data plane itself is ([`super::open_endpoint_plane`]), which is
/// the one path that has both the shared engine and this store. Empty is the answer for an
/// engine that carries neither, which performs no leg and records nothing.
#[derive(Clone, Default)]
pub struct KeyLeg {
    /// The key service's own key records, which hold the material a revision's data key is
    /// opened with.
    keys: Option<::engine::ServiceState<kms_store::ComAmazonawsKmsTrentserviceState>>,
    /// The account's management-event log, which is where CloudTrail's `LookupEvents`
    /// reads the record of the open.
    audit: Option<::engine::ServiceState<ManagementEventLog>>,
}

/// Written by hand rather than derived: a state handle is a lock, which carries no `Debug`.
/// What is diagnosable is whether the leg can be performed at all.
impl std::fmt::Debug for KeyLeg {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("KeyLeg")
            .field("keys", &self.keys.is_some())
            .field("audit", &self.audit.is_some())
            .finish()
    }
}

impl KeyLeg {
    /// The leg as the shared engine `engine` carries it.
    #[must_use]
    pub fn of<Eng: Send + Sync + 'static>(engine: &Eng) -> Self {
        Self {
            keys: kms_store::service_state(engine),
            audit: ::service_common::on_behalf_of_calls::management_event_log(engine),
        }
    }

    /// Establish this leg from `engine` unless it is established already.
    ///
    /// Idempotent and never re-established: the stores of one engine do not move, so the
    /// first endpoint published on it states them for every request any endpoint of it
    /// serves afterwards.
    pub fn establish<Eng: Send + Sync + 'static>(&mut self, engine: &Eng) {
        if self.keys.is_none() && self.audit.is_none() {
            *self = Self::of(engine);
        }
    }
}

/// What the key service states about the key a create named: the facts a revision's
/// configuration is judged on.
///
/// Carried as owned values rather than as a borrow of the key record, so that service's
/// guard is released before anything is decided or recorded with them.
struct DescribedRevisionKey {
    /// The ARN the key service resolved the identifier to, which every refusal and every
    /// record names.
    arn: String,
    /// The `KeyState` it reports the key in, which a refusal of an unusable key names.
    key_state: String,
    /// Whether its material is a key PAIR.
    asymmetric: bool,
    /// Whether it is a symmetric ENCRYPTION key: the one kind a data key can be wrapped
    /// with.
    symmetric_encryption: bool,
    /// Whether it could serve a cryptographic operation right now.
    usable: bool,
}

/// The Region the key `identifier` lives in: the one its own ARN names, read as a Region
/// LABEL, and the Region the request was signed for where the identifier carries none.
///
/// `None` where the identifier names no key of this emulator to ask about at all: a key of
/// another account, which is not this emulator's to judge, and a Region field that would
/// name something other than a Region.
fn key_region<'value>(request_region: &'value str, identifier: &'value str) -> Option<&'value str> {
    let Some(arn) = ::service_common::arn::parse(identifier) else {
        return Some(request_region);
    };
    if !arn.account.is_empty() && arn.account != ::engine::emulator_account_id() {
        return None;
    }
    if arn.region.is_empty() {
        return Some(request_region);
    }
    ::service_common::arn::region_label(arn.region)
}

/// Why the key `kms_key_arn` names cannot be the key a revision's code and environment
/// variables are encrypted under, or `None` when nothing the key service holds says it
/// cannot (see the module docs for every answer that establishes nothing).
///
/// The lookup this judgement is made from is a call this service made for the caller of
/// `ctx`, so it is recorded as one whenever the key service RESOLVED a key: the caller's
/// own identity with `invokedBy` naming this service. A lookup that resolved nothing is no
/// such record — the refusal is relayed to the caller instead, and the record of a failed
/// call belongs to the service that refused it.
///
/// `request_region` is the Region the call was signed for; a key named by an ARN is
/// resolved in the Region that ARN names.
///
/// It changes nothing the key service or this service holds: the one thing it writes is the
/// account's record of the lookup it made, which is the record of a call that happened
/// rather than a change to any resource.
pub fn refusal<Eng: Send + Sync + 'static>(
    engine: &Eng,
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    request_region: &str,
    kms_key_arn: Option<&str>,
    now: SystemTime,
) -> Option<String> {
    let identifier = named_key(kms_key_arn)?;
    let region = key_region(request_region, identifier)?;
    let keys = kms_store::service_state(engine)?;
    let described = {
        let store = keys.lock();
        match store.resolve(region, identifier) {
            kms_store::KeyRef::Found(key) => Ok(DescribedRevisionKey {
                arn: key.arn.clone(),
                key_state: key.reported_key_state().to_string(),
                asymmetric: key.is_asymmetric(),
                symmetric_encryption: key.is_symmetric_encryption(),
                usable: key.is_usable(),
            }),
            // The key service answered for no key, and the caller is told what it
            // answered: a reference this account and Region holds no key for.
            kms_store::KeyRef::NotFound => {
                Err(Some(kms_store::key_not_found_message(region, identifier)))
            }
            // A value that is not a well-formed KMS key ARN at all, which this member's own
            // pattern already excludes — relayed as that service words it, for the request
            // that reaches here anyway.
            kms_store::KeyRef::MalformedArn => {
                Err(Some(kms_store::invalid_arn_message(identifier)))
            }
            // An ARN whose account-id segment is no account id: the key service reports
            // nothing about the resource, so there is nothing of its own to carry.
            kms_store::KeyRef::UnauthorizedAccount => Err(None),
        }
    };
    let described = match described {
        Ok(described) => described,
        Err(refused) => return refused,
    };
    // The lookup that just resolved the key, recorded as the call it was: made on this
    // caller's behalf, naming the key the key service answered for.
    record_on_behalf_of(
        engine,
        ctx.parts(),
        OnBehalfOfCall {
            event_name: DESCRIBE_KEY_OPERATION.to_string(),
            event_source: KMS_EVENT_SOURCE.to_string(),
            invoked_by: SERVICE_PRINCIPAL.to_string(),
            aws_region: region.to_string(),
            read_only: A_KEY_CALL_IS_READ_ONLY,
            request_parameters: ::serde_json::json!({ "keyId": identifier }),
            // The metadata the lookup answered with describes the key rather than the
            // revision being created, and CloudTrail's record of such a call carries none
            // of it.
            response_elements: None,
            resources: vec![AuditedResource::new(KMS_KEY_RESOURCE_TYPE, &described.arn)],
            // The lookup was SERVED: the key service resolved the key and stated its facts.
            answered_as: None,
        },
        now,
    );
    if described.asymmetric {
        return Some(asymmetric_key_message(&described.arn));
    }
    if !described.symmetric_encryption {
        return Some(unsymmetric_key_message(&described.arn));
    }
    (!described.usable).then(|| {
        ::service_common::kms_key::key_state_sentence(&described.arn, &described.key_state)
    })
}

/// Seal the material of the revision `revision_arn` under the key `kms_key_arn` names, and
/// answer the sealed data key the revision keeps.
///
/// Two calls on the key, and they belong to two identities (see the module docs): the
/// `GenerateDataKey` that draws and seals the data key is made while serving the caller of
/// `ctx`, so it is recorded as that caller's own, while the dry-run `Decrypt` asks whether
/// THIS SERVICE will be able to open the material again when a request has to run the
/// revision's code — a use of the key by the service itself, which is what the key's own
/// policy has to admit — so it is recorded as the service principal's. The probe is what
/// tells a client at CREATE time that a revision's code could not be served, rather than
/// leaving it to surface on the first request.
///
/// `None` for a create that names no customer managed key, for every answer the module
/// docs record as establishing nothing, and for a key that cannot wrap a data key — the
/// create is refused on the last of those before this runs ([`refusal`]), so nothing here
/// decides anything.
pub fn seal_revision_material<Eng: Send + Sync + 'static>(
    engine: &Eng,
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    request_region: &str,
    revision_arn: &str,
    kms_key_arn: Option<&str>,
    now: SystemTime,
) -> Option<SealedRevisionKey> {
    let identifier = named_key(kms_key_arn)?;
    let region = key_region(request_region, identifier)?;
    let keys = kms_store::service_state(engine)?;
    let context = encryption_context(revision_arn);
    // The data key is drawn and sealed by the KEY SERVICE's own material — the same
    // material a `kms:GenerateDataKey` call would draw it from and seal it under — so the
    // sealed copy is one that service's `Decrypt` opens. Its guard is released before
    // anything is recorded with the result.
    let drawn = {
        let store = keys.lock();
        let kms_store::KeyRef::Found(key) = store.resolve(region, identifier) else {
            return None;
        };
        if !key.is_symmetric_encryption() || !key.is_usable() {
            return None;
        }
        let arn = key.arn.clone();
        let sealed = kms_store::random_bytes(DATA_KEY_BYTES)
            .and_then(|plaintext| kms_store::seal(key, &plaintext, Some(&context)))?;
        SealedRevisionKey {
            key_arn: arn,
            revision_arn: revision_arn.to_string(),
            region: region.to_string(),
            sealed,
        }
    };
    let resource = AuditedResource::new(KMS_KEY_RESOURCE_TYPE, &drawn.key_arn);
    let context_parameter = ::serde_json::json!({ REVISION_ENCRYPTION_CONTEXT_NAME: revision_arn });
    record_on_behalf_of(
        engine,
        ctx.parts(),
        OnBehalfOfCall {
            event_name: GENERATE_DATA_KEY_OPERATION.to_string(),
            event_source: KMS_EVENT_SOURCE.to_string(),
            invoked_by: SERVICE_PRINCIPAL.to_string(),
            aws_region: drawn.region.clone(),
            read_only: A_KEY_CALL_IS_READ_ONLY,
            request_parameters: ::serde_json::json!({
                "keyId": drawn.key_arn,
                "keySpec": DATA_KEY_SPEC,
                "encryptionContext": context_parameter,
            }),
            // The answer is a data key, whose two copies no record carries.
            response_elements: None,
            resources: vec![resource.clone()],
            answered_as: None,
        },
        now,
    );
    record_by_service_principal(
        engine,
        ServicePrincipalApiCall {
            event_name: DECRYPT_OPERATION.to_string(),
            event_source: KMS_EVENT_SOURCE.to_string(),
            principal: SERVICE_PRINCIPAL.to_string(),
            aws_region: drawn.region.clone(),
            read_only: A_KEY_CALL_IS_READ_ONLY,
            request_parameters: ::serde_json::json!({
                "keyId": drawn.key_arn,
                "encryptionAlgorithm": kms_store::ENCRYPTION_ALGORITHM_SYMMETRIC_DEFAULT,
                "encryptionContext": context_parameter,
                "dryRun": PROBED_AS_A_DRY_RUN,
                "dryRunModifiers": [DRY_RUN_MODIFIER_IGNORE_CIPHERTEXT],
            }),
            response_elements: None,
            resources: vec![resource],
            // A dry run opens nothing and is always answered by the one exception that
            // says so, which is the answer this probe asked for.
            answered_as: Some(CalledServiceRefusal {
                code: DRY_RUN_REFUSAL_CODE.to_string(),
                message: kms_store::DRY_RUN_MESSAGE.to_string(),
            }),
        },
        now,
    );
    Some(drawn)
}

/// Open the material of the revision `sealed` belongs to, so its code can be run, and
/// record the `Decrypt` it is.
///
/// `true` when the material was opened — and for a `leg` that carries no key service at
/// all, which establishes nothing about the revision's key and leaves the endpoint serving
/// exactly as it would otherwise. `false` when the key service holds the revision's key no
/// more, or its material no longer opens the sealed copy under the revision's own
/// encryption context: the revision's code cannot be made available, which is what the
/// endpoint then answers.
///
/// The call is this service's OWN — made for a revision of the account, not for a request
/// any principal of it made — so the record names the service as the identity (see the
/// module docs). It is made per execution environment, which is per request here: a run of
/// a revision's code holds no state from the run before it, so each one opens the material
/// it is about to run.
pub fn open_revision_material(leg: &KeyLeg, sealed: &SealedRevisionKey, now: SystemTime) -> bool {
    let Some(keys) = &leg.keys else {
        return true;
    };
    let context = encryption_context(&sealed.revision_arn);
    let opened = {
        let store = keys.lock();
        let kms_store::KeyRef::Found(key) = store.resolve(&sealed.region, &sealed.key_arn) else {
            return false;
        };
        kms_store::parse_envelope(&sealed.sealed)
            .and_then(|envelope| kms_store::unseal(key, &envelope, Some(&context)))
            .is_some()
    };
    if !opened {
        return false;
    }
    let Some(audit) = &leg.audit else {
        return true;
    };
    record_by_service_principal_in(
        audit,
        ServicePrincipalApiCall {
            event_name: DECRYPT_OPERATION.to_string(),
            event_source: KMS_EVENT_SOURCE.to_string(),
            principal: SERVICE_PRINCIPAL.to_string(),
            aws_region: sealed.region.clone(),
            read_only: A_KEY_CALL_IS_READ_ONLY,
            request_parameters: ::serde_json::json!({
                "keyId": sealed.key_arn,
                "encryptionAlgorithm": kms_store::ENCRYPTION_ALGORITHM_SYMMETRIC_DEFAULT,
                "encryptionContext": {
                    REVISION_ENCRYPTION_CONTEXT_NAME: sealed.revision_arn,
                },
            }),
            // The answer is the plaintext data key, which no record carries.
            response_elements: None,
            resources: vec![AuditedResource::new(
                KMS_KEY_RESOURCE_TYPE,
                &sealed.key_arn,
            )],
            // The open was SERVED: the material was recovered.
            answered_as: None,
        },
        now,
    );
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: a refusal of this member names the key the key service resolved and what
    /// about that key makes it unusable for encrypting a revision, and nothing of the
    /// request besides.
    ///
    /// The rows differ along WHICH refusal is worded: the KIND of key is this service's own
    /// sentence, while the key's STATE is reported as the tree's one sentence for that
    /// class, over the `KeyState` values the key service reports (source: that service's
    /// `KeyState` enum, `smithy_query(query="shape",shape="KeyState")`), so no one state has
    /// a sentence of its own.
    #[test]
    fn each_refusal_names_the_resolved_key_and_what_is_wrong_with_it() {
        let key_arn = "arn:aws:kms:eu-west-1:000000000000:key/3f2b8c1d-1111-2222-3333-444455556666";
        let asymmetric = asymmetric_key_message(key_arn);
        assert_eq!(
            asymmetric,
            format!(
                "The KMS key {key_arn} you provided is an asymmetric key. Lambda requires a \
                 symmetric encryption KMS key to encrypt a revision's code and environment \
                 variables."
            ),
            "case the asymmetric refusal: got {asymmetric:?}"
        );
        let unsymmetric = unsymmetric_key_message(key_arn);
        assert!(
            unsymmetric.contains(key_arn) && unsymmetric.contains("not a symmetric encryption"),
            "case the unsymmetric refusal: expected it to name the key and the kind, got \
             {unsymmetric:?}"
        );
        for (key_state, prose) in [
            ("Disabled", "disabled"),
            ("PendingDeletion", "pending deletion"),
            ("PendingImport", "pending import"),
            ("Creating", "creating"),
            ("Unavailable", "unavailable"),
            ("PendingReplicaDeletion", "pending replica deletion"),
        ] {
            let stated = ::service_common::kms_key::key_state_sentence(key_arn, key_state);
            let expected = format!("{key_arn} is {prose}.");
            assert_eq!(
                stated, expected,
                "case the key state {key_state:?}: expected {expected:?}, got {stated:?}"
            );
        }
    }

    /// RULE: a key named by an ARN is resolved in the Region THAT ARN names; one named
    /// without a Region is resolved where the call was signed; and a key of another
    /// account is not this emulator's to judge at all.
    ///
    /// The rows differ along which Region the identifier carries and whose account it
    /// names.
    #[test]
    fn a_key_is_resolved_in_the_region_its_own_arn_names() {
        let account = ::engine::emulator_account_id();
        let id = "3f2b8c1d-1111-2222-3333-444455556666";
        let rows: Vec<(&str, String, Option<&str>)> = vec![
            (
                "an ARN of this account naming another Region",
                format!("arn:aws:kms:eu-west-1:{account}:key/{id}"),
                Some("eu-west-1"),
            ),
            (
                "an ARN of this account naming the signing Region",
                format!("arn:aws:kms:us-east-1:{account}:key/{id}"),
                Some("us-east-1"),
            ),
            (
                "an ARN of another account",
                format!("arn:aws:kms:eu-west-1:999999999999:key/{id}"),
                None,
            ),
            (
                "an ARN whose Region field is no Region label",
                format!("arn:aws:kms:not a region:{account}:key/{id}"),
                None,
            ),
            ("a bare key id, which carries no Region", id.to_string(), Some("us-east-1")),
        ];
        for (case, identifier, expected) in rows {
            let resolved = key_region("us-east-1", &identifier);
            assert_eq!(
                resolved, expected,
                "case {case:?}: expected {expected:?}, got {resolved:?}"
            );
        }
    }

    /// RULE: a request that names no customer managed key has nothing to judge — an absent
    /// member and the blank value the member's pattern admits alike.
    #[test]
    fn a_request_naming_no_key_names_nothing_to_judge() {
        for (case, value) in [
            ("an absent member", None),
            ("the empty value", Some("")),
            ("a value of blanks", Some("   ")),
        ] {
            assert!(
                named_key(value).is_none(),
                "case {case:?}: expected no key to judge, got {:?}",
                named_key(value)
            );
        }
        let arn = "arn:aws:kms:us-east-1:000000000000:key/3f2b";
        assert_eq!(
            named_key(Some(arn)),
            Some(arn),
            "case a stated key: expected the identifier itself"
        );
    }
}
