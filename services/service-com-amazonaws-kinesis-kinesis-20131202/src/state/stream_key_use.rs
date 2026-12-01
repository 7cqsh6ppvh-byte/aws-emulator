// SPDX-License-Identifier: CC0-1.0

//! Whether the CALLER of a data-plane request may USE the KMS key the stream it addresses is
//! encrypted under.
//!
//! A stream whose `EncryptionType` is `KMS` holds every record sealed under a data key the
//! service asks KMS for, so each data-plane call performs a KMS operation on that key AS THE
//! CALLER and THROUGH this service: a write that appends a record mints a data key
//! (`kms:GenerateDataKey`) and a read that serves one opens it (`kms:Decrypt`). That key is
//! therefore a SECOND authority over such a call, beside the `kinesis:<Operation>` the
//! principal has to be allowed ([`crate::service`]'s own gate) — which is why every one of
//! those operations models `KMSAccessDeniedException`, "the ciphertext references a key that
//! doesn't exist or that you don't have access to". A caller the key's authorities refuse is
//! refused the call: nothing is appended to the shard and no record is served.
//!
//! The decision is KMS's OWN ([`kms_store::authorization::authorize_use`]), made against the
//! key policy, the caller's identity-based policies and the grants KMS's and IAM's handlers
//! wrote — so this service and KMS cannot disagree about a key, and the sentence a refused
//! caller reads is the one KMS itself words for the refused use. Who the caller is comes from
//! the credential the request presents, resolved by that same module, so a session another
//! service vended is decided as the role it is of.
//!
//! An answer that is not KMS deciding the use establishes nothing, so it refuses nothing: no
//! KMS mounted beside this service, an identifier KMS resolves no key for (the absence of a
//! key is the lookup's own refusal, not a want of permission), and a key AWS manages, whose
//! policy AWS manages for the service that owns it.
//!
//! The KMS store is read with no store of THIS service locked — the caller is resolved before
//! that lock is taken, because resolving it reads the STS and IAM stores.

use ::service_com_amazonaws_kms_trentservice::state as kms_store;

/// The KMS operation a WRITE of a record to an encrypted stream performs on the stream's key:
/// the record is sealed under a data key KMS mints for it. Spelled without the `kms:`
/// namespace, which is what [`kms_store::authorization::RequestedUse`] takes.
pub const GENERATE_DATA_KEY_OPERATION: &str = "GenerateDataKey";

/// The KMS operation a READ of such a stream performs: the record is served by opening the
/// data key it was sealed under.
pub const DECRYPT_OPERATION: &str = "Decrypt";

/// Why KMS refuses `operation` on the key `key_id` names for the principal this request
/// speaks for — the sentence KMS words for that refusal — and `None` when the call may be
/// served (see the module docs for what refuses nothing).
///
/// `region` is the Region the request was signed for, which is where the stream and its key
/// live, and `key_id` the identifier the stream's encryption configuration carries, in
/// whatever form `StartStreamEncryption` was given it.
///
/// A READ of the stores: it decides, and changes nothing a later caller sees.
pub fn key_use_refusal<Eng: ::std::marker::Send + ::std::marker::Sync + 'static>(
    engine: &Eng,
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    region: &str,
    key_id: &str,
    operation: &str,
) -> Option<String> {
    let kms = kms_store::service_state(engine)?;
    // Resolved BEFORE the KMS store is locked: it reads the STS and IAM stores.
    let caller = kms_store::authorization::caller(engine, ctx);
    let store = kms.lock();
    let key = match store.resolve(region, key_id) {
        kms_store::KeyRef::Found(key) => key,
        // An identifier whose account segment is not an account id is one KMS refuses for
        // want of permission before it looks any key up, in its own wording for that.
        kms_store::KeyRef::UnauthorizedAccount => {
            return Some(kms_store::unauthorized_account_message(operation))
        }
        kms_store::KeyRef::NotFound | kms_store::KeyRef::MalformedArn => return None,
    };
    if key.key_manager != kms_store::KEY_MANAGER_CUSTOMER {
        return None;
    }
    kms_store::authorization::authorize_use(
        &caller,
        &store,
        region,
        key,
        kms_store::authorization::RequestedUse::through_service(
            operation,
            &super::via_service(region),
        ),
        // A record's data key is bound to no encryption context of this service's, so a
        // statement conditioned on one is decided against nothing.
        None,
        None,
    )
    .err()
}
