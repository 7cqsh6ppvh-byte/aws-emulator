// SPDX-License-Identifier: CC0-1.0

//! The KMS key a resource's storage encryption is reported under.
//!
//! `CreateDBCluster$KmsKeyId` / `CreateDBInstance$KmsKeyId`: "If you don't specify a value
//! for `KmsKeyId`, then Amazon RDS uses your default KMS key. There is a default KMS key for
//! your Amazon Web Services account. Your Amazon Web Services account has a different
//! default KMS key for each Amazon Web Services Region." So a resource created with
//! encryption turned on and no key named is encrypted under THAT key, and the identifier it
//! reports is that key's — not nothing, which would say an encrypted resource is encrypted
//! under no key at all.

use super::*;

/// The Amazon Web Services managed key an encrypted resource of this service is encrypted
/// under when the request names no `KmsKeyId`: the account's default RDS key, named by the
/// alias AWS publishes for it (`aws/rds`, the alias the KMS console and the RDS User Guide's
/// "Encrypting Amazon RDS resources" name it by).
const RDS_DEFAULT_KEY_ALIAS: &str = "alias/aws/rds";

/// The `KmsKeyId` a cluster or instance whose storage is encrypted reports when its request
/// named no key: the account's default RDS key ([`RDS_DEFAULT_KEY_ALIAS`]), resolved to the
/// key's own ARN through the ONE key resolution this crate has
/// ([`managed_master_secret::resolve_key_arn`]) — so the key the managed master user secret
/// reports and the key a cluster's storage reports are resolved, and fall back, the same way.
pub async fn default_storage_encryption_key_id(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    region: &str,
) -> String {
    managed_master_secret::resolve_key_arn(ctx, region, RDS_DEFAULT_KEY_ALIAS).await
}

/// The `KmsKeyId` a resource of this service reports for the key reference `named`: that
/// key's own ARN.
///
/// `KmsKeyId` is documented the same way wherever this service takes one — "the key ARN, key
/// ID, alias ARN, or alias name for the KMS key" — and a member that REPORTS the key
/// something is encrypted under reports the key itself, which only the key ARN names
/// unambiguously across Regions and accounts. So whichever of the four spellings a request
/// carried, the stored identifier is the ARN the reference resolves to, through the ONE key
/// resolution this crate has ([`managed_master_secret::resolve_key_arn`]) — the same way the
/// managed master user secret reports its key, and with the same fallback when KMS answers
/// nothing.
pub async fn resolved_storage_encryption_key_id(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    region: &str,
    named: &str,
) -> String {
    managed_master_secret::resolve_key_arn(ctx, region, named).await
}

/// Whether `named` is the account's default RDS key ALIAS itself: the alias name AWS
/// publishes for that key ([`RDS_DEFAULT_KEY_ALIAS`]), or a KMS ARN whose resource segment is
/// that alias — the two of the four spellings `KmsKeyId` admits that say so on their face.
fn names_rds_default_key_alias(named: &str) -> bool {
    if named == RDS_DEFAULT_KEY_ALIAS {
        return true;
    }
    let fields: Vec<&str> = named.splitn(6, ':').collect();
    matches!(
        fields.as_slice(),
        ["arn", _partition, "kms", _region, _account, resource]
            if *resource == RDS_DEFAULT_KEY_ALIAS
    )
}

/// Whether the key reference `named` names the account's DEFAULT RDS key — the Amazon Web
/// Services managed key the account's `aws/rds` alias points at
/// ([`default_storage_encryption_key_id`]) — in any of the four spellings `KmsKeyId` admits
/// ("the key ARN, key ID, alias ARN, or alias name for the KMS key").
///
/// The alias name and the alias ARN say so on their face
/// ([`names_rds_default_key_alias`]); a key ARN or a key ID is judged by what it RESOLVES to,
/// through the one key resolution this crate has ([`resolved_storage_encryption_key_id`]), so
/// a request naming that key by its own identity is judged the same as one naming it by
/// alias. A reference KMS does not resolve stands as given and so matches nothing but the
/// alias, which keeps the answer grounded in what KMS said.
pub async fn names_account_default_rds_key(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    region: &str,
    named: &str,
) -> bool {
    if names_rds_default_key_alias(named) {
        return true;
    }
    let resolved = resolved_storage_encryption_key_id(ctx, region, named).await;
    resolved == default_storage_encryption_key_id(ctx, region).await
}

/// The `KmsKeyId` to STORE for a resource created with `requested` and `storage_encrypted`.
///
/// The key the request named is resolved to its own ARN
/// ([`resolved_storage_encryption_key_id`]); a resource encrypted without one named carries
/// the account's default key ([`default_storage_encryption_key_id`]); and a resource whose
/// storage is not encrypted carries no key, because there is none encrypting it.
pub async fn storage_encryption_key_id(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    region: &str,
    requested: Option<String>,
    storage_encrypted: bool,
) -> Option<String> {
    match requested {
        Some(named) => Some(resolved_storage_encryption_key_id(ctx, region, &named).await),
        None if storage_encrypted => Some(default_storage_encryption_key_id(ctx, region).await),
        None => None,
    }
}
