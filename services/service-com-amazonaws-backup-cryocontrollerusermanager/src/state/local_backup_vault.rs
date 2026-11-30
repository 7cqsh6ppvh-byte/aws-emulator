// SPDX-License-Identifier: CC0-1.0

//! The local backup vault: the vault that represents, in the Amazon Web
//! Services Cloud, the backup storage of ONE backup appliance.
//!
//! # The rule this module implements
//!
//! A local backup vault is created AGAINST a backup appliance, and "each backup
//! appliance can have one local backup vault" (model doc for
//! `CreateLocalBackupVault`). The appliance a vault was created against is a
//! stored member of that vault ([`super::BackupVault::appliance_arn`]), so the
//! vault of an appliance is resolved by looking the region's vaults up by it —
//! one lookup, which is why the create that would be the appliance's second
//! vault is refused and a read reports the appliance of the vault it found.
//!
//! The appliance itself runs outside this emulator and no operation of this
//! service mints one, so the ARN a create names is RECORDED, never resolved:
//! nothing here reports that an appliance exists.

use super::{BackupVault, ComAmazonawsBackupCryocontrollerusermanagerState};
use super::VAULT_TYPE_LOCAL_BACKUP_VAULT;

impl ComAmazonawsBackupCryocontrollerusermanagerState {
    /// The local backup vault this region of the account already holds for the
    /// appliance `appliance_arn`, or `None` while the appliance has none.
    ///
    /// A vault's appliance is only ever set on a local backup vault, so the walk
    /// is held to that type as well as to the ARN: no other vault type is backed
    /// by an appliance, and none can be mistaken for the appliance's vault.
    pub fn local_vault_of_appliance(
        &self,
        region: &str,
        appliance_arn: &str,
    ) -> Option<&BackupVault> {
        self.vaults_in(region)
            .filter(|vault| vault.vault_type == VAULT_TYPE_LOCAL_BACKUP_VAULT)
            .find(|vault| vault.appliance_arn.as_deref() == Some(appliance_arn))
    }
}
