// SPDX-License-Identifier: CC0-1.0

//! How a member that NAMES an existing DB instance is read.
//!
//! The members that name a DB instance to look up take "the user-supplied instance identifier
//! or the Amazon Resource Name (ARN) of the DB instance", and "this parameter isn't
//! case-sensitive" (`DescribeDBInstancesMessage$DBInstanceIdentifier`), so both published forms
//! name one and the same instance and neither is read by spelling.
//!
//! What the ARN form names is read through the ONE RDS ARN reading this crate has
//! ([`parse_rds_resource_arn`]) rather than by taking the value's last field: an ARN carries the
//! SERVICE, the resource TYPE and the Region of the resource it names, and Amazon RDS is
//! regional, so a DB cluster's ARN, another service's ARN and an ARN of another Region each name
//! no DB instance addressable here — not the instance that happens to share the ARN's last
//! field. A value that is no ARN at all is the other published form, the identifier itself.
//!
//! The fold is for the LOOKUP only. The value the request carried is what a refusal names
//! ([`db_instance_not_found_message`]), whole and in the caller's spelling, so a caller holding
//! an ARN reads back the ARN it sent rather than a name it never wrote.
//!
//! One reader for both halves, so every operation whose member names the DB instance it reads
//! resolves the two forms the same way — the companion of [`db_cluster_lookup_identifier`] on
//! the cluster side.

use super::*;

/// The prefix every Amazon Resource Name starts with, which is what tells the ARN form of a
/// reference from the identifier form: a DB instance identifier "must contain 1 to 63 letters,
/// numbers, or hyphens" and "first character must be a letter", so no identifier can begin this
/// way.
const ARN_PREFIX: &str = "arn:";

/// The identifier the reference `named` names in `region` — folded the way the store keys one
/// ("stored as a lowercase string") — or `None` when the value names no DB instance addressable
/// in that Region at all.
///
/// A reference in the ARN form has to agree with the ARN this service MINTS for a DB instance of
/// `region` ([`DbInstanceRecord::arn`]) in everything but the identifier: same service, same `db`
/// resource type, same Region and same account. One that does not names another resource, or a
/// resource of another Region or another account, and this Region's instance of that name is not
/// it — which is also why a value whose Region field is EMPTY names nothing here, where a member
/// documented to name a resource of ANOTHER Region reads an empty Region field as the request's
/// own ([`source_db_instance_of`]): there the ARN is the only thing that can carry the Region,
/// while here the request already names it.
pub fn db_instance_lookup_identifier(named: &str, region: &str) -> Option<String> {
    if !named.starts_with(ARN_PREFIX) {
        return Some(named.to_ascii_lowercase());
    }
    let arn = parse_rds_resource_arn(named)?;
    if arn.resource_type != DB_INSTANCE_ARN_RESOURCE_TYPE
        || !arn.region.eq_ignore_ascii_case(region)
        || arn.account != emulator_server::emulator_account_id()
    {
        return None;
    }
    Some(arn.identifier.to_ascii_lowercase())
}

impl ComAmazonawsRdsAmazonrdsv19State {
    /// The DB instance `named` resolves to in `region`, or `None` when the value names none —
    /// what a request whose member NAMES a DB instance is resolved against, in either of the
    /// two forms that member publishes ([`db_instance_lookup_identifier`]).
    pub fn resolve_db_instance(&self, region: &str, named: &str) -> Option<&DbInstanceRecord> {
        let identifier = db_instance_lookup_identifier(named, region)?;
        self.db_instances.get(&(region.to_string(), identifier))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The Region every reference below is read against.
    const REGION: &str = "us-west-2";

    /// The account this emulator mints every ARN under, read from the one place it is published
    /// rather than written out, so a reference below names the account a stored instance's own
    /// ARN names.
    fn account() -> &'static str {
        emulator_server::emulator_account_id()
    }

    /// A reference in either published form is reduced to the identifier the store is keyed by,
    /// whichever case the request spelled it in.
    #[test]
    fn a_reference_in_either_form_names_the_same_identifier() {
        let account = account();
        // (case, the reference as sent)
        let rows = [
            ("a plain identifier", "emu-instance".to_string()),
            (
                "mixed case, which the member is not sensitive to",
                "EMU-Instance".to_string(),
            ),
            (
                "the ARN of the instance",
                format!("arn:aws:rds:{REGION}:{account}:db:emu-instance"),
            ),
            (
                "the ARN with its resource name in mixed case",
                format!("arn:aws:rds:{REGION}:{account}:db:EMU-Instance"),
            ),
        ];

        for (case, named) in &rows {
            let resolved = db_instance_lookup_identifier(named, REGION);
            assert_eq!(
                resolved.as_deref(),
                Some("emu-instance"),
                "case {case:?}: expected the identifier the store keys on, got {resolved:?}"
            );
        }
    }

    /// A reference that is an ARN of something else names no DB instance of this Region, however
    /// its last field reads.
    #[test]
    fn an_arn_of_another_resource_names_no_instance() {
        let account = account();
        let rows = [
            (
                "a DB cluster's ARN",
                format!("arn:aws:rds:{REGION}:{account}:cluster:emu-instance"),
            ),
            (
                "a DB snapshot's ARN",
                format!("arn:aws:rds:{REGION}:{account}:snapshot:emu-instance"),
            ),
            (
                "another service's ARN",
                format!("arn:aws:ec2:{REGION}:{account}:db:emu-instance"),
            ),
            (
                "an instance of another Region",
                format!("arn:aws:rds:eu-west-1:{account}:db:emu-instance"),
            ),
            (
                "an ARN carrying no Region at all",
                format!("arn:aws:rds::{account}:db:emu-instance"),
            ),
            (
                "an instance of another account",
                format!("arn:aws:rds:{REGION}:210987654321:db:emu-instance"),
            ),
            (
                "an ARN whose account field is no account id",
                format!("arn:aws:rds:{REGION}:not-an-account:db:emu-instance"),
            ),
            (
                "an ARN whose resource name is empty",
                format!("arn:aws:rds:{REGION}:{account}:db:"),
            ),
            (
                "a value that only starts like an ARN",
                "arn:aws:rds".to_string(),
            ),
        ];

        for (case, named) in &rows {
            let resolved = db_instance_lookup_identifier(named, REGION);
            assert_eq!(
                resolved, None,
                "case {case:?}: expected no instance to be named, got {resolved:?}"
            );
        }
    }
}
