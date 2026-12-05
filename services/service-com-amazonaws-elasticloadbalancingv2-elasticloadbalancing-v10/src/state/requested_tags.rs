// SPDX-License-Identifier: CC0-1.0

//! The rules every operation that WRITES tags holds a caller's `Tags` list to, stated once
//! for all of them.
//!
//! Elastic Load Balancing takes a `Tags` list on the tag write itself and on each create
//! that can tag the resource it mints, and the model constrains each entry only by the
//! characters and the lengths a tag may be written in
//! (`smithy_query(query="shape",shape="Tag")`). Two restrictions of the tagging API are
//! therefore enforced here rather than at the boundary, and they hold wherever a caller
//! names a tag to store:
//!
//! * the `aws:` namespace belongs to Amazon Web Services, so a CLIENT may not assign a key
//!   in it ([`is_reserved_tag_key`]) — while the services that provision a resource on a
//!   caller's behalf are what SET such a tag, through no public API, so a request that
//!   arrived on the in-process callback path stores one ([`TagKeyOrigin`]);
//! * one resource carries at most [`super::TAGS_PER_RESOURCE`] tags, so a call naming more
//!   than that for one resource can never be stored, whoever sent it — that is a bound on
//!   the tag set a resource may hold rather than a rule about a caller.
//!
//! Both are judged on the whole list BEFORE anything is written, so a refused call stores
//! nothing — which is what makes a tag write all-or-nothing.

use super::*;

use crate::ops::types::Tag;

/// The tag-key namespace Amazon Web Services keeps for the tags it sets itself, which no
/// caller may assign a key in.
///
/// Matched however it is cased ([`is_reserved_tag_key`]): the namespace is the one AWS
/// reserves, not one spelling of it.
pub const RESERVED_TAG_KEY_PREFIX: &str = "aws:";

/// Whether `key` names a tag in the reserved [`RESERVED_TAG_KEY_PREFIX`] namespace.
pub fn is_reserved_tag_key(key: &str) -> bool {
    key.get(..RESERVED_TAG_KEY_PREFIX.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(RESERVED_TAG_KEY_PREFIX))
}

/// The message a tag write naming a key in the reserved namespace is refused with: the
/// fixed sentence Elastic Load Balancing states the restriction in, carrying the key FROM
/// THE REQUEST and the prefix it may not start with.
pub fn reserved_tag_key_message(key: &str) -> String {
    format!("Tag key '{key}' cannot start with '{RESERVED_TAG_KEY_PREFIX}'")
}

/// Who named the tag keys one request carries, which is what decides whether a key in the
/// namespace [`RESERVED_TAG_KEY_PREFIX`] reserves may be stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TagKeyOrigin {
    /// A request a CLIENT made. The reserved namespace binds exactly this request, so a key
    /// in it is refused.
    Caller,
    /// A request another emulated service made in-process while provisioning a resource on a
    /// caller's behalf — the path the tags Amazon Web Services applies from inside itself
    /// arrive on. A key in the reserved namespace travels on it, which is how the records a
    /// provisioning service keeps about a resource it created reach that resource's tag set.
    Service,
}

/// Where the tag keys this request named came from.
///
/// The two are told apart by where the request CAME FROM and by nothing in it: the framework
/// stamps a request a handler sent through its in-process callback with that chain's depth
/// ([`::smithy_server_runtime::CallbackRecursionDepth`]), and a request that arrived from a
/// client carries none. The stamp is a typed request extension of this process, so nothing a
/// client can send — on any socket, signed with any credential — sets it.
///
/// The allowance is on the PATH, not on which key is named: this service cannot tell which
/// service is calling, so a service that takes tags from its own caller and forwards them has
/// to drop the reserved ones itself.
pub fn tag_key_origin(ctx: &::smithy_server_runtime::OperationContext<'_>) -> TagKeyOrigin {
    let stamped = ctx
        .parts()
        .extensions
        .get::<::smithy_server_runtime::CallbackRecursionDepth>()
        .is_some_and(|depth| depth.0 > 0);
    if stamped {
        TagKeyOrigin::Service
    } else {
        TagKeyOrigin::Caller
    }
}

/// Why a requested `Tags` list cannot be stored — each class under the code Elastic Load
/// Balancing answers it with, which the operation translates into its own error channel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RequestedTagsRefusal {
    /// A key the caller may not assign at all: the request has to be fixed, so it answers
    /// under this service's `ValidationError` with [`reserved_tag_key_message`].
    Reserved(String),
    /// More tags than one resource may carry, which is the modelled `TooManyTagsException`
    /// ([`super::TOO_MANY_TAGS_MESSAGE`]).
    TooMany,
}

/// Hold a requested `Tags` list to both rules above, before anything is stored.
///
/// The count is checked FIRST, so the work of one call is bounded before any per-element
/// work runs, and the keys are then read in the order the request carried them, so the
/// refusal names the first key the caller has to fix rather than an arbitrary one. The
/// reserved namespace is the one condition `origin` decides.
pub fn check_requested_tags(
    tags: &[Tag],
    origin: TagKeyOrigin,
) -> Result<(), RequestedTagsRefusal> {
    if tags.len() > TAGS_PER_RESOURCE {
        return Err(RequestedTagsRefusal::TooMany);
    }
    if origin == TagKeyOrigin::Service {
        return Ok(());
    }
    for tag in tags {
        if is_reserved_tag_key(&tag.key) {
            return Err(RequestedTagsRefusal::Reserved(reserved_tag_key_message(
                &tag.key,
            )));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tag(key: &str) -> Tag {
        Tag {
            key: key.to_string(),
            value: Some("v".to_string()),
        }
    }

    #[test]
    fn the_reserved_namespace_is_read_in_any_letter_case() {
        for key in ["aws:owner", "AWS:owner", "Aws:owner", "aWs:"] {
            assert!(
                is_reserved_tag_key(key),
                "case {key:?}: expected a reserved key, got not reserved"
            );
        }
        // A key that merely CONTAINS the prefix, or starts with the letters without the
        // separator, is a key of the caller's own namespace.
        for key in ["owner", "awsome", "aws", "team:aws:owner", "_aws:owner"] {
            assert!(
                !is_reserved_tag_key(key),
                "case {key:?}: expected a caller key, got reserved"
            );
        }
    }

    #[test]
    fn a_list_is_refused_on_the_first_reserved_key_it_carries() {
        let list = [tag("owner"), tag("aws:created-by")];
        let refusal = check_requested_tags(&list, TagKeyOrigin::Caller);
        assert_eq!(
            refusal,
            Err(RequestedTagsRefusal::Reserved(
                "Tag key 'aws:created-by' cannot start with 'aws:'".to_string()
            )),
            "case two tags, the second reserved: expected the reserved refusal, got {refusal:?}"
        );
        // The same list from a service provisioning on a caller's behalf is stored: that is
        // the path the tags AWS applies from inside itself arrive on.
        let stored = check_requested_tags(&list, TagKeyOrigin::Service);
        assert_eq!(
            stored,
            Ok(()),
            "case the same list from a provisioning service: expected it to be stored, got \
             {stored:?}"
        );
    }

    #[test]
    fn the_per_resource_count_bounds_the_list_on_either_path() {
        let at_limit: Vec<Tag> = (0..TAGS_PER_RESOURCE).map(|n| tag(&n.to_string())).collect();
        let past_limit: Vec<Tag> = (0..=TAGS_PER_RESOURCE)
            .map(|n| tag(&n.to_string()))
            .collect();
        for origin in [TagKeyOrigin::Caller, TagKeyOrigin::Service] {
            assert_eq!(
                check_requested_tags(&at_limit, origin),
                Ok(()),
                "case {TAGS_PER_RESOURCE} tags from {origin:?}: expected the limit itself to \
                 be accepted"
            );
            let refusal = check_requested_tags(&past_limit, origin);
            assert_eq!(
                refusal,
                Err(RequestedTagsRefusal::TooMany),
                "case {} tags from {origin:?}: expected the quota refusal, got {refusal:?}",
                past_limit.len()
            );
        }
    }
}
