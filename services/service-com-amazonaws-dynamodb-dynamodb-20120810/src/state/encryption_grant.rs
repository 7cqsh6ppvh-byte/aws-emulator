// SPDX-License-Identifier: CC0-1.0

//! The KMS grant a table encrypted with a KMS key holds on that key — the ONE statement of
//! that rule, so every call that leaves a table encrypted (or stops it being) records the
//! same thing in KMS.
//!
//! A table whose `SSESpecification` enables server-side encryption has its items encrypted
//! under a KMS key of the ACCOUNT ([`super::encryption`]), and this service does not use
//! that key as the caller that named it: it asks the key for the data key the table's items
//! are encrypted under, and asks it again to decrypt that data key on every later read, long
//! after the creating call has returned. The service therefore needs a permission on the key
//! that KMS itself holds, and the instrument KMS has for that is a GRANT — "a policy
//! instrument that allows Amazon Web Services principals to use KMS keys in cryptographic
//! operations"
//! (`smithy_query(query="doc",shape="CreateGrant",model_path="services/service-com-amazonaws-kms-trentservice/smithy-model/com-amazonaws-kms-trentservice.json")`)
//! — which is why the grant is the only observable binding of a table to its key: it is what
//! `kms:ListGrants` reports, what an audit of a key reads its dependants from, and what a
//! client revokes to take the key away from the table.
//!
//! So the grant follows the table's encryption:
//!
//! * a table encrypted under a KMS key holds exactly ONE grant on that key, whichever call
//!   left it so — the create, the import, the restore that asked for it, or the update that
//!   enabled it;
//! * a table whose encryption names ANOTHER key holds its grant there instead, and the grant
//!   on the key it no longer uses is retired;
//! * a table encrypted with the Amazon Web Services owned key, and a table that is going,
//!   hold none.
//!
//! WHO the grant is for is this service itself, under its service principal
//! ([`SERVICE_PRINCIPAL`]), which is also the retiring principal so the service can give the
//! permission back when the table stops using the key. WHAT it permits is what the service
//! does with the key for that table and nothing more ([`GRANT_OPERATIONS`]), and WHICH data
//! it permits it for is the one table: the grant carries an encryption-context constraint
//! naming the table ([`table_encryption_context`]), so the permission reaches the data keys of
//! THAT table only — "these encryption context constraints allow the permissions in the grant
//! only when the encryption context in the request matches … or includes … the encryption
//! context specified in the constraint"
//! (`smithy_query(query="doc",shape="CreateGrantRequest",member="Constraints",model_path="services/service-com-amazonaws-kms-trentservice/smithy-model/com-amazonaws-kms-trentservice.json")`).
//!
//! The grant is written in the KMS service's own store, reached through the SAME shared engine
//! this service's handlers reach their own store through — the store `kms:CreateGrant` writes
//! and `kms:ListGrants`, `kms:ListRetirableGrants` and `kms:RevokeGrant` report and move — the
//! way [`super::encryption`] resolves the key itself. An engine handing out no KMS store
//! records nothing: there is no KMS to hold a grant, and the table is created either way.
//!
//! LOCKING: this takes the KMS store's guard, and is called with this service's own released.
//! No KMS operation reads this service's store, so the two can never be taken in opposite
//! orders, and the work done under both is one lookup and one write.

use std::collections::HashMap;
use std::time::SystemTime;

use ::service_com_amazonaws_kms_trentservice::ops::types::GrantConstraints;
use ::service_com_amazonaws_kms_trentservice::state as kms_store;

use super::TableEncryption;

/// The principal the grant is for: this service, named by its own service principal.
///
/// A service principal is `<service>.amazonaws.com`, and this service's is the GLOBAL form —
/// the form the recorded grant on a table's key carries — rather than a regional one: a table
/// and its key are both regional, but the principal the permission is held by is the service
/// itself.
pub const SERVICE_PRINCIPAL: &str = "dynamodb.amazonaws.com";

/// The encryption-context key that names the TABLE whose data keys this service asks the key
/// for, and so the key of the `EncryptionContextSubset` constraint that scopes the grant to
/// one table: the table's own name, which is what identifies a table within an account and a
/// Region.
///
/// The pair is the encryption context DynamoDB passes KMS for that table's data keys, as the
/// recorded constraint of such a grant carries it, alongside the account the table belongs to
/// ([`SUBSCRIBER_CONTEXT_KEY`]) — together they name one table of one account, which is what
/// makes the permission reach that table's data and nothing else.
pub const TABLE_CONTEXT_KEY: &str = "aws:dynamodb:tableName";

/// The encryption-context key that names the ACCOUNT the table belongs to, the other half of
/// that context ([`TABLE_CONTEXT_KEY`]): a table name identifies a table within one account,
/// so the context states which account's table the data keys belong to.
pub const SUBSCRIBER_CONTEXT_KEY: &str = "aws:dynamodb:subscriberId";

/// The encryption context the data keys of the table `name` carry, which is what the grant's
/// `EncryptionContextSubset` constraint is written against ([`TABLE_CONTEXT_KEY`],
/// [`SUBSCRIBER_CONTEXT_KEY`]).
///
/// One builder, read by the write that takes the grant and by the reader that recognises a
/// grant this service already holds ([`grants_this_table`]), so the two cannot disagree.
pub fn table_encryption_context(name: &str) -> HashMap<String, String> {
    // The Region is no part of the context: a KMS key is regional, so a grant on it already
    // belongs to one Region, and what remains to be said is whose table it is and which one.
    HashMap::from([
        (TABLE_CONTEXT_KEY.to_string(), name.to_string()),
        (
            SUBSCRIBER_CONTEXT_KEY.to_string(),
            ::engine::emulator_account_id().to_string(),
        ),
    ])
}

/// What the grant permits, which is what the service does with the key for an encrypted
/// table: it asks the key for the data key the table's items are encrypted under
/// (`GenerateDataKey`), asks the key to decrypt that data key whenever they are read
/// (`Decrypt`), and reads the key's own metadata to tell whether it can still be used at all
/// (`DescribeKey`, which is the read every request on such a table makes,
/// [`super::check_table_key_accessible`]).
///
/// Nothing wider: a grant is a permission on a customer's key, so it names the operations the
/// table's items need and leaves every other one to the key's policy. Each is a value of the
/// KMS model's `GrantOperation` enum
/// (`smithy_query(query="shape",shape="GrantOperation",model_path="services/service-com-amazonaws-kms-trentservice/smithy-model/com-amazonaws-kms-trentservice.json")`),
/// and an operation the key cannot perform is left out ([`permitted_operations`]) — "the
/// operation must be supported on the KMS key"
/// (`smithy_query(query="doc",shape="CreateGrantRequest",member="Operations",model_path="services/service-com-amazonaws-kms-trentservice/smithy-model/com-amazonaws-kms-trentservice.json")`).
pub const GRANT_OPERATIONS: &[&str] = &["Decrypt", "DescribeKey", "GenerateDataKey"];

/// Bring the grants KMS holds for the table `name` of `region` into line with the
/// `encryption` that table HOLDS after the call: one grant on the key its items are encrypted
/// under, and none anywhere else.
///
/// `encryption` is the record the table carries — `None` for a table encrypted with the
/// Amazon Web Services owned key, which names no key of the account's, and for a table that
/// is going, whose permission on the key goes with it.
///
/// Idempotent: a call that leaves the table encrypted under the key it was already encrypted
/// under keeps the grant it already holds rather than taking a second one, so no sequence of
/// updates grows the key's grants.
pub fn settle_table_grant<Eng: Send + Sync + 'static>(
    engine: &Eng,
    region: &str,
    name: &str,
    encryption: Option<&TableEncryption>,
) {
    let Some(state) = kms_store::service_state(engine) else {
        return;
    };
    let mut keys = state.lock();

    // The key the table's items are encrypted under, as KMS answers for it. The record
    // carries the key ARN KMS itself resolved the request's identifier to
    // ([`super::resolve_sse_key`]), so this is a lookup of that key and never a second
    // reading of what the request said.
    let encrypting = match encryption {
        None => None,
        Some(encryption) => match keys.resolve(region, &encryption.key_arn) {
            kms_store::KeyRef::Found(key) => Some(GrantedKey {
                key_id: key.key_id.clone(),
                key_arn: key.arn.clone(),
                operations: permitted_operations(key),
            }),
            // KMS answers for no such key — one a client deleted after the table was
            // encrypted with it — so nothing is known about the table's key and nothing is
            // changed: a permission nobody asked about is not taken away.
            _ => return,
        },
    };

    // What this table already holds. A grant is recognised by what it SAYS — this service's
    // principal, constrained to this table — rather than by an id this service would have to
    // remember, so one table holds one grant whichever call took it, and a grant a client
    // revoked stays revoked.
    let held: Vec<(String, String)> = keys
        .grants_in(region)
        .into_iter()
        .filter(|grant| grants_this_table(grant, name))
        .map(|grant| (grant.grant_id.clone(), grant.key_id.clone()))
        .collect();
    let mut on_the_live_key = false;
    for (grant_id, key_id) in held {
        if encrypting.as_ref().is_some_and(|key| key.key_id == key_id) {
            on_the_live_key = true;
        } else {
            // The table's items are no longer encrypted under this key — the encryption was
            // moved to another key or switched off, or the table is going — so the permission
            // it gave the service goes back.
            keys.remove_grant(region, &grant_id);
        }
    }

    let Some(key) = encrypting else {
        return;
    };
    if on_the_live_key {
        return;
    }
    // The KMS store is bounded, by the same bounds its own `CreateGrant` keeps: past them no
    // grant is written, exactly as that operation writes none.
    if !keys.has_room_for_another_grant()
        || keys.grants_for_key(region, &key.key_id).len() >= kms_store::MAX_GRANTS_PER_KEY
    {
        return;
    }
    // A grant id is drawn from the OS CSPRNG, as every KMS grant id is; a platform that
    // refuses entropy leaves no grant rather than a predictable id.
    let Some(grant_id) = kms_store::mint_grant_id() else {
        return;
    };
    keys.insert_grant(kms_store::Grant {
        grant_id,
        key_id: key.key_id,
        key_arn: key.key_arn,
        region: region.to_string(),
        issuing_account: kms_store::issuing_account_arn(),
        // "If a name was provided in the CreateGrant request, that name is returned.
        // Otherwise this value is null"
        // (`smithy_query(query="doc",shape="GrantListEntry",member="Name")`): no request made
        // this grant, so it carries no name.
        name: None,
        creation_date: SystemTime::now(),
        grantee_principal: Some(SERVICE_PRINCIPAL.to_string()),
        grantee_service_principal: None,
        retiring_principal: Some(SERVICE_PRINCIPAL.to_string()),
        retiring_service_principal: None,
        operations: key.operations,
        constraints: Some(GrantConstraints {
            encryption_context_subset: Some(table_encryption_context(name)),
            ..GrantConstraints::default()
        }),
    });
}

/// [`settle_table_grant`] for the table `name` in every Region of `settlements`, each against
/// the encryption that Region's own table holds.
///
/// A replication group's members are regional tables with regional keys: each holds its own
/// grant, on the key of its own Region. Taking them together is what makes one update of a
/// global table leave every member's permission in line with what that member is encrypted
/// under.
pub fn settle_table_grants<Eng: Send + Sync + 'static>(
    engine: &Eng,
    settlements: &[(String, Option<TableEncryption>)],
    name: &str,
) {
    for (region, encryption) in settlements {
        settle_table_grant(engine, region, name, encryption.as_ref());
    }
}

/// Which tables named `name` a grant settlement has to cover, and the encryption each one
/// HOLDS: the table of `region` the request was made against, and the regional table of every
/// other Region of its replication group.
///
/// Read from the store while it is locked, so what the grants are brought into line with is
/// the state the call left behind rather than anything read again afterwards. A Region of the
/// group that holds no table under this name contributes nothing.
pub fn group_settlements(
    store: &super::ComAmazonawsDynamodbDynamodb20120810State,
    region: &str,
    name: &str,
) -> Vec<(String, Option<TableEncryption>)> {
    let mut regions: Vec<String> = store.group_regions(name);
    if !regions.iter().any(|held| held == region) {
        regions.push(region.to_string());
    }
    regions.sort();
    regions.dedup();
    regions
        .into_iter()
        .filter_map(|table_region| {
            let encryption = store
                .table(&table_region, name)
                .ok()
                .map(|table| table.encryption.clone())?;
            Some((table_region, encryption))
        })
        .collect()
}

/// The key a table's items are encrypted under, as KMS answered for it.
struct GrantedKey {
    /// The key id of the KMS key, which is what a grant records: a grant names the key it
    /// RESOLVED to, so repointing an alias moves no grant.
    key_id: String,
    /// That key's ARN, which is what a grant reader reports the grant's key as.
    key_arn: String,
    /// The operations this key can carry of the ones the table's items need
    /// ([`permitted_operations`]).
    operations: Vec<String>,
}

/// The [`GRANT_OPERATIONS`] the key `key` supports, read with KMS's own rule for what a grant
/// on a key may permit (`service_com_amazonaws_kms_trentservice::state::grant_operation_refusal`)
/// rather than a second account of key material here — "you cannot create a grant … for an
/// asymmetric KMS key that allows the GenerateDataKey operation" — so an operation the key
/// cannot perform is one no grant on it carries.
fn permitted_operations(key: &kms_store::Cmk) -> Vec<String> {
    GRANT_OPERATIONS
        .iter()
        .filter(|operation| kms_store::grant_operation_refusal(key, operation).is_none())
        .map(|operation| (*operation).to_string())
        .collect()
}

/// Whether `grant` is the grant this service holds for the table `name`: one for this
/// service's principal, constrained to that table's data ([`table_encryption_context`]).
fn grants_this_table(grant: &kms_store::Grant, name: &str) -> bool {
    grant.grantee_identity() == Some(SERVICE_PRINCIPAL)
        && grant
            .constraints
            .as_ref()
            .and_then(|constraints| constraints.encryption_context_subset.as_ref())
            == Some(&table_encryption_context(name))
}
