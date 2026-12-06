// SPDX-License-Identifier: CC0-1.0

//! The tag plane of this service: which resource a `resourceArn` names, where that
//! resource's tag set lives, and the keys a caller may not set.
//!
//! The tagging surface addresses a resource by its ARN rather than by the
//! identifier its own operations use (`TagResource`, `UntagResource` and
//! `ListTagsForResource` are all bound to `/tags/{resourceArn}`), so the one place
//! an ARN is read back into the resource it names is [`parse_tagged_resource_arn`]
//! and the one place a resource's stored tags are reached is
//! [`ComAmazonawsDevopsagentDevopsagentState::tags_of`]. Every operation that
//! writes or reports tags goes through them, so the three of them cannot disagree
//! about which resource an ARN addresses or about what it carries.

use std::collections::HashMap;

use super::{caller_account_id, ComAmazonawsDevopsagentDevopsagentState};

/// The resource-type segment an AgentSpace's ARN carries.
///
/// Source: the model's `AgentSpaceArn`
/// (`^arn:(aws|aws-cn|aws-us-gov):aidevops:[a-z0-9-]+:\d{12}:agentspace/[a-z0-9-]+$`)
/// and the `resourceArn` pattern the tagging operations declare, which admits
/// exactly the three segments this module names
/// (`smithy_query(query="operation", operation="TagResource")`).
pub const AGENT_SPACE_ARN_RESOURCE_TYPE: &str = "agentspace";

/// The resource-type segment a registered Service's ARN carries; see
/// [`AGENT_SPACE_ARN_RESOURCE_TYPE`].
pub const SERVICE_ARN_RESOURCE_TYPE: &str = "service";

/// The resource-type segment a Private Connection's ARN carries; see
/// [`AGENT_SPACE_ARN_RESOURCE_TYPE`].
pub const PRIVATE_CONNECTION_ARN_RESOURCE_TYPE: &str = "private-connection";

/// What a `resourceArn` of this service's tagging surface names: the kind of
/// resource and the identifier that names one of that kind.
///
/// The three kinds are the ones the modelled `resourceArn` pattern admits, so a
/// value that reaches a handler names one of them or no resource at all.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaggedResource {
    /// An AgentSpace, by its `agentSpaceId`.
    AgentSpace(String),
    /// A registered Service, by its `serviceId`.
    Service(String),
    /// A Private Connection, by its name.
    PrivateConnection(String),
}

/// The resource an ARN names, or `None` when it names no resource of this service
/// in this account.
///
/// The ARN itself is read by this tree's ONE ARN parse
/// ([`::service_common::arn::parse_of`], against this service's own vendor field,
/// and [`::service_common::arn::resource_id_of_type`] for the `<type>/<id>` split),
/// so nothing about the shape of an ARN is decided here. What this adds is the two
/// things that belong to this service: which of its resource types the ARN carries,
/// and that the ACCOUNT is the one account this emulator presents
/// ([`caller_account_id`]) — an ARN naming another account names a resource no store
/// here holds. The region field is not resolved against: this service's store is not
/// partitioned by region, so there is nothing here for a region to select.
pub fn parse_tagged_resource_arn(arn: &str) -> Option<TaggedResource> {
    let parsed = ::service_common::arn::parse_of(arn, super::ARN_NAMESPACE)?;
    if parsed.account != caller_account_id() {
        return None;
    }
    let resource_type = parsed.resource_type();
    let id = ::service_common::arn::resource_id_of_type(arn, resource_type)?;
    if id.is_empty() {
        return None;
    }
    match resource_type {
        AGENT_SPACE_ARN_RESOURCE_TYPE => Some(TaggedResource::AgentSpace(id.to_string())),
        SERVICE_ARN_RESOURCE_TYPE => Some(TaggedResource::Service(id.to_string())),
        PRIVATE_CONNECTION_ARN_RESOURCE_TYPE => {
            Some(TaggedResource::PrivateConnection(id.to_string()))
        }
        _ => None,
    }
}

/// The message a tagging operation answers with when the `resourceArn` it was
/// given names no resource of this service.
///
/// Recorded behaviour, not modelled: the tag plane answers its own code for this
/// class — HTTP 404 with `NotFoundException`
/// ([`crate::scaffolded::Scaffolded::not_found`]), a shape in no operation's
/// modelled error set — and this sentence. The recording asserts that pair for a
/// tag read of an agent space the caller had just deleted. Wholly FIXED text, with
/// no variable part: it echoes neither the ARN nor the kind of resource it named.
///
/// An absent resource reported by that resource's OWN operations is this service's
/// modelled `ResourceNotFoundException`, worded after the resource it resolved
/// ([`super::agent_space_not_found_message`]), which is unchanged.
pub const TAG_RESOURCE_NOT_FOUND_MESSAGE: &str = "Resource was not found";

/// The tag-key namespace AWS reserves for its own system tags.
///
/// Not a modelled constraint: `aws:something` satisfies `TagKey`'s own `@length`
/// and `@pattern` (`smithy_query(query="shape", shape="TagKey")`), so a key in this
/// namespace reaches a handler and is refused there.
pub const RESERVED_TAG_KEY_PREFIX: &str = "aws:";

/// Whether `key` is in the reserved namespace ([`RESERVED_TAG_KEY_PREFIX`]).
///
/// The prefix is matched case-insensitively: the namespace is reserved as a
/// namespace, so a key that differs from it only in case is in it too and must not
/// become a way around the rule.
pub fn is_reserved_tag_key(key: &str) -> bool {
    key.get(..RESERVED_TAG_KEY_PREFIX.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(RESERVED_TAG_KEY_PREFIX))
}

/// The refusal message a request that would set a tag key in the reserved
/// namespace answers with.
///
/// Wholly FIXED text, with no variable part: it states that the key is invalid and
/// why — the namespace is the system's — and that the rule ignores case. It echoes
/// neither the offending key nor the member it arrived in, so every key in the
/// reserved namespace earns the same sentence. Carried with the error code the tag
/// plane words this class in, `BadRequestException`
/// ([`crate::scaffolded::Scaffolded::bad_request`]), which is in no operation's
/// modelled error set.
pub const RESERVED_TAG_KEY_MESSAGE: &str =
    "Invalid tag key. Customers cannot set tag keys starting with aws: (case insensitive)";

/// Whether any of `keys` is in the reserved namespace.
///
/// What every operation that accepts caller-supplied tag keys asks before it
/// writes anything: one key of the reserved namespace refuses the whole request,
/// so a request is either applied entirely or not at all.
pub fn touches_reserved_tag_keys<'keys>(keys: impl IntoIterator<Item = &'keys str>) -> bool {
    keys.into_iter().any(is_reserved_tag_key)
}

/// The most tags one resource of this service carries.
///
/// Cited: AWS's own tagging limit — "maximum of 50 tags per resource" (AWS tagging
/// best practices), which the model does not express, so the operation that would
/// take a resource past it answers its modelled `ServiceQuotaExceededException`
/// instead of growing a stored tag set without end.
pub const MAX_TAGS_PER_RESOURCE: usize = 50;

/// The refusal message a write that would take a resource past
/// [`MAX_TAGS_PER_RESOURCE`] answers with.
///
/// The fixed text states the quota that was exceeded, and its one variable part is
/// that limit; the request's own keys are not echoed.
pub fn tag_quota_message() -> String {
    format!("A resource cannot carry more than {MAX_TAGS_PER_RESOURCE} tags.")
}

impl ComAmazonawsDevopsagentDevopsagentState {
    /// The stored tag set of `resource`, or `None` when this store holds no such
    /// resource.
    ///
    /// A registered Service and a Private Connection are resources no operation of
    /// this emulator creates yet, so this store holds none of either and an ARN
    /// naming one resolves to nothing — the same answer as an identifier that never
    /// existed. The moment those resources are stored, their tag set is reached
    /// here beside an AgentSpace's.
    pub fn tags_of(&self, resource: &TaggedResource) -> Option<&HashMap<String, String>> {
        match resource {
            TaggedResource::AgentSpace(id) => self.agent_spaces.get(id).map(|space| &space.tags),
            TaggedResource::Service(_) | TaggedResource::PrivateConnection(_) => None,
        }
    }

    /// The stored tag set of `resource` for writing; see [`Self::tags_of`].
    pub fn tags_of_mut(
        &mut self,
        resource: &TaggedResource,
    ) -> Option<&mut HashMap<String, String>> {
        match resource {
            TaggedResource::AgentSpace(id) => {
                self.agent_spaces.get_mut(id).map(|space| &mut space.tags)
            }
            TaggedResource::Service(_) | TaggedResource::PrivateConnection(_) => None,
        }
    }
}
