// SPDX-License-Identifier: CC0-1.0

//! The managed policies attached to ONE identity, in the order they were ATTACHED.
//!
//! A reader of an identity's managed-policy attachments reports them in the order the
//! attachments were made: `ListAttachedRolePolicies`, `ListAttachedUserPolicies` and
//! `ListAttachedGroupPolicies` are `@paginated` on `Marker`/`MaxItems`, so the order a
//! page is cut out of is part of what the listing answers — the first member of the
//! first page is the identity's FIRST attachment, and a teardown that detaches in list
//! order detaches in the order the attachments were made. Re-ordering the set (by the
//! policy's ARN, by its name, or by whatever order a backing map happens to enumerate)
//! would hand a client paging with `MaxItems=1` a different policy at every boundary.
//!
//! So the attachments of one identity are held HERE rather than in a plain set, with the
//! order they were made in recorded alongside them, and the three identity kinds that can
//! carry an attachment share this one collection: roles, users and groups answer the same
//! question about their attachments and cannot disagree about it.
//!
//! Each attachment carries the SEQUENCE it was made at — a number that only ever grows for
//! one identity — which is what the enumeration is ordered by and what a page's `Marker`
//! names a position by: a detach removes an attachment without disturbing where the
//! attachments around it sit, so a marker a client is still holding keeps naming the same
//! position in the order even when what it named has since been detached.

#[allow(unused_imports)]
use super::*;

/// The managed-policy attachments ONE identity carries, in the order they were made.
///
/// A policy is attached to an identity AT MOST ONCE — a repeat attach is the same
/// attachment — so an ARN the collection already holds is not appended a second time
/// ([`Self::insert`]); WHICH policy an ARN names is [`same_policy_arn`]'s question, asked
/// by the attach itself through [`holds_policy_arn`] before it records anything.
#[derive(Debug, Clone, Default)]
pub struct AttachedPolicyArns {
    /// The attachments, keyed by the sequence each was made at: the map's own ascending
    /// key order IS the attachment order, and the key is the position a page's `Marker`
    /// names ([`Self::attachments_after`]).
    by_sequence: ::std::collections::BTreeMap<u64, String>,
    /// The sequence the NEXT attachment is made at: one past the highest ever used by this
    /// identity, so a detach never frees a sequence for a later attach to reuse and a
    /// marker cannot come to name a position it did not name when it was issued.
    next_sequence: u64,
}

impl AttachedPolicyArns {
    /// Record `arn` as this identity's next attachment, answering whether it was recorded:
    /// an ARN the collection already holds is one attachment, so it keeps the place — and
    /// the spelling — the attach that first recorded it gave it.
    ///
    /// The scan for that ARN walks the attachments, which is what an identity's own quota
    /// bounds ([`MAX_MANAGED_POLICIES_PER_ROLE`] and the per-identity quotas beside it): a
    /// handful of entries, never a collection a caller can grow.
    pub fn insert(&mut self, arn: String) -> bool {
        if self.position_of(&arn).is_some() {
            return false;
        }
        self.by_sequence.insert(self.next_sequence, arn);
        self.next_sequence = self.next_sequence.saturating_add(1);
        true
    }

    /// Drop the attachment held under `arn`, answering whether there was one: what a
    /// detach removes is the attachment itself, leaving every other attachment where it
    /// sits in the order.
    ///
    /// AT MOST ONE attachment can be held under one ARN ([`Self::insert`]), so there is one
    /// position to drop.
    pub fn remove(&mut self, arn: &str) -> bool {
        match self.position_of(arn) {
            Some(sequence) => self.by_sequence.remove(&sequence).is_some(),
            None => false,
        }
    }

    /// The position the attachment under `arn` sits at, or `None` when this identity
    /// carries no attachment under that exact ARN — the one lookup [`Self::insert`] and
    /// [`Self::remove`] both ask, so a repeat attach and a detach read the collection
    /// alike.
    fn position_of(&self, arn: &str) -> Option<u64> {
        self.by_sequence
            .iter()
            .find(|(_, held)| held.as_str() == arn)
            .map(|(sequence, _)| *sequence)
    }

    /// How many managed policies this identity carries — what the per-identity quota is
    /// counted against and what a delete's conflict guard reads.
    #[must_use]
    pub fn len(&self) -> usize {
        self.by_sequence.len()
    }

    /// Whether this identity carries no managed policy at all.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.by_sequence.is_empty()
    }

    /// The attachments in the order they were made, each as the ARN the attach that
    /// recorded it named.
    pub fn iter(&self) -> impl ::std::iter::Iterator<Item = &String> {
        self.by_sequence.values()
    }

    /// The attachments strictly AFTER the position `sequence` names, each with its own
    /// sequence — the page a `Marker` resumes, and the whole order from its start when the
    /// request named no marker.
    ///
    /// The position is named by the sequence rather than by what sat at it, so a page
    /// resumes where the previous one stopped even when the attachment it stopped at has
    /// since been detached.
    pub fn attachments_after(
        &self,
        sequence: Option<u64>,
    ) -> impl ::std::iter::Iterator<Item = (u64, &String)> {
        self.by_sequence
            .range((
                match sequence {
                    Some(position) => ::std::ops::Bound::Excluded(position),
                    None => ::std::ops::Bound::Unbounded,
                },
                ::std::ops::Bound::Unbounded,
            ))
            .map(|(sequence, arn)| (*sequence, arn))
    }
}

impl ::std::iter::Extend<String> for AttachedPolicyArns {
    fn extend<Arns: ::std::iter::IntoIterator<Item = String>>(&mut self, arns: Arns) {
        for arn in arns {
            self.insert(arn);
        }
    }
}

impl ::std::iter::FromIterator<String> for AttachedPolicyArns {
    fn from_iter<Arns: ::std::iter::IntoIterator<Item = String>>(arns: Arns) -> Self {
        let mut attached = Self::default();
        attached.extend(arns);
        attached
    }
}

impl ::std::iter::IntoIterator for AttachedPolicyArns {
    type Item = String;
    type IntoIter = ::std::vec::IntoIter<String>;

    fn into_iter(self) -> Self::IntoIter {
        self.by_sequence
            .into_values()
            .collect::<Vec<String>>()
            .into_iter()
    }
}

impl<'a> ::std::iter::IntoIterator for &'a AttachedPolicyArns {
    type Item = &'a String;
    type IntoIter = ::std::collections::btree_map::Values<'a, u64, String>;

    fn into_iter(self) -> Self::IntoIter {
        self.by_sequence.values()
    }
}

#[cfg(test)]
mod tests {
    use super::AttachedPolicyArns;

    /// Three ARNs whose ARN order is the REVERSE of the order they are attached in, so a
    /// collection that re-sorted its attachments could not pass.
    const DESCENDING: &[&str] = &[
        "arn:aws:iam::aws:policy/service-role/AWSBackupServiceRolePolicyForRestores",
        "arn:aws:iam::aws:policy/service-role/AWSBackupServiceRolePolicyForBackup",
        "arn:aws:iam::aws:policy/AmazonS3ReadOnlyAccess",
    ];

    fn attach_all(arns: &[&str]) -> AttachedPolicyArns {
        arns.iter().map(|arn| (*arn).to_string()).collect()
    }

    #[test]
    fn the_attachments_enumerate_in_the_order_they_were_made() {
        let attached = attach_all(DESCENDING);
        let reported: Vec<&String> = attached.iter().collect();
        assert_eq!(
            reported, DESCENDING,
            "expected the attachment order {DESCENDING:?}, got {reported:?}"
        );
    }

    #[test]
    fn a_repeat_attach_keeps_the_place_the_first_one_gave_it() {
        let mut attached = attach_all(DESCENDING);
        assert!(
            !attached.insert(DESCENDING[0].to_string()),
            "case {:?}: a repeat attach records nothing new",
            DESCENDING[0]
        );
        let reported: Vec<&String> = attached.iter().collect();
        assert_eq!(
            reported, DESCENDING,
            "expected a repeat attach to leave the order at {DESCENDING:?}, got {reported:?}"
        );
    }

    #[test]
    fn a_detach_leaves_the_attachments_around_it_where_they_sit() {
        let mut attached = attach_all(DESCENDING);
        assert!(
            attached.remove(DESCENDING[1]),
            "case {:?}: the attachment was there to detach",
            DESCENDING[1]
        );
        assert!(
            !attached.remove(DESCENDING[1]),
            "case {:?}: a second detach finds nothing",
            DESCENDING[1]
        );
        let reported: Vec<&String> = attached.iter().collect();
        assert_eq!(
            reported,
            vec![DESCENDING[0], DESCENDING[2]],
            "expected the remaining attachments in attachment order, got {reported:?}"
        );
        // A later attach goes to the END of the order, never into the gap the detach left.
        attached.insert(DESCENDING[1].to_string());
        let reported: Vec<&String> = attached.iter().collect();
        assert_eq!(
            reported,
            vec![DESCENDING[0], DESCENDING[2], DESCENDING[1]],
            "expected a re-attach at the end of the order, got {reported:?}"
        );
    }

    #[test]
    fn a_page_resumes_strictly_after_the_position_it_names() {
        let attached = attach_all(DESCENDING);
        let positions: Vec<u64> = attached
            .attachments_after(None)
            .map(|(sequence, _)| sequence)
            .collect();
        assert_eq!(
            positions.len(),
            DESCENDING.len(),
            "case {DESCENDING:?}: every attachment carries a position, got {positions:?}"
        );
        for (at, position) in positions.iter().enumerate() {
            let tail: Vec<&String> = attached
                .attachments_after(Some(*position))
                .map(|(_, arn)| arn)
                .collect();
            let expected: Vec<&str> = DESCENDING[at + 1..].to_vec();
            assert_eq!(
                tail, expected,
                "case position {position}: expected the attachments after it {expected:?}, \
                 got {tail:?}"
            );
        }
    }

    /// A detach between two pages leaves the marker the first page handed out naming the
    /// same position in the order.
    #[test]
    fn a_position_survives_the_detach_of_what_sat_at_it() {
        let mut attached = attach_all(DESCENDING);
        let (first, _) = attached
            .attachments_after(None)
            .next()
            .expect("the collection carries an attachment");
        assert!(
            attached.remove(DESCENDING[0]),
            "case {:?}: the attachment was there to detach",
            DESCENDING[0]
        );
        let tail: Vec<&String> = attached
            .attachments_after(Some(first))
            .map(|(_, arn)| arn)
            .collect();
        let expected: Vec<&str> = DESCENDING[1..].to_vec();
        assert_eq!(
            tail, expected,
            "expected the page after the detached position {expected:?}, got {tail:?}"
        );
    }
}
