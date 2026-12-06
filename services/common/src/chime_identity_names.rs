// SPDX-License-Identifier: CC0-1.0

//! The IDENTITY directory the Amazon Chime SDK family shares: every app instance identity
//! — an `AppInstanceUser` or an `AppInstanceBot` — this emulator registered, keyed by that
//! identity's ARN, with the name it was registered under when it carries one.
//!
//! An identity is a resource of ONE service — Chime SDK Identity registers it, names it,
//! renames it and deletes it — while it is RESOLVED by another: every participant
//! Chime SDK Messaging puts on the wire (a channel's creator, a message's sender, a
//! channel member, a banned member, a moderator, the member that invited another) is an
//! `Identity` of an ARN *and* the name the identity it names carries, and a request that
//! asks the messaging service to admit an identity has to be answered against the
//! identities that exist. The messaging service cannot read the identity service's own
//! store, because the engine keys state by TYPE, so the identity service PUBLISHES each
//! identity here and the messaging service reads it. Without that hand-off a participant's
//! name is unobservable through the messaging API, and an identity nothing ever created is
//! indistinguishable from one that exists, even though the caller registered it through
//! the same emulator.
//!
//! An identity's NAME is optional — an `AppInstanceBot` may be created without one — so a
//! held entry carries `Some(name)` or no name at all, and the two questions a reader asks
//! are separate: [`ChimeIdentityNameDirectory::holds`] answers whether the identity exists
//! here, and [`ChimeIdentityNameDirectory::name_of`] answers what it is called.
//!
//! One directory under ONE shared type, for the same reason as the family's other two
//! ([`crate::chime_app_instance_admins`], [`crate::chime_tags`]): a copy inside either
//! service's own state struct would be invisible to the other, and the two would disagree
//! about what an identity is called.
//!
//! Nothing here names a wire shape: the directory holds an identity ARN and the name it
//! was registered under, and each reader projects that pair onto the shape ITS model
//! declares. The identity's own record stays the authority — this is the index the owning
//! service keeps in step with it on every write, so a rename is visible to the reader on
//! the next read and a deleted identity leaves nothing behind.
//!
//! The directory is a record of what this emulator REGISTERED, and every create, rename and
//! delete of an identity is written here, so an identity it holds no entry for is one this
//! emulator never created or has deleted. It is BOUNDED — see [`MAX_NAMED_IDENTITIES`] — so
//! a caller looping on create cannot grow it without end; the oldest entry is dropped
//! first, which keeps the identities a live workflow just registered resolvable.

use std::collections::{BTreeMap, VecDeque};

/// How many identities the directory holds at once.
///
/// An EMULATOR ceiling, not an AWS quota: this directory lives in memory for the lifetime
/// of the process, so without a bound a caller registering identities in a loop would grow
/// it without end. Past it the OLDEST entry is dropped — never a newer one — so an
/// identity a running workflow just registered is always still resolvable.
pub const MAX_NAMED_IDENTITIES: usize = 10_000;

/// The directory itself: every registered identity, keyed by its ARN, each with the name it
/// was registered under when it has one.
///
/// `BTreeMap` (not `HashMap`) so a reader that walks the directory — dropping an app
/// instance's identities with it — walks them in a stable key order.
#[derive(Debug, Default)]
pub struct ChimeIdentityNameDirectory {
    identities: BTreeMap<String, Option<String>>,
    /// The order the entries were first written in, so the oldest can be dropped first.
    order: VecDeque<String>,
}

impl ChimeIdentityNameDirectory {
    /// Publish `name` as the name of `identity_arn`, replacing the name the directory held
    /// for it.
    ///
    /// A rename is a REPLACEMENT, because the owning service's own record holds exactly one
    /// name at a time: re-registering an ARN keeps its position in the eviction order, so a
    /// rename cannot promote an old identity past a newer one. Past
    /// [`MAX_NAMED_IDENTITIES`] the oldest entry is dropped.
    pub fn register(&mut self, identity_arn: &str, name: &str) {
        self.record(identity_arn, Some(name.to_string()));
    }

    /// Record `identity_arn` as an identity that EXISTS, without a name — what the owning
    /// service calls for an identity whose `Name` is optional and was not given (an
    /// `AppInstanceBot` created without one).
    ///
    /// It never drops a name the directory already holds: an identity registered with a
    /// name and then recorded again keeps that name, so this cannot un-name anything.
    pub fn register_unnamed(&mut self, identity_arn: &str) {
        let name = self
            .identities
            .get(identity_arn)
            .cloned()
            .unwrap_or_default();
        self.record(identity_arn, name);
    }

    /// Hold `identity_arn` with `name`, keeping its place in the eviction order and
    /// dropping the oldest entry past [`MAX_NAMED_IDENTITIES`].
    fn record(&mut self, identity_arn: &str, name: Option<String>) {
        if self
            .identities
            .insert(identity_arn.to_string(), name)
            .is_none()
        {
            self.order.push_back(identity_arn.to_string());
            while self.order.len() > MAX_NAMED_IDENTITIES {
                if let Some(oldest) = self.order.pop_front() {
                    self.identities.remove(&oldest);
                }
            }
        }
    }

    /// The name `identity_arn` is registered under — `None` for an identity the directory
    /// holds no entry for AND for one it holds with no name.
    pub fn name_of(&self, identity_arn: &str) -> Option<&str> {
        self.identities
            .get(identity_arn)?
            .as_ref()
            .map(String::as_str)
    }

    /// Whether the directory holds `identity_arn` at all — whether this emulator registered
    /// that `AppInstanceUser` or `AppInstanceBot`, named or not.
    ///
    /// What a reader asks when the identity's EXISTENCE is the question rather than its
    /// name: an identity the owning service never created, or one it deleted, is held by
    /// nothing here.
    pub fn holds(&self, identity_arn: &str) -> bool {
        self.identities.contains_key(identity_arn)
    }

    /// Drop `identity_arn`'s name — what the service that owns the identity calls when the
    /// identity itself is deleted, so a deleted identity leaves no name behind. Answers
    /// whether the directory held an entry for it.
    pub fn forget(&mut self, identity_arn: &str) -> bool {
        self.order.retain(|held| held != identity_arn);
        self.identities.remove(identity_arn).is_some()
    }

    /// Drop the name of every identity that hangs off `app_instance_arn`, and answer how
    /// many were dropped.
    ///
    /// An identity's ARN is its app instance's ARN extended by a child segment, so deleting
    /// an app instance cascades to its identities here the way it cascades in the store that
    /// owns them.
    pub fn forget_identities_of(&mut self, app_instance_arn: &str) -> usize {
        let prefix = format!("{app_instance_arn}/");
        let dropped: Vec<String> = self
            .identities
            .keys()
            .filter(|arn| arn.starts_with(&prefix))
            .cloned()
            .collect();
        for arn in &dropped {
            self.forget(arn);
        }
        dropped.len()
    }

    /// How many identities the directory currently holds, named or not.
    pub fn registered_identities(&self) -> usize {
        self.identities.len()
    }
}

#[cfg(test)]
mod tests {
    //! The directory over what the hand-off generalises over: a name published and read
    //! back, a rename, an identity registered with no name at all, an identity the
    //! directory never held, a deletion, an app instance's cascade, and the capacity bound.

    use super::*;

    const INSTANCE: &str = "arn:aws:chime:us-east-1:000000000000:app-instance/ai1";

    fn user(id: &str) -> String {
        format!("{INSTANCE}/user/{id}")
    }

    #[test]
    fn a_published_name_is_read_back_and_a_rename_replaces_it() {
        let mut directory = ChimeIdentityNameDirectory::default();

        // Rows: an ordinary name, the empty name the shape's `min 0` length allows, and a
        // name of non-ASCII text.
        for (case, id, name) in [
            ("an ordinary name", "u1", "Reporting Bot"),
            ("the empty name the shape allows", "u2", ""),
            ("a name of non-ASCII text", "u3", "Ría Ünicode"),
        ] {
            directory.register(&user(id), name);
            let actual = directory.name_of(&user(id));
            assert_eq!(
                actual,
                Some(name),
                "case {case:?}: expected {name:?}, got {actual:?}"
            );
        }

        directory.register(&user("u1"), "Renamed");
        let actual = directory.name_of(&user("u1"));
        assert_eq!(
            actual,
            Some("Renamed"),
            "case {:?}: expected the new name, got {actual:?}",
            "a rename"
        );

        let actual = directory.name_of(&user("never-registered"));
        assert_eq!(
            actual, None,
            "case {:?}: expected no name, got {actual:?}",
            "an identity the directory never held"
        );
    }

    #[test]
    fn an_identity_the_directory_holds_is_resolvable_whether_or_not_it_carries_a_name() {
        let mut directory = ChimeIdentityNameDirectory::default();
        // Rows: an identity registered WITH a name, one registered with none, and one the
        // directory never held — the three states a reader can meet.
        directory.register(&user("named"), "Named");
        directory.register_unnamed(&user("unnamed"));

        for (case, id, held, name) in [
            ("an identity registered with a name", "named", true, Some("Named")),
            ("an identity registered with no name", "unnamed", true, None),
            ("an identity the directory never held", "absent", false, None),
        ] {
            let actual = (directory.holds(&user(id)), directory.name_of(&user(id)));
            assert_eq!(
                actual,
                (held, name),
                "case {case:?}: expected (held, name) = {:?}, got {actual:?}",
                (held, name)
            );
        }

        // Recording an identity that already carries a name cannot un-name it, and naming
        // one that was held without a name gives it the name.
        directory.register_unnamed(&user("named"));
        let actual = directory.name_of(&user("named"));
        assert_eq!(
            actual,
            Some("Named"),
            "case {:?}: expected the held name kept, got {actual:?}",
            "an identity recorded again without a name"
        );
        directory.register(&user("unnamed"), "Later");
        let actual = directory.name_of(&user("unnamed"));
        assert_eq!(
            actual,
            Some("Later"),
            "case {:?}: expected the published name, got {actual:?}",
            "an unnamed identity given a name"
        );

        // A deleted identity is held by nothing, whichever way it was registered.
        for (case, id) in [
            ("deleting a named identity", "named"),
            ("deleting an unnamed identity", "unnamed"),
        ] {
            assert!(
                directory.forget(&user(id)),
                "case {case:?}: expected the directory to have held an entry"
            );
            assert!(
                !directory.holds(&user(id)),
                "case {case:?}: expected {} held by nothing after the delete",
                user(id)
            );
        }
    }

    #[test]
    fn deleting_an_identity_or_its_app_instance_leaves_no_name_behind() {
        let mut directory = ChimeIdentityNameDirectory::default();
        for id in ["u1", "u2"] {
            directory.register(&user(id), id);
        }
        let other_instance = "arn:aws:chime:us-east-1:000000000000:app-instance/ai2";
        directory.register(&format!("{other_instance}/user/u3"), "u3");

        assert!(
            directory.forget(&user("u1")),
            "case {:?}: expected the directory to have held an entry",
            "deleting a registered identity"
        );
        assert_eq!(
            directory.name_of(&user("u1")),
            None,
            "case {:?}: expected no name after the delete, got {:?}",
            "deleting a registered identity",
            directory.name_of(&user("u1"))
        );
        assert!(
            !directory.forget(&user("u1")),
            "case {:?}: expected no entry the second time",
            "deleting the same identity twice"
        );

        let dropped = directory.forget_identities_of(INSTANCE);
        assert_eq!(
            dropped, 1,
            "case {:?}: expected the one remaining identity of that instance dropped, got {dropped}",
            "deleting an app instance"
        );
        assert_eq!(
            directory.name_of(&format!("{other_instance}/user/u3")),
            Some("u3"),
            "case {:?}: expected another instance's identity kept, got {:?}",
            "deleting an app instance",
            directory.name_of(&format!("{other_instance}/user/u3"))
        );
    }

    #[test]
    fn the_directory_stays_inside_its_capacity_bound() {
        let mut directory = ChimeIdentityNameDirectory::default();
        for index in 0..=MAX_NAMED_IDENTITIES {
            directory.register(&user(&format!("u{index:06}")), "name");
        }

        assert_eq!(
            directory.registered_identities(),
            MAX_NAMED_IDENTITIES,
            "case {:?}: expected the directory to stay at its bound, got {}",
            "one identity past capacity",
            directory.registered_identities()
        );
        assert_eq!(
            directory.name_of(&user("u000000")),
            None,
            "case {:?}: expected the oldest entry dropped, got {:?}",
            "one identity past capacity",
            directory.name_of(&user("u000000"))
        );
        let newest = user(&format!("u{MAX_NAMED_IDENTITIES:06}"));
        assert_eq!(
            directory.name_of(&newest),
            Some("name"),
            "case {:?}: expected the newest entry kept, got {:?}",
            "one identity past capacity",
            directory.name_of(&newest)
        );
    }
}
