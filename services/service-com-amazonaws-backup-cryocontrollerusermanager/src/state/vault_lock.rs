// SPDX-License-Identifier: CC0-1.0

//! What a VAULT-LOCK action answers once the lock it addresses has become immutable.
//!
//! # The rule this module holds
//!
//! "On and after the lock date, the Vault Lock becomes immutable and cannot be changed or
//! deleted" (model doc for `PutBackupVaultLockConfigurationInput$ChangeableForDays`), so
//! both vault-lock actions refuse an immutable lock with the modelled
//! `InvalidRequestException` and NEITHER changes the stored retention bounds. The refusal
//! states the immutability of the lock CONFIGURATION and the action that path attempted, so
//! the two paths answer two DIFFERENT sentences — a client can tell "cannot be updated" from
//! "cannot be deleted" — and each sentence is fixed in full: it names no vault, no member
//! and no value the request carried, so neither refusal discloses anything about the vault
//! it was asked about.
//!
//! Whether a lock IS immutable is the stored lock date against the clock
//! ([`super::VaultLock::is_immutable_at`]), never a fact about the call: the refusal is owed
//! at the same instant whoever asks.
//!
//! The two sentences live here, beside each other and away from either handler, so the pair
//! cannot drift into one shared sentence again.

use crate::ops::types::InvalidRequestException;

/// The sentence AWS states when a PUT of a vault-lock configuration addresses a lock that
/// is already immutable — fixed text in full, naming nothing of the request.
pub const MESSAGE_VAULT_LOCK_IMMUTABLE_FOR_UPDATE: &str =
    "Backup vault Lock configuration is immutable and cannot be updated";

/// The sentence AWS states when a DELETE of a vault-lock configuration addresses a lock that
/// is already immutable — the same condition worded for the DELETE path, so the two actions
/// are distinguishable by their message alone.
pub const MESSAGE_VAULT_LOCK_IMMUTABLE_FOR_DELETE: &str =
    "Backup vault Lock configuration is immutable and cannot be deleted";

/// The modelled refusal `PutBackupVaultLockConfiguration` answers for an immutable lock.
pub fn vault_lock_immutable_for_update() -> InvalidRequestException {
    immutable_vault_lock(MESSAGE_VAULT_LOCK_IMMUTABLE_FOR_UPDATE)
}

/// The modelled refusal `DeleteBackupVaultLockConfiguration` answers for an immutable lock.
pub fn vault_lock_immutable_for_delete() -> InvalidRequestException {
    immutable_vault_lock(MESSAGE_VAULT_LOCK_IMMUTABLE_FOR_DELETE)
}

/// The one shape both refusals take: the modelled `InvalidRequestException` carrying
/// `sentence` and nothing else. No `Code`: this condition has no observed token, as the
/// other vault-lock refusals of this service carry none either.
fn immutable_vault_lock(sentence: &str) -> InvalidRequestException {
    InvalidRequestException {
        message: Some(sentence.to_string()),
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: the two vault-lock paths state the immutability of the lock configuration with
    /// their own sentence, so neither can be mistaken for the other, and each is fixed text
    /// that names no vault.
    #[test]
    fn each_vault_lock_path_states_its_own_fixed_sentence() {
        // (the path, its refusal, the action its sentence must name)
        let rows = [
            ("the update path", vault_lock_immutable_for_update(), "updated"),
            ("the delete path", vault_lock_immutable_for_delete(), "deleted"),
        ];
        let mut stated: Vec<String> = Vec::new();
        for (case, refusal, action) in rows {
            let message = refusal.message.clone().unwrap_or_default();
            assert_eq!(
                message,
                format!("Backup vault Lock configuration is immutable and cannot be {action}"),
                "case {case:?}: expected the path's own fixed sentence, got {message:?}"
            );
            assert_eq!(
                (refusal.code.as_deref(), refusal.context.as_deref()),
                (None, None),
                "case {case:?}: the refusal states nothing beside its sentence, got {refusal:?}"
            );
            stated.push(message);
        }
        assert_ne!(
            stated[0], stated[1],
            "case \"the pair\": the update and the delete refusal must differ, got {stated:?}"
        );
    }
}
