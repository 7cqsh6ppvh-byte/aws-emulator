// SPDX-License-Identifier: CC0-1.0

//! The KMS key a function's DURABLE configuration names: whether Lambda could encrypt an
//! execution's payload data under it, and the probe of it the account's event history
//! records.
//!
//! # The rule
//!
//! `DurableConfig$KMSKeyArn` is "an optional ARN of the Key Management Service (KMS)
//! customer managed key that is used to encrypt your durable execution's payload data,
//! including input, output, and error payloads"
//! (`smithy_query(query="doc",shape="DurableConfig",member="KMSKeyArn")`). Lambda performs
//! that encryption itself, as ENVELOPE encryption: it asks the key for a data key, seals the
//! payload under the data key, and opens the data key again whenever it reports the payload.
//! Both legs are cryptographic operations under the named key, and "you must use a symmetric
//! encryption KMS key to encrypt data keys. You cannot use an asymmetric KMS key"
//! (the key service's own `GenerateDataKey` documentation,
//! `smithy_query(query="operation",operation="GenerateDataKey",model_path="services/service-com-amazonaws-kms-trentservice/smithy-model/com-amazonaws-kms-trentservice.json")`).
//!
//! So a request that configures such a key names either a key Lambda can wrap a data key
//! with, or a key it never could:
//!
//! * a key of ANY spec other than a symmetric encryption one — an asymmetric encryption or
//!   signing key, an HMAC key, a key-agreement key — is refused where the configuration is
//!   stated ([`unsymmetric_durable_key_refusal`]), with nothing written, because the member's
//!   own `@pattern` can say only that the value is shaped like an ARN. Refusing it at
//!   configuration time is the whole point: a function left configured against such a key
//!   would fail at its first execution instead, which is a failure the caller cannot see
//!   from the call that caused it.
//! * a key it CAN use is probed with the two operations it will perform under it
//!   ([`probe_durable_key`]), and those two calls are what the account's event history
//!   records against the key.
//!
//! # Whose calls the probe is, and what the record says
//!
//! Neither probe call is one the client made: the client called Lambda, and the calls its
//! durable configuration needed were made by Lambda for it. CloudTrail records such a call
//! as a call of the service that was CALLED — `eventSource` `kms.amazonaws.com`, `eventName`
//! the key-service operation — with the CALLER's own `userIdentity` and `invokedBy` naming
//! this service, which is how a key owner auditing the key tells a call this service made
//! for a client from one the client made itself. The one builder of such a record is shared
//! ([`::service_common::on_behalf_of_calls`]); what this module states is the pair of calls,
//! the key each was made on, and the key RESOLVED for the record's `Resources`, so a lookup
//! by that key reports them.
//!
//! Both probe calls are DRY RUNS — "checks if your request will succeed"
//! (`GenerateDataKeyRequest$DryRun`) — so the probe asks whether each operation would be
//! served and performs neither: no data key is drawn, no ciphertext is opened, nothing is
//! stored, and no key material exists to be reported anywhere. A dry run is then always
//! answered by the one exception that says so, which is the class each record states it was
//! answered under even though it is the answer Lambda asked for. Nor does a dry run move the
//! key's own usage record: `GetKeyLastUsage` reports "the cryptographic operation" the key was
//! last used in, and a probe performs none.
//!
//! The probe is made against the key service's OWN key record over the shared engine: the
//! identifier resolves to a key, the key can serve a cryptographic operation, and its spec is
//! a symmetric encryption one — the three checks that service's dry-run path takes before it
//! produces anything. It is the seam Amazon SQS's own data-key leg uses
//! (`service-com-amazonaws-sqs-amazonsqs`'s `state::data_keys`), and for the same reason: a
//! call driven over a client would be recorded twice, once here and once by the serving
//! service's own wrapper, which is two events for one call.
//!
//! The key's POLICY is deliberately NOT one of those checks, and this is the one place in this
//! service where a key is used without asking it: the recorded behaviour this probe reproduces
//! is a probe of a key created with the DEFAULT key policy, which names the account root alone
//! and so names this service's principal nothing — a reading over that document would record no
//! probe for the very key AWS probes. Where a key policy IS the authority over this service's
//! use of a key, it is read ([`super::filter_criteria_key`]), because there the recorded
//! behaviour refuses.
//!
//! # What establishes nothing
//!
//! The same reading every other question this service puts to the key service takes
//! ([`super::filter_criteria_key`]): the empty identifier, which names no key rather than an
//! unusable one; an engine carrying no key service beside this one; and an identifier that
//! service holds no key for, which may name a key of another account or Region. None of
//! those refuses a configuration, and none of them is probed.

use std::time::SystemTime;

use ::service_com_amazonaws_kms_trentservice::state as kms_store;
use ::service_common::management_events::AuditedResource;
use ::service_common::on_behalf_of_calls::{
    record_on_behalf_of, CalledServiceRefusal, OnBehalfOfCall,
};

// The key an identifier NAMES, which every member of this service that carries one reads the
// same way: a configuration carrying the empty string the pattern admits names no customer
// managed key at all, so there is nothing to judge and nothing to probe.
use super::kms_key_lookup::named_key;

/// The member a refusal below names, spelled as a caller reading the model writes it: the
/// `KMSKeyArn` of the request's `DurableConfig`.
const DURABLE_KEY_MEMBER: &str = "DurableConfig.KMSKeyArn";

/// What this service was asking the key service, for the operator-visible line an emulator
/// with no key service mounted leaves behind
/// ([`super::kms_key_lookup::mounted_key_store`]).
const DURABLE_KEY_LOOKUP: &str = "what kind of key a durable configuration names";

/// The `eventSource` of the service the probe's calls are made TO, in CloudTrail's
/// `<endpoint-prefix>.amazonaws.com` form.
const KMS_EVENT_SOURCE: &str = "kms.amazonaws.com";

/// The resource type a record of a call on a KMS key names it by, in the
/// `AWS::<service>::<resource>` form CloudTrail reports in an event's `Resources`.
const KMS_KEY_RESOURCE_TYPE: &str = "AWS::KMS::Key";

/// The key-service operation that WRAPS a data key, as that service's model names it: the
/// first leg of the envelope encryption a durable payload is sealed with.
const GENERATE_DATA_KEY_OPERATION: &str = "GenerateDataKey";

/// The key-service operation that OPENS it again, which is the other leg.
const DECRYPT_OPERATION: &str = "Decrypt";

/// The data key spec Lambda would ask for: a 256-bit symmetric key, which is what a
/// symmetric encryption KMS key wraps (`GenerateDataKeyRequest$KeySpec`'s own value set is
/// `AES_128 | AES_256`).
const DATA_KEY_SPEC: &str = "AES_256";

/// The encryption algorithm the open is performed under: the default, "the only supported
/// algorithm that is valid for symmetric encryption KMS keys"
/// (`DecryptRequest$EncryptionAlgorithm`).
const ENCRYPTION_ALGORITHM_SYMMETRIC_DEFAULT: &str = "SYMMETRIC_DEFAULT";

/// The name of the encryption-context entry every call Lambda makes on a durable key is made
/// under: the FUNCTION the payload belongs to, under the key `aws:lambda:FunctionArn`.
///
/// The encryption context is "a collection of non-secret key-value pairs that represent
/// additional authenticated data" (`GenerateDataKeyRequest$EncryptionContext`), so the entry
/// binds every data key Lambda wraps under a durable key to the one function it was wrapped
/// for: a data key sealed for one function cannot be opened by presenting another's context,
/// and a key policy or a grant may be conditioned on the entry to confine the key's use to
/// one function. It is the one entry such a call carries, which is why a record of the call
/// names exactly it.
pub const DURABLE_ENCRYPTION_CONTEXT_NAME: &str = "aws:lambda:FunctionArn";

/// The exception class the key service answers a DRY RUN under: "the request was rejected
/// because the DryRun parameter was specified"
/// (`smithy_query(query="operation",operation="GenerateDataKey",model_path="services/service-com-amazonaws-kms-trentservice/smithy-model/com-amazonaws-kms-trentservice.json")`
/// binds `DryRunOperationException`). A dry run checks the request and is then ALWAYS
/// answered with it, so that class — and the sentence the key service states with it
/// ([`kms_store::DRY_RUN_MESSAGE`]) — is what the record of the probe's first leg carries,
/// even though the answer is the one Lambda asked for.
const DRY_RUN_REFUSAL_CODE: &str = "DryRunOperationException";

/// The dry-run modifier a probe of the OPEN carries: the probe presents no ciphertext, so
/// the key service is asked for the authorization check alone — "when set to
/// IGNORE_CIPHERTEXT, KMS performs only authorization validation"
/// (`smithy_query(query="doc",shape="DecryptRequest",member="DryRunModifiers",model_path="services/service-com-amazonaws-kms-trentservice/smithy-model/com-amazonaws-kms-trentservice.json")`,
/// whose `CiphertextBlob` is "required in all cases except when DryRun is true and
/// DryRunModifiers is set to IGNORE_CIPHERTEXT"). It is the one value that list admits.
const DRY_RUN_MODIFIER_IGNORE_CIPHERTEXT: &str = "IGNORE_CIPHERTEXT";

/// A cryptographic operation on a KMS key READS the key: it changes nothing the account
/// holds, which is what CloudTrail records as the event's `readOnly`.
const A_CRYPTOGRAPHIC_CALL_IS_READ_ONLY: bool = true;

/// Whether the probe's calls ask the key service to PERFORM the operation or only to say
/// whether it would succeed: only to say so — "checks if your request will succeed"
/// (`GenerateDataKeyRequest$DryRun`) — because a probe that produced a data key would leave
/// one behind for nothing.
const PROBED_AS_A_DRY_RUN: bool = true;

/// How Lambda words the refusal of a durable configuration naming a key it could not wrap a
/// data key with: the member, the value the REQUEST carried for it, the key spec the key
/// service reports the key under, and what such a configuration requires instead.
///
/// The fixed text is the class's; the variable parts are the caller's own value and the spec
/// the key service reports — never a spec this service assumes for it.
#[must_use]
pub fn unsymmetric_durable_key_message(kms_key_arn: &str, key_spec: &str) -> String {
    format!(
        "The {DURABLE_KEY_MEMBER} value {kms_key_arn} is not a symmetric key (key spec: \
         {key_spec}). Durable Functions require a symmetric KMS key."
    )
}

/// Why the key `kms_key_arn` cannot be the key a durable execution's payload data is
/// encrypted under, or `None` when nothing the key service holds says it cannot.
///
/// A key the key service reports under any spec but a symmetric ENCRYPTION one is a key no
/// data key could ever be wrapped with, so the configuration is refused with nothing written
/// (see the module docs, including every answer that establishes nothing and refuses
/// nothing). The key's STATE is deliberately no part of this, exactly as it is no part of
/// the environment key's configure-time refusal
/// ([`super::absent_environment_key_refusal`]): a disabled key becomes usable again when its
/// owner enables it, while a key of the wrong spec never does.
///
/// A READ of the key store: it decides, and writes nothing — in the key service or here.
#[must_use]
pub fn unsymmetric_durable_key_refusal<Eng: Send + Sync + 'static>(
    engine: &Eng,
    request_region: &str,
    kms_key_arn: Option<&str>,
) -> Option<String> {
    let key_arn = named_key(kms_key_arn)?;
    let key = resolved_key(engine, request_region, key_arn)?;
    (!key.symmetric_encryption)
        .then(|| unsymmetric_durable_key_message(key_arn, &key.key_spec))
}

/// Probe the key `kms_key_arn` with the two operations Lambda performs under it, and record
/// both calls in the account's event history as calls made for the caller of `ctx`.
///
/// Called by the operations that SET the key — the configuration states it, so this is where
/// Lambda finds out whether the key will serve — and by nothing that merely reports a stored
/// configuration: a read must not record calls nobody made.
///
/// Probes nothing, and records nothing, for a key the module docs record as establishing
/// nothing, and for a key that cannot serve a cryptographic operation at all: there is then
/// no successful call to record, and the record of a failed call belongs to the service that
/// refused it.
///
/// Best effort, like every recorder in this tree: an engine carrying no event history records
/// nothing and the call this probe was made for is served exactly as it would be otherwise.
pub fn probe_durable_key<Eng: Send + Sync + 'static>(
    engine: &Eng,
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    request_region: &str,
    function_arn: &str,
    kms_key_arn: Option<&str>,
    now: SystemTime,
) {
    let Some(key_arn) = named_key(kms_key_arn) else {
        return;
    };
    let Some(key) = resolved_key(engine, request_region, key_arn) else {
        return;
    };
    if !key.symmetric_encryption || !key.usable {
        return;
    }
    // The ARN the key service RESOLVED, which is the key a lookup of the key's own event
    // history names — the request may have spelled it as an id or an alias.
    let probe = ProbeRecorder {
        engine,
        ctx,
        region: request_region,
        resource: AuditedResource::new(KMS_KEY_RESOURCE_TYPE, &key.arn),
        now,
    };
    // The one entry every call on a durable key is made under, so both legs of the envelope
    // encryption present the same authenticated data (see
    // [`DURABLE_ENCRYPTION_CONTEXT_NAME`]).
    let context = ::serde_json::json!({ DURABLE_ENCRYPTION_CONTEXT_NAME: function_arn });
    probe.record(
        GENERATE_DATA_KEY_OPERATION,
        ::serde_json::json!({
            "keyId": key.arn,
            "keySpec": DATA_KEY_SPEC,
            "encryptionContext": context,
            "dryRun": PROBED_AS_A_DRY_RUN,
        }),
    );
    probe.record(
        DECRYPT_OPERATION,
        ::serde_json::json!({
            "keyId": key.arn,
            "encryptionAlgorithm": ENCRYPTION_ALGORITHM_SYMMETRIC_DEFAULT,
            "encryptionContext": context,
            "dryRun": PROBED_AS_A_DRY_RUN,
            "dryRunModifiers": [DRY_RUN_MODIFIER_IGNORE_CIPHERTEXT],
        }),
    );
}

/// The one recorder of the probe's calls: everything both legs of it share.
///
/// A value rather than a parameter list, because the two calls differ in nothing but the
/// operation and the parameters it was made with — the caller, the Region, the key they name
/// and the instant are one probe's.
struct ProbeRecorder<'a, 'ctx, Eng> {
    /// The shared engine the account's event history lives in.
    engine: &'a Eng,
    /// The request of the call the CLIENT made, which is whose identity each record names.
    ctx: &'a ::smithy_server_runtime::OperationContext<'ctx>,
    /// The Region the probe was made in, which is where the key lives.
    region: &'a str,
    /// The key the probe is on, as the record's `Resources` names it.
    resource: AuditedResource,
    /// The instant both records are filed at.
    now: SystemTime,
}

impl<Eng: Send + Sync + 'static> ProbeRecorder<'_, '_, Eng> {
    /// Record ONE call of the probe in the account's event history (see the module docs).
    fn record(&self, operation: &str, request_parameters: ::serde_json::Value) {
        record_on_behalf_of(
            self.engine,
            self.ctx.parts(),
            OnBehalfOfCall {
                event_name: operation.to_string(),
                event_source: KMS_EVENT_SOURCE.to_string(),
                invoked_by: super::filter_criteria_key::SERVICE_PRINCIPAL.to_string(),
                aws_region: self.region.to_string(),
                read_only: A_CRYPTOGRAPHIC_CALL_IS_READ_ONLY,
                request_parameters,
                // A cryptographic operation answers with key material, which no record
                // carries — and a probe that performs none answers with nothing at all.
                response_elements: None,
                resources: vec![self.resource.clone()],
                // Every leg is a DRY RUN, so the probe produces nothing at all: no data key
                // is drawn, no ciphertext is opened, and the key service answers each call
                // with the one exception a dry run is always answered with
                // ([`DRY_RUN_REFUSAL_CODE`]) — which is the answer this probe asked for and
                // what each record states as its class.
                answered_as: Some(CalledServiceRefusal {
                    code: DRY_RUN_REFUSAL_CODE.to_string(),
                    message: kms_store::DRY_RUN_MESSAGE.to_string(),
                }),
            },
            self.now,
        );
    }
}

/// The key `kms_key_arn` resolves to, as the facts a durable configuration is judged on.
///
/// Carried as owned values rather than as a borrow of the key record, so the key service's
/// guard is released before anything is decided or recorded with them.
struct DurableKey {
    /// The ARN the key service resolved the identifier to.
    arn: String,
    /// The `KeySpec` it reports the key under, which a refusal names.
    key_spec: String,
    /// Whether it is a symmetric ENCRYPTION key: the one kind a data key can be wrapped
    /// with ([`kms_store::Cmk::is_symmetric_encryption`]).
    symmetric_encryption: bool,
    /// Whether it could serve a cryptographic operation right now
    /// ([`kms_store::Cmk::is_usable`]).
    usable: bool,
}

/// The key the key service of this engine holds for `key_arn`, or `None` for every answer the
/// module docs record as establishing nothing.
fn resolved_key<Eng: Send + Sync + 'static>(
    engine: &Eng,
    request_region: &str,
    key_arn: &str,
) -> Option<DurableKey> {
    let kms = super::kms_key_lookup::mounted_key_store(engine, DURABLE_KEY_LOOKUP)?;
    // The Region the key lives in, read as this service reads every key identifier
    // ([`super::kms_key_lookup::key_region`]).
    let key_region = super::kms_key_lookup::key_region(request_region, key_arn);
    let store = kms.lock();
    let kms_store::KeyRef::Found(key) = store.resolve(key_region, key_arn) else {
        return None;
    };
    Some(DurableKey {
        arn: key.arn.clone(),
        key_spec: key.key_spec.clone(),
        symmetric_encryption: key.is_symmetric_encryption(),
        usable: key.is_usable(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: the refusal names the member, the value the request carried and the spec the key
    /// service reports — one row per key spec a key can be reported under that is not a
    /// symmetric encryption spec (source: the key service's `KeySpec` enum,
    /// `smithy_query(query="shape",shape="KeySpec")`), so no spec needs a sentence of its own.
    #[test]
    fn the_refusal_names_the_member_the_value_and_the_reported_spec() {
        let key_arn = "arn:aws:kms:eu-west-1:000000000000:key/3f2b";
        let rows = [
            "RSA_2048",
            "RSA_3072",
            "RSA_4096",
            "ECC_NIST_P256",
            "ECC_NIST_EDWARDS25519",
            "HMAC_256",
            "ML_DSA_44",
            "ML_KEM_512",
            "SM2",
        ];
        for key_spec in rows {
            let stated = unsymmetric_durable_key_message(key_arn, key_spec);
            let expected = format!(
                "The DurableConfig.KMSKeyArn value {key_arn} is not a symmetric key (key \
                 spec: {key_spec}). Durable Functions require a symmetric KMS key."
            );
            assert_eq!(
                stated, expected,
                "case {key_spec:?}: expected {expected:?}, got {stated:?}"
            );
        }
    }
}
