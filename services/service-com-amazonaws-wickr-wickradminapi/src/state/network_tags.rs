// SPDX-License-Identifier: CC0-1.0

//! The TAG SET of a network: how an ARN naming one is resolved, and the form a read of the
//! set reports it in.
//!
//! `NetworkResource` is taggable and its ARN template is `network/{networkId}`
//! (`smithy_query(query="shape",shape="NetworkResource")`), so the operations that read and
//! change a network's tags name the network by its whole ARN rather than by its id.
//! Resolving that ARN against the ARN the record itself reports is what makes the
//! partition, the region and the account in it count: an ARN other than the one this
//! endpoint minted for a network of this account names no resource here, however well it
//! matches the `NetworkResourceArn` pattern.

use super::*;

/// The most tags of a caller's own one network may hold.
///
/// `NetworkTags` is "a map of tag keys and values associated with a Wickr network" and
/// carries `@length(max: 50)` (`smithy_query(query="shape",shape="NetworkTags")`), so 50 is
/// the size the model gives that map — the bound on what a caller may put on one network,
/// and what stops a sequence of writes from growing the set without end.
///
/// The one entry the service sets itself ([`NETWORK_TAG_RESOURCE_ARN`]) is outside the
/// count: no request asked for it, so counting it would refuse a write of the 50 entries
/// the model lets a request carry.
pub const NETWORK_TAGS_MAX: usize = 50;

/// The member a refusal of a submitted tag map names in `ErrorDetail$field`.
pub const NETWORK_TAGS_FIELD: &str = "tags";

/// Why a `tags` map was refused: the network would hold more tags of the caller's own than
/// it may. FIXED but for the bound itself, which is the model's: the reason names neither a
/// key the request carried nor how many the network already held.
pub fn network_tags_full_reason() -> String {
    format!("a network may carry at most {NETWORK_TAGS_MAX} tags")
}

/// How many of `tags` a caller named: the whole set but the entry the service sets itself,
/// which is not part of what [`NETWORK_TAGS_MAX`] bounds.
fn caller_set_tag_count(tags: &BTreeMap<String, String>) -> usize {
    tags.keys()
        .filter(|key| key.as_str() != NETWORK_TAG_RESOURCE_ARN)
        .count()
}

impl NetworkRecord {
    /// Add or replace `requested` in this network's tag set, answering `false` and writing
    /// NOTHING when the set would then carry more tags of the caller's own than
    /// [`NETWORK_TAGS_MAX`] allows.
    ///
    /// The bound is taken on the MERGED set rather than on the request, because a request
    /// naming a key the network already holds replaces it instead of growing the set: what
    /// is bounded is what the store ends up holding.
    pub fn apply_tags(
        &mut self,
        requested: ::std::collections::HashMap<String, String>,
    ) -> bool {
        let mut merged = self.tags.clone();
        merged.extend(requested);
        if caller_set_tag_count(&merged) > NETWORK_TAGS_MAX {
            return false;
        }
        self.tags = merged;
        true
    }
}

impl ComAmazonawsWickrWickradminapiState {
    /// The network whose own ARN is `arn`, or `None` when this store holds no such network.
    ///
    /// Reporting only — a lookup, never a write.
    pub fn network_by_arn(&self, arn: &str) -> Option<&NetworkRecord> {
        self.networks
            .values()
            .find(|record| record.network_arn == arn)
    }

    /// The same network, for a write that changes it.
    pub fn network_by_arn_mut(&mut self, arn: &str) -> Option<&mut NetworkRecord> {
        self.networks
            .values_mut()
            .find(|record| record.network_arn == arn)
    }
}

/// `tags` as the modelled `NetworkTags` map a read of a network answers with.
///
/// The store keys a network's tags in order so two reads of one network cannot disagree
/// about the set; `NetworkTags` is a map, so the order the wire carries the entries in is
/// the codec's and no part of the set.
pub fn network_tags_view(
    tags: &BTreeMap<String, String>,
) -> ::std::collections::HashMap<String, String> {
    tags.iter()
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect()
}
