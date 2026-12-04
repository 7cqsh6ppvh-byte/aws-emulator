// SPDX-License-Identifier: CC0-1.0

//! The string filters a MANAGED-NODE read accepts: the keys
//! `DescribeInstanceInformation`'s `Filters` publishes, the shape an activation id has, and
//! why a filter value is not one the attribute it filters could hold.
//!
//! The same managed nodes the property describe reaches, through the filter vocabulary
//! `DescribeInstanceInformation`'s own `Filters` member publishes — one concern beside the
//! node modules that hold the nodes themselves ([`super::node_registration`],
//! [`super::ec2_managed_nodes`]). Every name stays reachable as `crate::state::<name>`
//! through [`super`]'s re-export.

use super::*;

/// The filter keys `DescribeInstanceInformation`'s `Filters` accepts beside the two tag
/// forms: "Valid filter key values: ActivationIds | AgentVersion | AssociationStatus |
/// IamRole | InstanceIds | PingStatus | PlatformTypes | ResourceType | SourceIds |
/// SourceTypes | "tag-key" | "tag:{keyname}"" (the `InstanceInformationStringFilter$Key`
/// doc). It is the property describe's set ([`is_node_filter_key`]) without
/// `DocumentName`, which that operation's filter publishes and this one's does not.
pub const INSTANCE_INFORMATION_FILTER_KEYS: &[&str] = &[
    "ActivationIds",
    "AgentVersion",
    "AssociationStatus",
    "IamRole",
    "InstanceIds",
    "PingStatus",
    "PlatformTypes",
    "ResourceType",
    "SourceIds",
    "SourceTypes",
];

/// Whether `key` names a tag rather than a property of a node ([`TAG_KEY_FILTER_KEY`] or
/// a [`TAG_FILTER_KEY_PREFIX`] key).
pub fn is_tag_filter_key(key: &str) -> bool {
    key == TAG_KEY_FILTER_KEY || key.starts_with(TAG_FILTER_KEY_PREFIX)
}

/// Whether `key` is a filter key `DescribeInstanceInformation`'s `Filters` documents.
///
/// `tag:` must name a tag key after the colon, so `tag:` alone is not one. The
/// comparison is exact, as it is for the property describe: a filter key is a name, so
/// neither a different spelling nor a different case names a property of a node.
pub fn is_instance_information_filter_key(key: &str) -> bool {
    if let Some(tag_key) = key.strip_prefix(TAG_FILTER_KEY_PREFIX) {
        return !tag_key.is_empty();
    }
    key == TAG_KEY_FILTER_KEY || INSTANCE_INFORMATION_FILTER_KEYS.contains(&key)
}

/// Whether `key` is a key the legacy `InstanceInformationFilterList` accepts — the
/// modelled `InstanceInformationFilterKey` enum, which carries no tag form ("The
/// `InstanceInformationFilterList` method is a legacy method and doesn't support tags").
pub fn is_legacy_node_filter_key(key: &str) -> bool {
    INSTANCE_INFORMATION_FILTER_KEY_VALUES.contains(&key)
}

/// Why a managed-node describe's filter list cannot hold together because it names ONE
/// filter key more than once, or `None` when every key it names is distinct.
///
/// A filter list is a CONJUNCTION of filters on distinct attributes, and each filter's own
/// values are the set that attribute may hold ([`is_node_filter_key`] names the
/// attributes): two filters on the same key would be two answers to the same question, so
/// the request is refused instead of being served under one reading of it. The refusal
/// names the key the caller repeated, taken from the request, so the caller knows which
/// filter to drop.
///
/// RECORDED BEHAVIOUR (corpus `simparity-wire-aws-v1`, fixture
/// `ssm-w22n-traj-filter-combination-mistakes`, step `task#3`): a
/// `DescribeInstanceInformation` whose `Filters` names one key twice is answered 400
/// `ValidationException` with this sentence and that key.
pub fn duplicate_filter_key_rejection<'a>(
    keys: impl IntoIterator<Item = &'a str>,
) -> Option<String> {
    repeated_filter_key(keys).map(|key| format!("Cannot specify duplicate filter {key}"))
}

/// The FIRST key `keys` names more than once, or `None` when every key it names is distinct.
///
/// This crate's one reading of "a filter list is a conjunction of filters on distinct
/// attributes": the reading is shared and only the SENTENCE is the operation's, so the
/// managed-node describes word it one way ([`duplicate_filter_key_rejection`]) and the
/// Automation step report another
/// (`super::automation::duplicate_step_execution_filter_key`) over one dedup.
pub fn repeated_filter_key<'a>(keys: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
    let mut seen: BTreeSet<&str> = BTreeSet::new();
    keys.into_iter().find(|key| !seen.insert(key))
}

/// The filter key a managed-node describe narrows by the SSM Agent build a node runs
/// ("Valid filter key values: … AgentVersion …", the `InstanceInformationStringFilter$Key`
/// doc, and one of the modelled `InstanceInformationFilterKey` values).
pub const AGENT_VERSION_FILTER_KEY: &str = "AgentVersion";

/// How Systems Manager states that the agent-version filter of a node INFORMATION describe
/// was given more than one value.
///
/// `InstanceInformation$AgentVersion` is "the version of the SSM Agent running on your
/// Linux managed node" — one build per node — and that filter selects nodes running ONE of
/// them, so a filter carrying several values states no single build to select by. Fixed
/// text: the member it is about is the filter's key, which the sentence names, and nothing
/// of the request's values is quoted back.
pub const AGENT_VERSION_FILTER_ONE_VALUE: &str =
    "AgentVersion filter may contain only one value.";

/// The most tag keys one managed-node describe may narrow by.
///
/// RECORDED BEHAVIOUR (corpus `simparity-wire-aws-v1`, fixture
/// `ssm-describe-instance-properties-filters-with-operator-count`): a describe naming six
/// tag keys is refused 400 `ValidationException` stating the count the request came to and
/// this ceiling, while the filter list's own modelled length admits far more entries — so
/// the ceiling is on the TAG KEYS a request names rather than on the list.
pub const MAX_NODE_TAG_FILTER_KEYS: usize = 5;

/// Why a managed-node describe narrows by more tag keys than it may
/// ([`MAX_NODE_TAG_FILTER_KEYS`]), or `None` when it names no more than that.
///
/// A filter keyed `tag:{keyname}` names the ONE tag key written after the colon, and a
/// [`TAG_KEY_FILTER_KEY`] filter names one per value it carries — each value of that filter
/// IS a tag key ("Valid tag examples: `Key=tag-key,Values=Purpose`") — so the tag keys a
/// filter list names is the sum over both forms. The refusal states the count the request
/// came to, taken from the request, and the ceiling.
pub fn tag_filter_key_count_rejection<'a>(
    filters: impl IntoIterator<Item = (&'a str, &'a [String])>,
) -> Option<String> {
    let mut named = 0usize;
    for (key, values) in filters {
        if key == TAG_KEY_FILTER_KEY {
            named = named.saturating_add(values.len());
        } else if is_tag_filter_key(key) {
            named = named.saturating_add(1);
        }
    }
    (named > MAX_NODE_TAG_FILTER_KEYS).then(|| {
        format!("The number of tag keys was {named}. Max: {MAX_NODE_TAG_FILTER_KEYS}.")
    })
}

/// Whether `id` is an activation id — the modelled `ActivationId` pattern
/// `^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$`.
pub fn is_activation_id(id: &str) -> bool {
    let mut groups = id.split('-');
    for width in [8usize, 4, 4, 4, 12] {
        let Some(group) = groups.next() else {
            return false;
        };
        if group.len() != width || !group.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
            return false;
        }
    }
    groups.next().is_none()
}

/// The filter key a managed-node describe selects on the activation a node registered
/// with — one of the modelled `InstancePropertyFilterKey` values, and one of the keys
/// `InstanceInformationStringFilter$Key` publishes.
pub const ACTIVATION_IDS_FILTER_KEY: &str = "ActivationIds";

/// Which values of an [`ACTIVATION_IDS_FILTER_KEY`] filter are not activation ids, in the
/// order the request listed them ([`is_activation_id`] is this crate's one reading of
/// that shape).
///
/// A value a filter may be served with has to be a value the member it filters can hold,
/// and an activation id is a member the model constrains by pattern — so a value outside
/// it names no activation that could ever exist, which is a different answer from a
/// well-formed id no node has registered with.
pub fn malformed_activation_ids(values: &[String]) -> Vec<&str> {
    values
        .iter()
        .map(String::as_str)
        .filter(|value| !is_activation_id(value))
        .collect()
}

/// How a describe refuses the activation-id filter values that are not activation ids:
/// the fixed text plus the rejected values themselves, taken from the request in the
/// order it listed them.
pub fn invalid_activation_ids_message(rejected: &[&str]) -> String {
    format!("Invalid Activation Ids {}", rejected.join(", "))
}

/// Why `value` is not a value the node attribute `key` filters could hold, or `None`
/// when it could be one.
///
/// The rule is one sentence: a filter value is refused only where the key names an attribute
/// whose value SET this API publishes, and then only for a value outside that set
/// ([`node_filter_key_value_set`]) — the five keys the filter-key doc lists valid values for
/// ("Valid values for the `PingStatus` filter key: Online | ConnectionLost | Inactive
/// (deprecated)" and its siblings, `InstanceInformationStringFilter$Key`). A caller reading
/// that list is told which values the key takes, so a value outside it names nothing the
/// attribute could hold.
///
/// Every OTHER key names an attribute whose values the API publishes no set for — the agent
/// build a node reports, the role it assumes, the source it came from, a tag — and a value of
/// one of those is NOT refused however it is spelled: it selects the nodes that hold it, which
/// is no node when none does. RECORDED BEHAVIOUR (corpus `simparity-wire-aws-v1`, fixtures
/// `ssm-instance-information-legacy-filter-value-length-bound` step `task#2` and
/// `ssm-instance-property-filter-value-length-bounds` step `task#1`): a managed-node describe
/// filtering on `AgentVersion` with a value that is no agent build at all — a bare digit, and
/// a run of digits far past any version — is SERVED, reporting the nodes that hold it. What a
/// value has to satisfy to be CARRIED at all is the filter value's own shape, which the
/// boundary refusal states (`crate::service::refusal`).
///
/// An [`ACTIVATION_IDS_FILTER_KEY`] value is not answered here either: a value that is not
/// an activation id has its OWN modelled error, which names the activation rather than the
/// filter ([`malformed_activation_ids`] and [`invalid_activation_ids_message`]), so the
/// caller checks that key before reaching this — the same way it checks a node id.
pub fn node_filter_value_rejection(key: &str, value: &str) -> Option<String> {
    let catalog = node_filter_key_value_set(key)?;
    (!catalog.contains(&value)).then(|| node_filter_value_set_rejection(key, catalog))
}
