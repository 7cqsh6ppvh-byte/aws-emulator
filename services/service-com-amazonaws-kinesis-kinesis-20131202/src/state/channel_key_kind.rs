// SPDX-License-Identifier: CC0-1.0

//! Whether the KMS key a create names is a key this service can encrypt what it writes
//! UNDER at all — asked of the key's KIND, before any document about who may use it.
//!
//! A channel is encrypted with "the identifier of the customer managed Amazon Web Services
//! KMS key" (`ChannelEncryptionConfiguration$KeyId`) and delivers under it by envelope
//! encryption: it asks KMS for a data key and decrypts that data key to read the records
//! back ([`super::channel_key_access`]). Only a symmetric encryption CMK answers those two
//! operations, so a key of any other kind — an asymmetric key pair, a MAC key — is a key no
//! delivery could ever run under, whatever the key policy and the role's own policies say
//! about it. The create is therefore refused on the key's kind, before anything is
//! provisioned, rather than minting a channel that could never deliver a record.
//!
//! The kind is KMS's own statement about the key: the spec of its material and the
//! operations it may be used for (`KeyMetadata$KeySpec` and `KeyMetadata$KeyUsage`), read
//! through the ONE client every question about a key goes through ([`super::described_key`]).
//! An answer that is not KMS stating those facts establishes nothing, so it refuses nothing.

/// How a create refuses a key that is not a symmetric encryption CMK: FIXED text — it names
/// the member at fault and the one spec and usage a delivery key may carry, and nothing of
/// the request or the store.
pub const UNSUPPORTED_ENCRYPTION_KEY_KIND_MESSAGE: &str =
    "The KMS key specified in EncryptionConfiguration.KeyId must be a symmetric encryption \
     key with KeySpec SYMMETRIC_DEFAULT and key usage ENCRYPT_DECRYPT. Asymmetric and HMAC \
     keys are not supported.";

/// `true` — refuse the create — when KMS reports the key `key_id` as a key that is NOT a
/// symmetric encryption CMK, and `false` when it is one or when KMS stated nothing that
/// decides it (see the module docs).
pub async fn key_cannot_encrypt_delivery(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    key_id: &str,
) -> bool {
    match super::described_key(ctx, region, key_id).await {
        super::KeyAnswer::Described(facts) => facts.is_not_symmetric_encryption(),
        super::KeyAnswer::NoSuchKey | super::KeyAnswer::Unknown => false,
    }
}
