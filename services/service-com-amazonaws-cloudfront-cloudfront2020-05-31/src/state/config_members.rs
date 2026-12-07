// SPDX-License-Identifier: CC0-1.0

//! The judgement a submitted `DistributionConfig`'s OWN MEMBERS are admitted by.
//!
//! One rule for the whole document: a member is stored only where the value it carries is
//! inside the domain CloudFront documents for that member and agrees with the members it
//! depends on, and a configuration carrying a value outside it is refused with the error the
//! model declares for THAT member — before anything is minted, stored or replaced. Every
//! payload that writes a whole `DistributionConfig` is held to it
//! ([`config_member_refusal`] from the stateless half, [`absent_trusted_key_group`] for the
//! one reference that is resolved against the account's records), so a create and an update
//! cannot drift apart and nothing reaches the store that a read would answer as valid.
//!
//! The rules, each with what states it:
//!
//! * the published per-list quotas a configuration's own counts are bounded by — the
//!   alternate domain names, origins, origin groups and origin custom headers of a
//!   distribution, and the cookie names, headers and query string keys of one cache
//!   behaviour's legacy cache key;
//! * `DistributionConfig$DefaultRootObject` names "the object name or a path to the object
//!   name", and the service states the characters such a name may carry
//!   ([`DEFAULT_ROOT_OBJECT_CHARACTERS`]) and the length it may reach
//!   ([`MAX_DEFAULT_ROOT_OBJECT`]) — a value outside either names no object;
//! * `CustomErrorResponse` "controls whether CloudFront replaces HTTP status codes in the 4xx
//!   and 5xx range with custom error messages": `ErrorCode` is such a status, `ResponseCode`
//!   is the status "CloudFront returns to the viewer along with the custom error page" — an
//!   HTTP status code — and `ResponsePagePath` is "the path to the custom error page", a
//!   relative path beginning with a slash and carrying nothing a URL path has to have
//!   percent-encoded;
//! * a member documented as an amount of time in SECONDS states a span, and no span is negative
//!   ([`duration_members`] lists them and the sentences that make them durations), so a negative
//!   value names no duration the configuration could run under;
//! * an origin's response and keep-alive timeouts each document the seconds they admit ("the
//!   minimum timeout is 1 second, the maximum is 120 seconds" — [`ORIGIN_TIMEOUT_SECONDS`]), so a
//!   value outside that range is a timeout no origin could be reached under and is refused with
//!   the error the model declares for that member ([`origin_timeout_refusal`]);
//! * an origin's CONNECTION members document the values they admit the same way — "the minimum
//!   number is 1, the maximum is 3" for `Origin$ConnectionAttempts`
//!   ([`ORIGIN_CONNECTION_ATTEMPTS`]) and "the minimum timeout is 1 second, the maximum is 10
//!   seconds" for `Origin$ConnectionTimeout` ([`ORIGIN_CONNECTION_TIMEOUT_SECONDS`]) — so a
//!   value outside either names no connection CloudFront would make to that origin
//!   ([`origin_connection_refusal`]);
//! * `OriginGroupFailoverCriteria$StatusCodes` are the statuses that "will trigger CloudFront to
//!   failover to the second origin", and the service fails over on the statuses
//!   [`ORIGIN_GROUP_FAILOVER_STATUS_CODES`] names — a criteria naming any other describes a
//!   failover that could never happen ([`origin_group_status_code_refusal`]);
//! * `GeoRestriction` states the agreement between its members: the `Location` items "specify
//!   the countries" a `whitelist` or a `blacklist` covers, and "when it is not enabled,
//!   `Quantity` is `0`, and you can omit `Items`" — so an enabled restriction covering no
//!   country, and a disabled one naming countries, are both unusable; each `Location` is "a
//!   two-letter, uppercase country code" of `ISO 3166-1-alpha-2`;
//! * `ForwardedValues$QueryString`: "if you specify `false` for `QueryString`, CloudFront
//!   doesn't forward any query string parameters to the origin, and doesn't cache based on
//!   query string parameters" — so query string cache keys stated beside it key the cache on
//!   parameters that never reach the cache key at all;
//! * a cache behaviour caches under ONE of two cache keys, and the configuration has to state
//!   one of them: "a `DefaultCacheBehavior` must include either a `CachePolicyId` or
//!   `ForwardedValues`", so a behaviour that attaches no cache policy caches under the
//!   deprecated group and states the two members of it the service supplies nothing for
//!   ([`missing_legacy_cache_key_member`]);
//! * a cache behaviour's three TTLs are ordered, pair by pair ([`ttl_order_message`]) — the
//!   same rule [`super::TTL_ORDER_MESSAGE`] states for a cache policy's three;
//! * `CacheBehavior$TargetOriginId` is "the value of the `ID` field of the origin that you
//!   want CloudFront to route requests to", so it resolves against the `Origins` and
//!   `OriginGroups` of the SAME configuration;
//! * `DistributionConfig$Comment` "cannot be longer than 128 characters"
//!   ([`MAX_DISTRIBUTION_COMMENT`]), the bound every comment of this service states;
//! * `CacheTagConfig$HeaderName` is "the name of the HTTP header that your origin includes in
//!   responses", so it is written as a header field name ([`is_http_token`]) — a value that is
//!   not names a header no origin could send;
//! * `OriginCustomHeader$HeaderName` is "the name of a header that you want CloudFront to send
//!   to your origin", and the service documents the headers it will not add for one
//!   ([`RESERVED_ORIGIN_CUSTOM_HEADERS`]) beside the namespace it keeps for its own
//!   ([`RESERVED_ORIGIN_CUSTOM_HEADER_PREFIXES`]);
//! * `TrustedKeyGroups$Items` are "the identifiers of key groups" whose public keys verify a
//!   signed URL, so each one resolves against the key groups the account holds.
//!
//! The parent module holds the records these configurations are stored on; nothing here
//! mutates anything.

use super::*;

/// What a submitted distribution configuration is refused with, named by the MODELLED error
/// shape the refusal carries.
///
/// Every operation that writes a whole `DistributionConfig` declares all of these, so a
/// handler maps a variant onto its own operation's error enum and nothing here names one
/// operation's channel.
#[derive(Debug, Clone)]
pub enum ConfigMemberRefusal {
    /// `TooManyDistributionCNAMEs` (HTTP 400): more alternate domain names than
    /// [`MAX_DISTRIBUTION_CNAMES`].
    TooManyDistributionCNAMEs(crate::ops::types::TooManyDistributionCNAMEs),
    /// `TooManyOrigins` (HTTP 400): more origins than [`MAX_ORIGINS_PER_DISTRIBUTION`].
    TooManyOrigins(crate::ops::types::TooManyOrigins),
    /// `TooManyOriginGroupsPerDistribution` (HTTP 400): more origin groups than
    /// [`MAX_ORIGIN_GROUPS_PER_DISTRIBUTION`].
    TooManyOriginGroupsPerDistribution(crate::ops::types::TooManyOriginGroupsPerDistribution),
    /// `TooManyOriginCustomHeaders` (HTTP 400): more origin custom headers than
    /// [`MAX_ORIGIN_CUSTOM_HEADERS`].
    TooManyOriginCustomHeaders(crate::ops::types::TooManyOriginCustomHeaders),
    /// `TooManyCookieNamesInWhiteList` (HTTP 400): one behaviour whitelists more cookie
    /// names than [`MAX_WHITELISTED_COOKIE_NAMES`].
    TooManyCookieNamesInWhiteList(crate::ops::types::TooManyCookieNamesInWhiteList),
    /// `TooManyHeadersInForwardedValues` (HTTP 400): one behaviour forwards more headers
    /// than [`MAX_FORWARDED_HEADERS`].
    TooManyHeadersInForwardedValues(crate::ops::types::TooManyHeadersInForwardedValues),
    /// `TooManyQueryStringParameters` (HTTP 400): one behaviour keys on more query string
    /// parameters than [`MAX_QUERY_STRING_CACHE_KEYS`].
    TooManyQueryStringParameters(crate::ops::types::TooManyQueryStringParameters),
    /// `InvalidDefaultRootObject` (HTTP 400): the default root object names no object.
    InvalidDefaultRootObject(crate::ops::types::InvalidDefaultRootObject),
    /// `InvalidGeoRestrictionParameter` (HTTP 400): the geographic restriction's members
    /// disagree about whether it restricts anything.
    InvalidGeoRestrictionParameter(crate::ops::types::InvalidGeoRestrictionParameter),
    /// `InvalidLocationCode` (HTTP 400): a geographic restriction names something that is no
    /// country code.
    InvalidLocationCode(crate::ops::types::InvalidLocationCode),
    /// `InvalidTTLOrder` (HTTP 400): a behaviour's three TTLs are not ordered.
    InvalidTTLOrder(crate::ops::types::InvalidTTLOrder),
    /// `NoSuchOrigin` (HTTP 404): a cache behaviour targets an origin the configuration does
    /// not carry.
    NoSuchOrigin(crate::ops::types::NoSuchOrigin),
    /// `NoSuchCachePolicy` (HTTP 404): a cache behaviour attaches a cache policy no readable
    /// policy answers to (see [`unresolved_config_reference`]).
    NoSuchCachePolicy(crate::ops::types::NoSuchCachePolicy),
    /// `NoSuchOriginRequestPolicy` (HTTP 404): a cache behaviour attaches an origin request
    /// policy no readable policy answers to (see [`unresolved_config_reference`]).
    NoSuchOriginRequestPolicy(crate::ops::types::NoSuchOriginRequestPolicy),
    /// `NoSuchResponseHeadersPolicy` (HTTP 404): a cache behaviour attaches a response
    /// headers policy no readable policy answers to (see [`unresolved_config_reference`]).
    NoSuchResponseHeadersPolicy(crate::ops::types::NoSuchResponseHeadersPolicy),
    /// `NoSuchRealtimeLogConfig` (HTTP 404): a cache behaviour sends its logs through a
    /// real-time log configuration ARN the account holds none for (see
    /// [`unresolved_config_reference`]).
    NoSuchRealtimeLogConfig(crate::ops::types::NoSuchRealtimeLogConfig),
    /// `NoSuchFieldLevelEncryptionConfig` (HTTP 404): a cache behaviour encrypts fields under
    /// a field-level encryption configuration the account does not hold (see
    /// [`unresolved_config_reference`]).
    NoSuchFieldLevelEncryptionConfig(crate::ops::types::NoSuchFieldLevelEncryptionConfig),
    /// `TrustedKeyGroupDoesNotExist` (HTTP 400): a behaviour trusts a key group the account
    /// does not hold.
    TrustedKeyGroupDoesNotExist(crate::ops::types::TrustedKeyGroupDoesNotExist),
    /// `InvalidOriginReadTimeout` (HTTP 400): an origin is given a response timeout outside
    /// the seconds the member admits ([`origin_timeout_refusal`]).
    InvalidOriginReadTimeout(crate::ops::types::InvalidOriginReadTimeout),
    /// `InvalidOriginKeepaliveTimeout` (HTTP 400): an origin is given a keep-alive timeout
    /// outside the seconds the member admits ([`origin_timeout_refusal`]).
    InvalidOriginKeepaliveTimeout(crate::ops::types::InvalidOriginKeepaliveTimeout),
    /// `InvalidArgument` (HTTP 400): a member whose value CloudFront refuses as the
    /// PARAMETER it arrived in ([`invalid_parameter`]) rather than under a code of its own.
    InvalidArgument(crate::ops::types::InvalidArgument),
}

/// The refusal a member whose value CloudFront cannot read carries: the modelled
/// `InvalidArgument`, naming the PARAMETER that carried it.
///
/// The sentence states which parameter the caller has to fix and nothing else — not the value
/// it carried, nor the domain it is outside of — and it is the form this service's refusals of
/// an unusable parameter already take (`super::invalid_function_association_message` names
/// its parameter the same way). Recorded behaviour: the condition is served as the
/// `InvalidArgument` every distribution-writing operation models rather than under a code
/// named for the member.
pub fn invalid_parameter(parameter: &str) -> ConfigMemberRefusal {
    ConfigMemberRefusal::InvalidArgument(crate::ops::types::InvalidArgument {
        message: Some(invalid_parameter_message(parameter)),
    })
}

/// The refusal a member whose value CloudFront can read and will not take carries: the modelled
/// `InvalidArgument`, naming the PARAMETER that carried it and the fact that its value is outside
/// the range the member admits ([`super::parameter_out_of_range_message`]).
///
/// The companion of [`invalid_parameter`] for a value that is the right KIND of thing and outside
/// the domain of the member — an amount of time that is no duration, a number outside the range
/// its member admits — so the two sentences cannot drift apart between the members they refuse.
pub fn parameter_out_of_range(parameter: &str) -> ConfigMemberRefusal {
    ConfigMemberRefusal::InvalidArgument(crate::ops::types::InvalidArgument {
        message: Some(parameter_out_of_range_message(parameter)),
    })
}

/// The refusal a member the submitted document had to state and did not carries: the modelled
/// `InvalidArgument`, naming the PARAMETER that is absent
/// ([`super::parameter_required_message`]).
///
/// The companion of [`invalid_parameter`] for a member that is MISSING rather than one whose
/// value CloudFront will not take, so the two sentences cannot drift apart between the members
/// they refuse.
pub fn parameter_required(parameter: &str) -> ConfigMemberRefusal {
    ConfigMemberRefusal::InvalidArgument(crate::ops::types::InvalidArgument {
        message: Some(parameter_required_message(parameter)),
    })
}

/// The most origins ONE distribution's configuration may state.
///
/// RECORDED behaviour, which is where this number comes from: the service creates a
/// distribution whose configuration states exactly this many origins and reports every one of
/// them back, and refuses one stating one more. The figure the Developer Guide's "Quotas" page
/// carries for this list is an adjustable default, so it is the recording rather than that
/// page that fixes the bound here — do not "correct" this constant to a smaller published one.
/// Over it, the refusal is the modelled `TooManyOrigins`.
pub const MAX_ORIGINS_PER_DISTRIBUTION: usize = 100;

/// The most origin groups ONE distribution's configuration may state.
///
/// CloudFront's published quota is 10 origin groups per distribution ("Quotas", the general
/// quotas on distributions). Over it, the refusal is the modelled
/// `TooManyOriginGroupsPerDistribution`.
pub const MAX_ORIGIN_GROUPS_PER_DISTRIBUTION: usize = 10;

/// The most origin custom headers ONE distribution's configuration may state, counted across
/// its origins.
///
/// CloudFront's published quota is 10 custom headers that you can configure CloudFront to
/// forward to the origin ("Quotas", the headers quotas), and the modelled refusal names the
/// same scope — "more OriginCustomHeaders than allowed per distribution" — so the count is
/// the one the whole configuration states rather than one origin's.
pub const MAX_ORIGIN_CUSTOM_HEADERS: usize = 10;

/// The most cookie names ONE cache behaviour may whitelist in its legacy cache key.
///
/// CloudFront's published quota is 10 cookies per cache behaviour ("Quotas", the cache-key
/// quotas), and the modelled refusal names that scope: "more cookie names in the whitelist
/// than are allowed per cache behavior".
pub const MAX_WHITELISTED_COOKIE_NAMES: usize = 10;

/// The most headers ONE cache behaviour may forward in its legacy cache key: the same
/// published quota [`MAX_WHITELISTED_COOKIE_NAMES`] states for cookies, under
/// `TooManyHeadersInForwardedValues`.
pub const MAX_FORWARDED_HEADERS: usize = 10;

/// The most query string parameters ONE cache behaviour may key its cache on in its legacy
/// cache key: the same published quota [`MAX_WHITELISTED_COOKIE_NAMES`] states for cookies,
/// under `TooManyQueryStringParameters`.
pub const MAX_QUERY_STRING_CACHE_KEYS: usize = 10;

/// The longest a default root object's name may be.
///
/// `DistributionConfig$DefaultRootObject` is "the object name or a path to the object name",
/// and the modelled refusal is about the FILE NAME — "the default root object file name is
/// too big or contains an invalid character" — so the bound is CloudFront's published
/// maximum of 255 characters for it. The model carries no `@length`, so nothing refuses a
/// longer one before a handler runs.
pub const MAX_DEFAULT_ROOT_OBJECT: usize = 255;

/// The lowest number that is an HTTP status code, and the highest: "the status code consists
/// of three digits", the first of which names one of the five classes (RFC 9110).
pub const HTTP_STATUS_CODES: std::ops::RangeInclusive<i32> = 100..=599;

/// The status codes a custom error response is stated FOR: `CustomErrorResponse` "controls
/// whether CloudFront replaces HTTP status codes in the 4xx and 5xx range with custom error
/// messages", so an `ErrorCode` outside that range names a response CloudFront replaces
/// nothing for.
pub const CUSTOM_ERROR_STATUS_CODES: std::ops::RangeInclusive<i32> = 400..=599;

/// The refusal `config` carries in its OWN MEMBERS, with nothing of the store or of another
/// service read, or `None` when every member is inside the domain documented for it.
///
/// The counts come first — a configuration past a published quota is refused on its size
/// before any of its values is read — then the member values, then the one reference a
/// configuration resolves against ITSELF (the origin a cache behaviour targets), and LAST the
/// one member the service demands of a document that left it out. The order is what decides
/// which refusal a configuration carrying several faults is answered with, and it is stated
/// once here so every handler answers the same one.
///
/// A member the document STATES is judged before a member it does not: every value the
/// configuration carries is weighed against the domain documented for the member that carried
/// it, and only a configuration whose stated members are all inside their domains is asked for
/// a member it left out ([`missing_legacy_cache_key_member`], the one member of this document
/// the service demands rather than the model). Recorded behaviour: a configuration whose
/// `Comment` is past the documented 128 characters AND whose default cache behaviour states
/// neither a cache policy nor the deprecated cache key is refused for the COMMENT — "The
/// parameter Comment is too big." — rather than for the absent `MinTTL`, so the caller is told
/// about the value it sent before it is told about a value it did not send.
///
/// The ORIGIN a cache behaviour targets is resolved BEFORE the cache key that behaviour
/// caches under is demanded of it: a behaviour whose `TargetOriginId` names nothing the
/// configuration carries describes no route at all, so the reference is what the service
/// answers of such a behaviour rather than a member of the cache key it would have cached the
/// route's responses under. Recorded behaviour: a configuration whose behaviour both targets
/// an absent origin and states no cache key is refused with `NoSuchOrigin`. Where that
/// reference sits relative to the three member VALUES read after it is not pinned by any
/// recording — nothing records a configuration that both targets an absent origin and carries
/// a value outside its member's domain — so that much of this order is arbitrary rather than
/// stated behaviour.
pub fn config_member_refusal(config: &DistributionConfig) -> Option<ConfigMemberRefusal> {
    if let Some(refusal) = config_count_refusal(config) {
        return Some(refusal);
    }
    if let Some(refusal) = default_root_object_refusal(config) {
        return Some(refusal);
    }
    if let Some(refusal) = custom_error_response_refusal(config) {
        return Some(refusal);
    }
    if let Some(refusal) = duration_member_refusal(config) {
        return Some(refusal);
    }
    if let Some(refusal) = origin_timeout_refusal(config) {
        return Some(refusal);
    }
    if let Some(refusal) = origin_connection_refusal(config) {
        return Some(refusal);
    }
    if let Some(refusal) = origin_group_status_code_refusal(config) {
        return Some(refusal);
    }
    if let Some(refusal) = geo_restriction_refusal(config) {
        return Some(refusal);
    }
    if let Some(refusal) = behavior_member_refusal(config) {
        return Some(refusal);
    }
    if let Some(refusal) = unresolved_target_origin(config).map(|_| {
        ConfigMemberRefusal::NoSuchOrigin(crate::ops::types::NoSuchOrigin {
            message: Some(NO_SUCH_ORIGIN_MESSAGE.to_string()),
        })
    }) {
        return Some(refusal);
    }
    if let Some(refusal) = comment_refusal(config) {
        return Some(refusal);
    }
    if let Some(refusal) = cache_tag_config_refusal(config) {
        return Some(refusal);
    }
    if let Some(refusal) = origin_custom_header_refusal(config) {
        return Some(refusal);
    }
    missing_legacy_cache_key_member(config).map(parameter_required)
}

/// The first count in `config` past the published quota for that list, or `None`.
fn config_count_refusal(config: &DistributionConfig) -> Option<ConfigMemberRefusal> {
    let aliases = config
        .aliases
        .as_ref()
        .map_or(0, |aliases| items_len(&aliases.items));
    if aliases > MAX_DISTRIBUTION_CNAMES {
        return Some(ConfigMemberRefusal::TooManyDistributionCNAMEs(
            crate::ops::types::TooManyDistributionCNAMEs {
                message: Some(TOO_MANY_DISTRIBUTION_CNAMES_MESSAGE.to_string()),
            },
        ));
    }
    if config.origins.items.len() > MAX_ORIGINS_PER_DISTRIBUTION {
        return Some(ConfigMemberRefusal::TooManyOrigins(
            crate::ops::types::TooManyOrigins {
                message: Some(TOO_MANY_ORIGINS_MESSAGE.to_string()),
            },
        ));
    }
    let origin_groups = config
        .origin_groups
        .as_ref()
        .map_or(0, |groups| items_len(&groups.items));
    if origin_groups > MAX_ORIGIN_GROUPS_PER_DISTRIBUTION {
        return Some(ConfigMemberRefusal::TooManyOriginGroupsPerDistribution(
            crate::ops::types::TooManyOriginGroupsPerDistribution {
                message: Some(TOO_MANY_ORIGIN_GROUPS_MESSAGE.to_string()),
            },
        ));
    }
    let custom_headers: usize = config
        .origins
        .items
        .iter()
        .filter_map(|origin| origin.custom_headers.as_ref())
        .map(|headers| items_len(&headers.items))
        .sum();
    if custom_headers > MAX_ORIGIN_CUSTOM_HEADERS {
        return Some(ConfigMemberRefusal::TooManyOriginCustomHeaders(
            crate::ops::types::TooManyOriginCustomHeaders {
                message: Some(TOO_MANY_ORIGIN_CUSTOM_HEADERS_MESSAGE.to_string()),
            },
        ));
    }

    // The legacy cache key's three lists, which are bounded PER CACHE BEHAVIOUR: each
    // behaviour states its own, so the count weighed is that behaviour's.
    for behavior in behavior_members(config) {
        let Some(forwarded) = behavior.forwarded_values else {
            continue;
        };
        let cookies = forwarded
            .cookies
            .whitelisted_names
            .as_ref()
            .map_or(0, |names| items_len(&names.items));
        if cookies > MAX_WHITELISTED_COOKIE_NAMES {
            return Some(ConfigMemberRefusal::TooManyCookieNamesInWhiteList(
                crate::ops::types::TooManyCookieNamesInWhiteList {
                    message: Some(TOO_MANY_COOKIE_NAMES_MESSAGE.to_string()),
                },
            ));
        }
        let headers = forwarded
            .headers
            .as_ref()
            .map_or(0, |headers| items_len(&headers.items));
        if headers > MAX_FORWARDED_HEADERS {
            return Some(ConfigMemberRefusal::TooManyHeadersInForwardedValues(
                crate::ops::types::TooManyHeadersInForwardedValues {
                    message: Some(TOO_MANY_HEADERS_IN_FORWARDED_VALUES_MESSAGE.to_string()),
                },
            ));
        }
        let keys = forwarded
            .query_string_cache_keys
            .as_ref()
            .map_or(0, |keys| items_len(&keys.items));
        if keys > MAX_QUERY_STRING_CACHE_KEYS {
            return Some(ConfigMemberRefusal::TooManyQueryStringParameters(
                crate::ops::types::TooManyQueryStringParameters {
                    message: Some(TOO_MANY_QUERY_STRING_PARAMETERS_MESSAGE.to_string()),
                },
            ));
        }
    }

    None
}

/// The refusal `config`'s `DefaultRootObject` carries, or `None` when it names an object —
/// or no object at all, which is what the empty element asks for ("if you don't want to
/// specify a default root object … include an empty `DefaultRootObject` element").
fn default_root_object_refusal(config: &DistributionConfig) -> Option<ConfigMemberRefusal> {
    let object = config.default_root_object.as_deref().unwrap_or_default();
    if object.is_empty() {
        return None;
    }
    let message = if object.chars().count() > MAX_DEFAULT_ROOT_OBJECT {
        format!(
            "The parameter DefaultRootObject cannot be longer than \
             {MAX_DEFAULT_ROOT_OBJECT} characters."
        )
    } else if !object.chars().all(|character| {
        character.is_ascii_alphanumeric() || DEFAULT_ROOT_OBJECT_CHARACTERS.contains(character)
    }) {
        INVALID_DEFAULT_ROOT_OBJECT_CHARACTERS_MESSAGE.to_string()
    } else {
        return None;
    };
    Some(ConfigMemberRefusal::InvalidDefaultRootObject(
        crate::ops::types::InvalidDefaultRootObject {
            message: Some(message),
        },
    ))
}

/// The refusal the first unusable member of `config`'s custom error responses carries, or
/// `None` when every one of them is usable.
///
/// The three members are read in the order the shape declares them — the status the response
/// is stated for, the page it returns and the status it returns — so a response carrying more
/// than one fault is refused for the first one.
fn custom_error_response_refusal(config: &DistributionConfig) -> Option<ConfigMemberRefusal> {
    let responses = config.custom_error_responses.as_ref()?;
    for response in responses.items.as_deref().unwrap_or_default() {
        if !CUSTOM_ERROR_STATUS_CODES.contains(&response.error_code) {
            return Some(invalid_parameter("ErrorCode"));
        }
        let page = response.response_page_path.as_deref().unwrap_or_default();
        if !page.is_empty() && (!page.starts_with('/') || !is_unencoded_path(page)) {
            return Some(invalid_parameter("ResponsePagePath"));
        }
        let status = response.response_code.as_deref().unwrap_or_default();
        let is_status_code = status
            .parse::<i32>()
            .is_ok_and(|code| HTTP_STATUS_CODES.contains(&code));
        if !status.is_empty() && !is_status_code {
            return Some(invalid_parameter("ResponseCode"));
        }
    }
    None
}

/// The refusal the first member of `config` that states an amount of time in SECONDS outside
/// the durations there are carries, or `None` when every one of them states a duration.
///
/// A member documented as "the … amount of time, in seconds" states a SPAN, and no span is
/// negative, so a negative value names no duration at all. The model puts no `@range` on the
/// integral types these members target, so nothing refuses such a value before a handler runs,
/// and CloudFront answers it against the PARAMETER that carried it
/// ([`super::parameter_out_of_range_message`]) rather than under a code of its own.
fn duration_member_refusal(config: &DistributionConfig) -> Option<ConfigMemberRefusal> {
    duration_members(config)
        .into_iter()
        .find(|(_, seconds)| *seconds < 0)
        .map(|(parameter, _)| parameter_out_of_range(parameter))
}

/// The seconds an origin's response timeout and keep-alive timeout may name.
///
/// Every origin configuration states the same bounds for them: `OriginReadTimeout` is "how
/// long, in seconds, CloudFront waits for a response from the origin … the minimum timeout is
/// 1 second, the maximum is 120 seconds", and `OriginKeepaliveTimeout` is "how long, in
/// seconds, CloudFront persists its connection to the origin … the minimum timeout is 1
/// second, the maximum is 120 seconds" — stated in those words on `CustomOriginConfig`, on
/// `S3OriginConfig` (the read timeout) and on `VpcOriginConfig`, so the range is read from
/// here for all three rather than restated per origin kind.
pub const ORIGIN_TIMEOUT_SECONDS: std::ops::RangeInclusive<i32> = 1..=120;

/// The name CloudFront's refusal of an origin's response timeout carries, as the service
/// words the member in that sentence.
pub const ORIGIN_READ_TIMEOUT_PARAMETER: &str = "originReadTimeout";

/// The name CloudFront's refusal of an origin's keep-alive timeout carries, worded the way
/// [`ORIGIN_READ_TIMEOUT_PARAMETER`] is.
pub const ORIGIN_KEEPALIVE_TIMEOUT_PARAMETER: &str = "originKeepaliveTimeout";

/// The sentence CloudFront refuses an origin TIMEOUT outside the seconds its member admits
/// with: fixed text around the name of the member, and nothing of the value it carried or of
/// the range itself.
///
/// Recorded behaviour, and ONE template for both timeouts, so neither of the two modelled
/// refusals words the same condition differently.
pub fn origin_timeout_out_of_range_message(parameter: &str) -> String {
    format!("Your request of setting {parameter} is not within the valid range.")
}

/// The refusal the first origin of `config` whose response or keep-alive timeout is outside
/// [`ORIGIN_TIMEOUT_SECONDS`] carries, or `None` when every timeout every origin states is
/// inside it.
///
/// Each of the two timeouts has a modelled error of its OWN — `InvalidOriginReadTimeout`
/// ("The read timeout specified for the origin is not valid.") and
/// `InvalidOriginKeepaliveTimeout` ("The keep alive timeout specified for the origin is not
/// valid."), both HTTP 400 and both declared by every operation that writes a whole
/// `DistributionConfig` — so a value outside the member's range is answered under that code
/// rather than as an unusable parameter.
///
/// The timeouts are read in the order the shapes declare them, over all three kinds of origin
/// configuration, since the bounds belong to the MEMBER rather than to the kind of origin that
/// carries it — EVERY value outside the range the member documents, a negative one included.
/// A negative timeout of a CUSTOM origin is answered before this rule is reached, by the span
/// rule above ([`duration_member_refusal`]) over the duration members that one enumerates; the
/// range here is what covers the same member on the other two kinds of origin, and the whole
/// range on all three.
fn origin_timeout_refusal(config: &DistributionConfig) -> Option<ConfigMemberRefusal> {
    for origin in &config.origins.items {
        let s3 = origin.s3_origin_config.as_ref();
        let custom = origin.custom_origin_config.as_ref();
        let vpc = origin.vpc_origin_config.as_ref();
        let read = [
            s3.and_then(|s3| s3.origin_read_timeout),
            custom.and_then(|custom| custom.origin_read_timeout),
            vpc.and_then(|vpc| vpc.origin_read_timeout),
        ];
        if read.into_iter().flatten().any(outside_origin_timeouts) {
            return Some(ConfigMemberRefusal::InvalidOriginReadTimeout(
                crate::ops::types::InvalidOriginReadTimeout {
                    message: Some(origin_timeout_out_of_range_message(
                        ORIGIN_READ_TIMEOUT_PARAMETER,
                    )),
                },
            ));
        }
        let keepalive = [
            custom.and_then(|custom| custom.origin_keepalive_timeout),
            vpc.and_then(|vpc| vpc.origin_keepalive_timeout),
        ];
        if keepalive.into_iter().flatten().any(outside_origin_timeouts) {
            return Some(ConfigMemberRefusal::InvalidOriginKeepaliveTimeout(
                crate::ops::types::InvalidOriginKeepaliveTimeout {
                    message: Some(origin_timeout_out_of_range_message(
                        ORIGIN_KEEPALIVE_TIMEOUT_PARAMETER,
                    )),
                },
            ));
        }
    }
    None
}

/// Whether `seconds` is outside the timeout an origin may be given
/// ([`ORIGIN_TIMEOUT_SECONDS`]).
fn outside_origin_timeouts(seconds: i32) -> bool {
    !ORIGIN_TIMEOUT_SECONDS.contains(&seconds)
}

/// The times CloudFront attempts to connect to one origin.
///
/// `Origin$ConnectionAttempts` states the range itself: "The number of times that CloudFront
/// attempts to connect to the origin. The minimum number is 1, the maximum is 3, and the
/// default (if you don't specify otherwise) is 3" — so the bound is the member's own
/// documentation rather than a figure chosen here, and the default
/// ([`super::DEFAULT_CONNECTION_ATTEMPTS`]) is the top of it.
pub const ORIGIN_CONNECTION_ATTEMPTS: std::ops::RangeInclusive<i32> = 1..=3;

/// The seconds CloudFront waits for a connection to one origin to be established.
///
/// `Origin$ConnectionTimeout` states the range itself: "The number of seconds that CloudFront
/// waits when trying to establish a connection to the origin. The minimum timeout is 1 second,
/// the maximum is 10 seconds, and the default (if you don't specify otherwise) is 10 seconds"
/// — the same reading [`ORIGIN_CONNECTION_ATTEMPTS`] takes of its member, and the default
/// ([`super::DEFAULT_CONNECTION_TIMEOUT`]) is the top of it.
pub const ORIGIN_CONNECTION_TIMEOUT_SECONDS: std::ops::RangeInclusive<i32> = 1..=10;

/// The name CloudFront's refusal of `Origin$ConnectionAttempts` carries, as the service words
/// the member in that sentence.
pub const ORIGIN_CONNECTION_ATTEMPTS_PARAMETER: &str = "Origin connection attempts";

/// The name CloudFront's refusal of `Origin$ConnectionTimeout` carries, worded the way
/// [`ORIGIN_CONNECTION_ATTEMPTS_PARAMETER`] is.
pub const ORIGIN_CONNECTION_TIMEOUT_PARAMETER: &str = "Origin connection timeout";

/// The sentence CloudFront refuses one of an origin's CONNECTION members outside the values its
/// member admits with: fixed text around the name of the member and the range the member
/// documents, and nothing of the value the request carried.
///
/// Recorded behaviour, and ONE template for both members, so neither of them words the same
/// condition differently. The bounds in the sentence are read from the range itself
/// ([`ORIGIN_CONNECTION_ATTEMPTS`], [`ORIGIN_CONNECTION_TIMEOUT_SECONDS`]), which is the one the
/// member's own documentation states. The two spaces before `out of range` are the service's own
/// spacing, as recorded — do not tidy them away, the sentence is compared verbatim.
pub fn origin_connection_out_of_range_message(
    parameter: &str,
    admitted: &std::ops::RangeInclusive<i32>,
) -> String {
    format!(
        "The parameter {parameter}  out of range: [{},{}].",
        admitted.start(),
        admitted.end()
    )
}

/// The refusal the first origin of `config` whose connection attempts or connection timeout is
/// outside the values that member admits carries, or `None` when every origin states values
/// inside them.
///
/// The two members belong to the ORIGIN rather than to a kind of origin configuration, so they
/// are read for every origin a configuration states, whichever kind it describes, and in the
/// order the shape declares them. The condition is served as the `InvalidArgument` every
/// distribution-writing operation models, naming the member and the range it admits
/// ([`origin_connection_out_of_range_message`]).
///
/// A NEGATIVE connection timeout is answered before this rule is reached, by the span rule
/// ([`duration_member_refusal`]) over the duration members that one enumerates — the same
/// precedence [`origin_timeout_refusal`] documents for an origin's response timeout — because
/// the seconds a connection is waited for are a duration first. The attempts are a COUNT rather
/// than a span, so every value outside the range the member documents, a negative one included,
/// is answered here.
fn origin_connection_refusal(config: &DistributionConfig) -> Option<ConfigMemberRefusal> {
    for origin in &config.origins.items {
        for (stated, parameter, admitted) in [
            (
                origin.connection_attempts,
                ORIGIN_CONNECTION_ATTEMPTS_PARAMETER,
                ORIGIN_CONNECTION_ATTEMPTS,
            ),
            (
                origin.connection_timeout,
                ORIGIN_CONNECTION_TIMEOUT_PARAMETER,
                ORIGIN_CONNECTION_TIMEOUT_SECONDS,
            ),
        ] {
            let Some(value) = stated else {
                continue;
            };
            if !admitted.contains(&value) {
                return Some(ConfigMemberRefusal::InvalidArgument(
                    crate::ops::types::InvalidArgument {
                        message: Some(origin_connection_out_of_range_message(
                            parameter, &admitted,
                        )),
                    },
                ));
            }
        }
    }
    None
}

/// The HTTP statuses an origin group FAILS OVER on.
///
/// `OriginGroupFailoverCriteria$StatusCodes` is "the status codes that, when returned from the
/// primary origin, will trigger CloudFront to failover to the second origin", and the service
/// states the set it will fail over on: a status outside it is one CloudFront never treats as
/// an origin failure, so a criteria naming one describes a failover that could not happen.
/// Recorded behaviour — the model puts no enumeration on the list — and the set is named in
/// the refusal itself ([`origin_group_status_codes_message`]).
pub const ORIGIN_GROUP_FAILOVER_STATUS_CODES: [i32; 9] =
    [400, 403, 404, 416, 429, 500, 502, 503, 504];

/// The sentence CloudFront refuses an origin group's failover criteria naming statuses it does
/// not fail over on with.
///
/// Every word is fixed text except the statuses the REQUEST named that are not failover
/// statuses, which are listed in the order the criteria stated them; the second list is the
/// service's own catalogue ([`ORIGIN_GROUP_FAILOVER_STATUS_CODES`]), the same values in the
/// order it publishes them.
pub fn origin_group_status_codes_message(rejected: &[i32]) -> String {
    format!(
        "The parameter StatusCodes cannot include [{}] status codes for an origin group. Valid \
         status codes are the following: [{}].",
        joined_status_codes(rejected),
        joined_status_codes(&ORIGIN_GROUP_FAILOVER_STATUS_CODES)
    )
}

/// `codes` as the refusal above lists them: each status in order, separated by a comma and a
/// space.
fn joined_status_codes(codes: &[i32]) -> String {
    codes
        .iter()
        .map(i32::to_string)
        .collect::<Vec<String>>()
        .join(", ")
}

/// The refusal the first origin group of `config` whose failover criteria name a status
/// CloudFront does not fail over on carries, or `None` when every status every group names is
/// one of [`ORIGIN_GROUP_FAILOVER_STATUS_CODES`].
///
/// The condition is served as the `InvalidArgument` every distribution-writing operation
/// models, naming the statuses the criteria stated that are not failover statuses.
fn origin_group_status_code_refusal(config: &DistributionConfig) -> Option<ConfigMemberRefusal> {
    let groups = config
        .origin_groups
        .as_ref()
        .map(|groups| groups.items.as_deref().unwrap_or_default())
        .unwrap_or_default();
    for group in groups {
        let rejected: Vec<i32> = group
            .failover_criteria
            .status_codes
            .items
            .iter()
            .copied()
            .filter(|status| !ORIGIN_GROUP_FAILOVER_STATUS_CODES.contains(status))
            .collect();
        if !rejected.is_empty() {
            return Some(ConfigMemberRefusal::InvalidArgument(
                crate::ops::types::InvalidArgument {
                    message: Some(origin_group_status_codes_message(&rejected)),
                },
            ));
        }
    }
    None
}

/// Every member of `config` that states an amount of time in seconds, each under the name the
/// WIRE reports it by, in the order the document carries them.
///
/// The members, each with the sentence that makes it a duration:
///
/// * `CustomErrorResponse$ErrorCachingMinTTL` — "the minimum amount of time, in seconds, that
///   you want CloudFront to cache the HTTP status code specified in `ErrorCode`";
/// * a cache behaviour's `MinTTL`, `DefaultTTL` and `MaxTTL` — "the {minimum,default,maximum}
///   amount of time that you want objects to stay in CloudFront caches", which the three of a
///   cache policy state the same way ([`super::cache_policy_config_invalid`] reads those);
/// * `CustomOriginConfig$OriginReadTimeout` and `$OriginKeepaliveTimeout` — "specifies how long,
///   in seconds, CloudFront waits for a response from the origin" and "how long, in seconds,
///   CloudFront persists its connection to the origin";
/// * `Origin$ConnectionTimeout` — "the number of seconds that CloudFront waits when trying to
///   establish a connection to the origin".
fn duration_members(config: &DistributionConfig) -> Vec<(&'static str, i64)> {
    let mut out = Vec::new();
    for response in config
        .custom_error_responses
        .as_ref()
        .map(|responses| responses.items.as_deref().unwrap_or_default())
        .unwrap_or_default()
    {
        if let Some(seconds) = response.error_caching_min_ttl {
            out.push(("ErrorCachingMinTTL", seconds));
        }
    }
    for behavior in behavior_members(config) {
        // Destructured rather than indexed, the way the ordering rule below reads the same
        // triple: the three members are named here, so a reordering of the shared view cannot
        // leave a refusal naming the wrong one.
        let [min, default, max] = behavior.ttls;
        for (parameter, stated) in [
            ("MinTTL", min),
            ("DefaultTTL", default),
            ("MaxTTL", max),
        ] {
            if let Some(seconds) = stated {
                out.push((parameter, seconds));
            }
        }
    }
    for origin in &config.origins.items {
        if let Some(seconds) = origin.connection_timeout {
            out.push(("ConnectionTimeout", i64::from(seconds)));
        }
        let Some(custom) = origin.custom_origin_config.as_ref() else {
            continue;
        };
        for (parameter, stated) in [
            ("OriginReadTimeout", custom.origin_read_timeout),
            ("OriginKeepaliveTimeout", custom.origin_keepalive_timeout),
        ] {
            if let Some(seconds) = stated {
                out.push((parameter, i64::from(seconds)));
            }
        }
    }
    out
}

/// The refusal `config`'s geographic restriction carries, or `None` when its members agree
/// and every location it names is a country code.
fn geo_restriction_refusal(config: &DistributionConfig) -> Option<ConfigMemberRefusal> {
    let geo = &config.restrictions.as_ref()?.geo_restriction;
    let locations = geo.items.as_deref().unwrap_or_default();
    let restricts = geo.restriction_type == GEO_RESTRICTION_WHITELIST
        || geo.restriction_type == GEO_RESTRICTION_BLACKLIST;
    if restricts == locations.is_empty() {
        return Some(ConfigMemberRefusal::InvalidGeoRestrictionParameter(
            crate::ops::types::InvalidGeoRestrictionParameter {
                message: Some(INVALID_GEO_RESTRICTION_PARAMETER_MESSAGE.to_string()),
            },
        ));
    }
    locations
        .iter()
        .any(|location| !is_country_code(location))
        .then(|| {
            ConfigMemberRefusal::InvalidLocationCode(crate::ops::types::InvalidLocationCode {
                message: Some(INVALID_LOCATION_CODE_MESSAGE.to_string()),
            })
        })
}

/// The refusal the first cache behaviour of `config` with an unusable cache key carries, or
/// `None` when every behaviour's is usable.
fn behavior_member_refusal(config: &DistributionConfig) -> Option<ConfigMemberRefusal> {
    for behavior in behavior_members(config) {
        if let Some(forwarded) = behavior.forwarded_values {
            let keys = forwarded
                .query_string_cache_keys
                .as_ref()
                .map_or(0, |keys| items_len(&keys.items));
            if keys > 0 && !forwarded.query_string {
                return Some(ConfigMemberRefusal::InvalidArgument(
                    crate::ops::types::InvalidArgument {
                        message: Some(
                            QUERY_STRING_CACHE_KEYS_WITHOUT_QUERY_STRING_MESSAGE.to_string(),
                        ),
                    },
                ));
            }
        }
        // The pairs the ordering rule constrains, each compared only where the configuration
        // supplies both members of it — the same reading [`super::cache_policy_config_invalid`]
        // gives the same three TTLs of a cache policy, since a member the request left out is
        // one the service resolves from the others. The refusal names the PAIR that broke
        // ([`ttl_order_message`]), which is what the caller has to fix.
        let [min, default, max] = behavior.ttls;
        for (lower, upper) in [
            (("MinTTL", min), ("DefaultTTL", default)),
            (("MinTTL", min), ("MaxTTL", max)),
            (("DefaultTTL", default), ("MaxTTL", max)),
        ] {
            let ((lower_member, Some(lower)), (upper_member, Some(upper))) = (lower, upper) else {
                continue;
            };
            if lower > upper {
                return Some(ConfigMemberRefusal::InvalidTTLOrder(
                    crate::ops::types::InvalidTTLOrder {
                        message: Some(ttl_order_message(lower_member, upper_member)),
                    },
                ));
            }
        }
    }
    None
}

/// The member the first cache behaviour of `config` that states no usable cache key had to
/// state and did not, or `None` when every behaviour of it states one.
///
/// A cache behaviour caches under ONE of two cache keys, and `CachePolicyId` is which:
/// "a `DefaultCacheBehavior` must include either a `CachePolicyId` or `ForwardedValues`" —
/// the sentence the model carries on both of those members, on both behaviour shapes. A
/// behaviour that attaches NO cache policy therefore caches under the deprecated group, and
/// states both members of it the service supplies nothing for: `MinTTL`, "the minimum amount of
/// time that you want objects to stay in CloudFront caches", and the `ForwardedValues` cache
/// key itself ([`super::resolve_distribution_config`] resolves the group's own list wrappers
/// and the two remaining TTLs, and only for a behaviour that states it). A behaviour stating
/// neither a cache policy nor those members describes no cache key the service could run it
/// under: CloudFront refuses the whole configuration, naming the member that is absent
/// ([`parameter_required`]), and nothing is stored.
///
/// The two are read in the order the service demands them of a behaviour that takes the
/// deprecated path — the minimum first, as the recorded refusal of a behaviour stating neither
/// names `MinTTL` — so a behaviour that states neither is refused for that one. The question
/// is asked LAST of a submitted configuration ([`config_member_refusal`]): a member the
/// document left out is demanded only of a document whose stated members all carry a value
/// inside the domain documented for them.
///
/// Which KIND of distribution the configuration describes decides whether the rule applies at
/// all, for the reason [`super::resolve_distribution_config`] reads the same question: the
/// deprecated members are documented as supported only on a standard distribution, so they
/// are no members of a multi-tenant one's behaviours — a member the service refuses on the
/// way in ([`super::multi_tenant_direct_only_member`]) is not one it can demand.
pub fn missing_legacy_cache_key_member(config: &DistributionConfig) -> Option<&'static str> {
    if is_multi_tenant(config) {
        return None;
    }
    behavior_members(config)
        .into_iter()
        .find_map(|behavior| behavior.missing_legacy_cache_key_member())
}

/// The cache key one cache behaviour of a submitted configuration states.
impl BehaviorMembers<'_> {
    /// The cache policy THIS behaviour attaches, or `None` when it attaches none.
    ///
    /// The attached references are destructured the way
    /// [`BehaviorMembers::unresolved_reference`] destructures the same array, so the two
    /// readings of that list cannot drift apart; an absent member and an EMPTY one both
    /// attach nothing ([`attached_identifier`]).
    fn cache_policy_id(&self) -> Option<&str> {
        let [_, _, cache_policy, _, _] = self.attached;
        attached_identifier(cache_policy)
    }

    /// The deprecated cache-key member THIS behaviour had to state and did not
    /// ([`missing_legacy_cache_key_member`] states the rule), or `None` when it attaches a
    /// cache policy or states both of them.
    fn missing_legacy_cache_key_member(&self) -> Option<&'static str> {
        if self.cache_policy_id().is_some() {
            return None;
        }
        if self.ttls[0].is_none() {
            return Some("MinTTL");
        }
        if self.forwarded_values.is_none() {
            return Some("ForwardedValues");
        }
        None
    }
}

/// The refusal `config`'s `Comment` carries, or `None` when it is inside the length the member
/// admits.
///
/// `DistributionConfig$Comment` is "a comment to describe the distribution. The comment cannot
/// be longer than 128 characters" — the bound every free-text comment of this service states
/// ([`MAX_DISTRIBUTION_COMMENT`]) — and the member carries no `@length` in the model, so
/// nothing refuses a longer one before a handler runs. Over it the refusal is the one sentence
/// this service answers every comment bound with ([`comment_too_long`]).
fn comment_refusal(config: &DistributionConfig) -> Option<ConfigMemberRefusal> {
    (config.comment.chars().count() > MAX_DISTRIBUTION_COMMENT)
        .then(|| ConfigMemberRefusal::InvalidArgument(comment_too_long()))
}

/// The longest comment a distribution's configuration carries: the 128 characters
/// `DistributionConfig$Comment` documents ("the comment cannot be longer than 128
/// characters"), which is the same bound stated in the same words for every other comment of
/// this service — so it is that constant rather than a second literal.
pub const MAX_DISTRIBUTION_COMMENT: usize = MAX_ORIGIN_ACCESS_IDENTITY_COMMENT;

/// The refusal `config`'s `CacheTagConfig` carries, or `None` when it names an HTTP header —
/// or when the configuration extracts no cache tags at all.
///
/// `CacheTagConfig$HeaderName` is "the name of the HTTP header that your origin includes in
/// responses. CloudFront uses this header to extract cache tags", so the value has to be a
/// header FIELD NAME: an origin can never send a header whose name is not one, and the tags
/// such a configuration keys on would never be extracted from anything. The set a field name
/// is written from is the HTTP token ([`is_http_token`]), and a value outside it is refused
/// with the sentence that names the parameter and echoes the value the caller has to fix
/// ([`cache_tag_header_name_message`]).
fn cache_tag_config_refusal(config: &DistributionConfig) -> Option<ConfigMemberRefusal> {
    let header_name = config.cache_tag_config.as_ref()?.header_name.as_str();
    (!is_http_token(header_name)).then(|| {
        ConfigMemberRefusal::InvalidArgument(crate::ops::types::InvalidArgument {
            message: Some(cache_tag_header_name_message(header_name)),
        })
    })
}

/// Whether `value` is an HTTP token, which is what a header field name is written as: a
/// non-empty run of the ASCII letters, the digits and the punctuation RFC 9110's `tchar`
/// admits ([`HTTP_TOKEN_PUNCTUATION`]). A value carrying anything else — a space, a
/// separator, a control character, a byte outside ASCII — is no field name, and neither is the
/// empty value, which names no header at all.
pub fn is_http_token(value: &str) -> bool {
    !value.is_empty()
        && value.chars().all(|character| {
            character.is_ascii_alphanumeric() || HTTP_TOKEN_PUNCTUATION.contains(character)
        })
}

/// The punctuation an HTTP token carries beside the ASCII letters and digits, as RFC 9110
/// states `tchar`.
pub const HTTP_TOKEN_PUNCTUATION: &str = "!#$%&'*+-.^_`|~";

/// The sentence CloudFront refuses a cache tag header name that is no header field name with,
/// on the wire.
///
/// The fixed text names the member PATH the value arrived in, as the service words it —
/// the shape name and the wire name of the member — and the one variable part is the value
/// submitted, taken from the request so the caller reads back the name it sent. Recorded
/// behaviour.
pub fn cache_tag_header_name_message(header_name: &str) -> String {
    format!(
        "The parameter CacheTagConfig:headerName contains {header_name} that has illegal \
         characters."
    )
}

/// The refusal the first origin custom header of `config` that CloudFront will not add
/// carries, or `None` when every one of them names a header CloudFront may add once.
///
/// `OriginCustomHeader$HeaderName` is "the name of a header that you want CloudFront to send
/// to your origin", and two things keep a configuration from naming one:
///
/// * the service documents the headers it will not add for you
///   ([`RESERVED_ORIGIN_CUSTOM_HEADERS`], and the namespace it keeps for its own headers):
///   each of them is part of how the edge itself addresses the origin, or is the viewer's own,
///   so a configuration naming one describes a request CloudFront would never make
///   ([`reserved_origin_custom_header_message`]);
/// * a header is sent with ONE value, so an origin that names the same header twice says two
///   things about the request CloudFront makes to it and the second entry is refused as the
///   duplicate it is ([`duplicate_origin_custom_header_message`]). A field name is
///   case-insensitive, so the two spellings of one name are one header.
///
/// The duplicate is read PER ORIGIN, since each origin states the headers CloudFront adds to
/// the requests it sends to THAT origin: two origins naming the same header each add their own.
///
/// The origins are walked in the order the configuration states them, and each origin's
/// headers in the order it lists them, so a configuration carrying several such headers is
/// always refused for the same one.
fn origin_custom_header_refusal(config: &DistributionConfig) -> Option<ConfigMemberRefusal> {
    for origin in &config.origins.items {
        let headers = origin
            .custom_headers
            .as_ref()
            .and_then(|headers| headers.items.as_deref())
            .unwrap_or_default();
        let mut named: BTreeSet<String> = BTreeSet::new();
        for header in headers {
            let message = if is_reserved_origin_custom_header(&header.header_name) {
                reserved_origin_custom_header_message(&header.header_name)
            } else if named.insert(header.header_name.trim().to_ascii_lowercase()) {
                continue;
            } else {
                duplicate_origin_custom_header_message(&header.header_name)
            };
            return Some(ConfigMemberRefusal::InvalidArgument(
                crate::ops::types::InvalidArgument {
                    message: Some(message),
                },
            ));
        }
    }
    None
}

/// Whether `header_name` names a header CloudFront reserves: one the published catalogue
/// lists ([`RESERVED_ORIGIN_CUSTOM_HEADERS`]), or one in a namespace the service keeps for
/// its own headers ([`RESERVED_ORIGIN_CUSTOM_HEADER_PREFIXES`]). A field name is
/// case-insensitive, so both comparisons are too.
pub fn is_reserved_origin_custom_header(header_name: &str) -> bool {
    let header_name = header_name.trim();
    RESERVED_ORIGIN_CUSTOM_HEADERS
        .iter()
        .any(|reserved| reserved.eq_ignore_ascii_case(header_name))
        || RESERVED_ORIGIN_CUSTOM_HEADER_PREFIXES.iter().any(|prefix| {
            header_name
                .get(..prefix.len())
                .is_some_and(|start| start.eq_ignore_ascii_case(prefix))
        })
}

/// The namespaces CloudFront keeps for the headers IT sends, so no origin custom header may
/// name a header inside one.
///
/// `X-Amz-` is the prefix every header Amazon Web Services sends for itself is written under —
/// the signing and request-metadata headers the edge adds to the origin request it makes, and
/// the ones it stamps on the answer it serves (`X-Amz-Cf-Id`) — so a distribution cannot ask
/// CloudFront to send one of its own. Recorded behaviour: a custom header named inside this
/// namespace is refused with the sentence a reserved header earns
/// ([`reserved_origin_custom_header_message`]), the same way one the catalogue lists is.
pub const RESERVED_ORIGIN_CUSTOM_HEADER_PREFIXES: &[&str] = &["X-Amz-"];

/// The headers CloudFront will not add to an origin request on a distribution's behalf, so
/// none of them may be named by an origin's `CustomHeaders`.
///
/// The list is the one the Amazon CloudFront Developer Guide's "Adding custom headers to
/// origin requests" states — the page `OriginCustomHeader$HeaderName` itself points at
/// (`smithy_query(query="doc",shape="OriginCustomHeader",member="HeaderName")`) — under the
/// headers CloudFront can't add: the hop-by-hop and framing headers of the connection the
/// edge itself opens to the origin, the conditional and range headers the viewer's own
/// request carries, and the address the edge reports the viewer by.
pub const RESERVED_ORIGIN_CUSTOM_HEADERS: &[&str] = &[
    "Cache-Control",
    "Connection",
    "Content-Length",
    "Cookie",
    "Host",
    "If-Match",
    "If-Modified-Since",
    "If-None-Match",
    "If-Range",
    "If-Unmodified-Since",
    "Max-Forwards",
    "Pragma",
    "Proxy-Authorization",
    "Proxy-Connection",
    "Range",
    "Request-Range",
    "TE",
    "Trailer",
    "Transfer-Encoding",
    "Upgrade",
    "Via",
    "X-Real-IP",
];

/// The sentence CloudFront refuses an origin custom header naming a reserved header with, on
/// the wire: the fixed text names the MEMBER the value arrived in and the one variable part is
/// the header name submitted, taken from the request. Recorded behaviour.
pub fn reserved_origin_custom_header_message(header_name: &str) -> String {
    format!("The parameter HeaderName : {header_name} is not allowed.")
}

/// The sentence CloudFront refuses an origin custom header naming a header the SAME origin
/// already names with, on the wire: the fixed text names the member the value arrived in and
/// says what is wrong with it, and the one variable part is the header name submitted, taken
/// from the request. Recorded behaviour, worded like
/// [`reserved_origin_custom_header_message`], the other refusal of that member.
pub fn duplicate_origin_custom_header_message(header_name: &str) -> String {
    format!("The parameter HeaderName : {header_name} is invalid as it is a duplicate.")
}

/// The `TargetOriginId` of the first cache behaviour of `config` that names neither an origin
/// nor an origin group the SAME configuration carries, or `None` when every behaviour's
/// target resolves.
pub fn unresolved_target_origin(config: &DistributionConfig) -> Option<&str> {
    let origins: BTreeSet<&str> = config
        .origins
        .items
        .iter()
        .map(|origin| origin.id.as_str())
        .chain(
            config
                .origin_groups
                .as_ref()
                .map(|groups| groups.items.as_deref().unwrap_or_default())
                .unwrap_or_default()
                .iter()
                .map(|group| group.id.as_str()),
        )
        .collect();
    behavior_members(config)
        .into_iter()
        .map(|behavior| behavior.target_origin_id)
        .find(|target| !origins.contains(target))
}

/// The entry of a `TrustedKeyGroups` list of `config` that names no key group this account
/// holds, or `None` when every behaviour trusts groups that exist.
///
/// The question is answered against the key group RECORDS — the same state `GetKeyGroup`
/// answers from and the same direction `DeleteKeyGroup` reads when it refuses to release a
/// group a stored distribution still trusts — so a configuration is never stored trusting
/// public keys that are not there.
pub fn absent_trusted_key_group<'c>(
    store: &ComAmazonawsCloudfrontCloudfront20200531State,
    config: &'c DistributionConfig,
) -> Option<&'c str> {
    behavior_members(config)
        .into_iter()
        .filter_map(|behavior| behavior.trusted_key_groups)
        .flat_map(|groups| groups.items.as_deref().unwrap_or_default())
        .map(String::as_str)
        .find(|id| store.key_group(id).is_none())
}

/// The reference ONE cache behaviour of `config` makes to a resource of another kind that is
/// not there, as the modelled refusal that reference earns — or `None` when every reference
/// every behaviour of the configuration makes resolves.
///
/// A cache behaviour ATTACHES resources CloudFront holds apart from the distribution:
/// `CachePolicyId` is "the unique identifier of the cache policy that is attached to this
/// cache behavior", and `OriginRequestPolicyId`, `ResponseHeadersPolicyId`,
/// `RealtimeLogConfigArn` and `FieldLevelEncryptionId` each name one of their own kind the
/// same way. None of them is part of the configuration, so a behaviour naming one that does
/// not exist describes something CloudFront could not serve — which is why every operation
/// that writes a whole `DistributionConfig` declares a `NoSuch…` error per kind, and why each
/// reference is resolved on the way IN, before anything is stored.
///
/// Resolved against the same records the resource's own read answers from — the account's and
/// the ones AWS published, through the `readable_…` lookups — so a stored behaviour can never
/// attach something a `Get…` would answer `NoSuch…` for. The mirror of the in-use rules that
/// keep an attached resource from being deleted
/// ([`ComAmazonawsCloudfrontCloudfront20200531State::distribution_using_cache_policy`] and
/// its siblings): the two together are why no stored behaviour attaches a resource that is
/// gone.
///
/// The behaviours are walked in the order [`behavior_members`] reports them and each
/// behaviour's references in the order the two behaviour shapes declare them, so a
/// configuration carrying several unresolved references is always refused with the same one.
/// An absent or EMPTY member attaches nothing ([`attached_identifier`]).
pub fn unresolved_config_reference(
    store: &ComAmazonawsCloudfrontCloudfront20200531State,
    config: &DistributionConfig,
) -> Option<ConfigMemberRefusal> {
    behavior_members(config)
        .into_iter()
        .find_map(|behavior| behavior.unresolved_reference(store))
}

/// The identifier a reference member of a cache behaviour carries, or `None` when the member
/// attaches nothing.
///
/// An absent member and an EMPTY one are the same thing — [`resolve_distribution_config`]
/// stores the empty string for a behaviour that attached no field-level encryption
/// configuration, exactly as it does for an origin that named no origin access control
/// ([`ComAmazonawsCloudfrontCloudfront20200531State::unknown_origin_access_control`]) — so
/// neither is a reference and neither resolves to anything.
fn attached_identifier(member: Option<&str>) -> Option<&str> {
    member.filter(|identifier| !identifier.is_empty())
}

impl BehaviorMembers<'_> {
    /// The first reference THIS behaviour makes that `store` holds nothing for, as the
    /// modelled refusal it earns ([`unresolved_config_reference`] states the rule).
    fn unresolved_reference(
        &self,
        store: &ComAmazonawsCloudfrontCloudfront20200531State,
    ) -> Option<ConfigMemberRefusal> {
        let [field_level_encryption, realtime_log_config, cache_policy, origin_request_policy, response_headers_policy] =
            self.attached.map(attached_identifier);
        if field_level_encryption
            .is_some_and(|id| store.field_level_encryption_config(id).is_none())
        {
            return Some(ConfigMemberRefusal::NoSuchFieldLevelEncryptionConfig(
                no_such_field_level_encryption_config(),
            ));
        }
        if realtime_log_config.is_some_and(|arn| store.realtime_log_config_by_arn(arn).is_none()) {
            return Some(ConfigMemberRefusal::NoSuchRealtimeLogConfig(
                no_such_realtime_log_config(),
            ));
        }
        if cache_policy.is_some_and(|id| store.readable_cache_policy(id).is_none()) {
            return Some(ConfigMemberRefusal::NoSuchCachePolicy(no_such_cache_policy()));
        }
        if origin_request_policy
            .is_some_and(|id| store.readable_origin_request_policy(id).is_none())
        {
            return Some(ConfigMemberRefusal::NoSuchOriginRequestPolicy(
                no_such_origin_request_policy(),
            ));
        }
        if response_headers_policy
            .is_some_and(|id| store.readable_response_headers_policy(id).is_none())
        {
            return Some(ConfigMemberRefusal::NoSuchResponseHeadersPolicy(
                no_such_response_headers_policy(),
            ));
        }
        None
    }
}

/// The modelled `TrustedKeyGroupDoesNotExist` (HTTP 400) for a behaviour trusting a key group
/// the account does not hold.
pub fn trusted_key_group_does_not_exist() -> crate::ops::types::TrustedKeyGroupDoesNotExist {
    crate::ops::types::TrustedKeyGroupDoesNotExist {
        message: Some(TRUSTED_KEY_GROUP_DOES_NOT_EXIST_MESSAGE.to_string()),
    }
}

/// The members of ONE cache behaviour the rules above read.
///
/// `DefaultCacheBehavior` and `CacheBehavior` declare the same members, so both are walked
/// through this one view rather than through two copies of the same rule.
struct BehaviorMembers<'a> {
    /// `TargetOriginId` — the origin or origin group the behaviour routes requests to.
    target_origin_id: &'a str,
    /// The legacy cache key, where the behaviour states one.
    forwarded_values: Option<&'a ForwardedValues>,
    /// `MinTTL`, `DefaultTTL` and `MaxTTL`, in that order, each where the behaviour states
    /// it.
    ttls: [Option<i64>; 3],
    /// The key groups whose public keys the behaviour trusts, where it states any.
    trusted_key_groups: Option<&'a TrustedKeyGroups>,
    /// The five resources of ANOTHER kind the behaviour attaches by identifier, in the order
    /// the two behaviour shapes declare them: `FieldLevelEncryptionId`,
    /// `RealtimeLogConfigArn`, `CachePolicyId`, `OriginRequestPolicyId` and
    /// `ResponseHeadersPolicyId` ([`unresolved_config_reference`] resolves them).
    attached: [Option<&'a str>; 5],
}

impl<'a> From<&'a DefaultCacheBehavior> for BehaviorMembers<'a> {
    fn from(behavior: &'a DefaultCacheBehavior) -> Self {
        Self {
            target_origin_id: behavior.target_origin_id.as_str(),
            forwarded_values: behavior.forwarded_values.as_ref(),
            ttls: [behavior.min_ttl, behavior.default_ttl, behavior.max_ttl],
            trusted_key_groups: behavior.trusted_key_groups.as_ref(),
            attached: [
                behavior.field_level_encryption_id.as_deref(),
                behavior.realtime_log_config_arn.as_deref(),
                behavior.cache_policy_id.as_deref(),
                behavior.origin_request_policy_id.as_deref(),
                behavior.response_headers_policy_id.as_deref(),
            ],
        }
    }
}

impl<'a> From<&'a CacheBehavior> for BehaviorMembers<'a> {
    fn from(behavior: &'a CacheBehavior) -> Self {
        Self {
            target_origin_id: behavior.target_origin_id.as_str(),
            forwarded_values: behavior.forwarded_values.as_ref(),
            ttls: [behavior.min_ttl, behavior.default_ttl, behavior.max_ttl],
            trusted_key_groups: behavior.trusted_key_groups.as_ref(),
            attached: [
                behavior.field_level_encryption_id.as_deref(),
                behavior.realtime_log_config_arn.as_deref(),
                behavior.cache_policy_id.as_deref(),
                behavior.origin_request_policy_id.as_deref(),
                behavior.response_headers_policy_id.as_deref(),
            ],
        }
    }
}

/// Every cache behaviour of `config`: the default one first, then the ordered ones, which is
/// the order a refusal names them in.
fn behavior_members(config: &DistributionConfig) -> Vec<BehaviorMembers<'_>> {
    let mut out = vec![BehaviorMembers::from(&config.default_cache_behavior)];
    if let Some(behaviors) = &config.cache_behaviors {
        for behavior in behaviors.items.as_deref().unwrap_or_default() {
            out.push(BehaviorMembers::from(behavior));
        }
    }
    out
}

/// Whether `value` is a path that travels in a request line as written: every character is
/// one a URL path carries unencoded, so nothing in it would have to be percent-encoded first.
///
/// The set is RFC 3986's: the ASCII characters a path segment admits, the separators `/` and
/// `%` (which introduces an encoded octet) included. A space, a control character, a
/// delimiter of another part of the URL (`?`, `#`) and a byte outside ASCII all have to be
/// encoded, so a value carrying one of them is no path CloudFront could request.
fn is_unencoded_path(value: &str) -> bool {
    value.chars().all(|character| {
        character.is_ascii_alphanumeric()
            || "/%-._~!$&'()*+,;=:@".contains(character)
    })
}

/// Whether `value` is a country code a geographic restriction may name: "a two-letter,
/// uppercase country code", read against `ISO 3166-1-alpha-2` — the standard
/// `GeoRestriction$Items` names ("CloudFront and `MaxMind` both use `ISO 3166` country
/// codes") — through the `rust_iso3166` crate's published table rather than a list restated
/// here.
fn is_country_code(value: &str) -> bool {
    value.len() == 2
        && value.bytes().all(|byte| byte.is_ascii_uppercase())
        && ::rust_iso3166::from_alpha2(value).is_some()
}

/// `TooManyDistributionCNAMEs`'s message, as the model documents the shape.
pub const TOO_MANY_DISTRIBUTION_CNAMES_MESSAGE: &str =
    "Your request contains more CNAMEs than are allowed per distribution.";

/// `TooManyOrigins`'s message, on the wire.
///
/// It names the MEMBER the origins travel in and the scope the quota is published for — the
/// same shape as the sentence the sibling per-distribution list quotas state
/// ([`TOO_MANY_DISTRIBUTION_CNAMES_MESSAGE`], [`TOO_MANY_ORIGIN_CUSTOM_HEADERS_MESSAGE`]) —
/// and nothing of the request: neither the count submitted, the quota itself nor any origin
/// id is part of what the caller has to fix. Recorded behaviour, which differs from the
/// sentence the model's documentation of the shape uses for the same condition ("You cannot
/// create more origins for the distribution") — do not "correct" this constant to the
/// documentation sentence.
pub const TOO_MANY_ORIGINS_MESSAGE: &str =
    "Your request contains more Origins than are allowed per distribution.";

/// `TooManyOriginGroupsPerDistribution`'s message, as the model documents the shape.
pub const TOO_MANY_ORIGIN_GROUPS_MESSAGE: &str =
    "Processing your request would cause you to exceed the maximum number of origin groups \
     allowed.";

/// `TooManyOriginCustomHeaders`'s message, on the wire.
///
/// It names the MEMBER the headers travel in and the scope the quota is published for, and
/// nothing of the request: the count a configuration states is no part of what the caller has
/// to fix. Recorded behaviour, which differs from the sentence the model's documentation of
/// the shape uses for the same condition ("Your request contains too many origin custom
/// headers") — do not "correct" this constant to the documentation sentence.
pub const TOO_MANY_ORIGIN_CUSTOM_HEADERS_MESSAGE: &str =
    "Your request contains more OriginCustomHeaders than allowed per distribution.";

/// `TooManyCookieNamesInWhiteList`'s message, as the model documents the shape.
pub const TOO_MANY_COOKIE_NAMES_MESSAGE: &str =
    "Your request contains more cookie names in the whitelist than are allowed per cache \
     behavior.";

/// `TooManyHeadersInForwardedValues`'s message, as the model documents the shape.
pub const TOO_MANY_HEADERS_IN_FORWARDED_VALUES_MESSAGE: &str =
    "Your request contains too many headers in forwarded values.";

/// `TooManyQueryStringParameters`'s message, as the model documents the shape.
pub const TOO_MANY_QUERY_STRING_PARAMETERS_MESSAGE: &str =
    "Your request contains too many query string parameters.";

/// The characters a default root object's name may carry.
///
/// `DistributionConfig$DefaultRootObject` names "the object name or a path to the object
/// name", and the service states the set itself in the sentence it refuses one outside it
/// with ([`INVALID_DEFAULT_ROOT_OBJECT_CHARACTERS_MESSAGE`]): the ASCII letters and digits,
/// plus the punctuation an object key carries — which is where this set comes from rather than
/// from a reading of what a URL path admits. Recorded behaviour.
pub const DEFAULT_ROOT_OBJECT_CHARACTERS: &str = "_-.*$/~\"'&";

/// The sentence CloudFront refuses a default root object carrying a character outside
/// [`DEFAULT_ROOT_OBJECT_CHARACTERS`] with: it names the parameter and ENUMERATES the set,
/// which is the whole of what the caller has to fix, and carries nothing from the request.
/// Recorded behaviour; the model's documentation of the shape describes the condition instead
/// ("The default root object file name is too big or contains an invalid character").
pub const INVALID_DEFAULT_ROOT_OBJECT_CHARACTERS_MESSAGE: &str =
    "The parameter DefaultRootObject can only contain these characters: \
     [a-zA-Z0-9_-.*$/~\"'&]";

/// The sentence a cache behaviour whose TTLs are not ordered is refused with: the PAIR that
/// broke the order, named by the two members and the relation between them that has to hold.
///
/// The variable parts are the two member names, read off the pair being compared; nothing
/// else of the request reaches the wire, so the values the configuration stated are no part of
/// it. Recorded behaviour. A cache POLICY's three TTLs are refused with the whole chain
/// instead ([`super::TTL_ORDER_MESSAGE`]), which is that surface's own sentence for the same
/// rule.
pub fn ttl_order_message(lower: &str, upper: &str) -> String {
    format!("{lower} should be less than or equal to {upper}")
}

/// The sentence a cache behaviour that keys its cache on query string parameters it forwards
/// none of is refused with: it names BOTH members whose values disagree — the one that is
/// `false` and the one that is set — which is what the caller has to fix, and carries no value
/// from the request. Recorded behaviour: the condition is served as the `InvalidArgument`
/// every distribution-writing operation models, not as the `InvalidQueryStringParameters` the
/// model also declares.
pub const QUERY_STRING_CACHE_KEYS_WITHOUT_QUERY_STRING_MESSAGE: &str =
    "The parameter QueryString cannot be false if query strings are set in \
     QueryStringCacheKeys.";

/// `InvalidGeoRestrictionParameter`'s message, on the wire: it names the SECTION whose
/// members disagree and nothing from the request, so every disagreement inside it reads the
/// same. Recorded behaviour; the model's documentation of the shape describes the condition
/// instead ("The specified geo restriction parameter is not valid").
pub const INVALID_GEO_RESTRICTION_PARAMETER_MESSAGE: &str =
    "Your request contains invalid Restriction parameters.";

/// `InvalidLocationCode`'s message, on the wire: it states the CONDITION over the whole list
/// — one or more of its entries is no country code — and carries nothing from the request, so
/// the entry that failed is no part of what the caller has to fix. Recorded behaviour; the
/// model's documentation of the shape states it in the singular ("The location code specified
/// is not valid").
pub const INVALID_LOCATION_CODE_MESSAGE: &str =
    "Your request contains one or more invalid location codes.";

/// `NoSuchOrigin`'s message, on the wire: it states the CONDITION over both of the lists a
/// cache behaviour's target is resolved against, and nothing from the request — the target
/// that failed to resolve is no part of what the caller has to fix. Recorded behaviour.
pub const NO_SUCH_ORIGIN_MESSAGE: &str =
    "One or more of your cache behavior target origins or origin groups do not exist.";

/// `TrustedKeyGroupDoesNotExist`'s message, on the wire: it states the CONDITION over the
/// whole list — one or more of the groups a behaviour trusts is not there — and carries
/// nothing from the request, so the entry that failed to resolve is no part of what the caller
/// has to fix. Recorded behaviour; the model's documentation of the shape states it in the
/// singular ("The specified key group does not exist").
pub const TRUSTED_KEY_GROUP_DOES_NOT_EXIST_MESSAGE: &str =
    "One or more of your trusted keygroups do not exist.";

/// Lift a [`ConfigMemberRefusal`] into the modelled error enum `$error` names.
///
/// Every operation that writes a whole `DistributionConfig` declares its own error enum, with
/// one variant per modelled error, so the lift is per operation — but the MAPPING is the same
/// for all of them: each refusal names the modelled shape it carries, and the variant of that
/// name takes it. Written once here so a handler cannot answer one of these conditions with
/// another operation's code, and so a refusal added above is added to every handler at once.
#[macro_export]
macro_rules! config_member_error {
    ($refusal:expr, $error:ident) => {
        match $refusal {
            $crate::state::ConfigMemberRefusal::TooManyDistributionCNAMEs(error) => {
                $error::TooManyDistributionCNAMEs(error)
            }
            $crate::state::ConfigMemberRefusal::TooManyOrigins(error) => {
                $error::TooManyOrigins(error)
            }
            $crate::state::ConfigMemberRefusal::TooManyOriginGroupsPerDistribution(error) => {
                $error::TooManyOriginGroupsPerDistribution(error)
            }
            $crate::state::ConfigMemberRefusal::TooManyOriginCustomHeaders(error) => {
                $error::TooManyOriginCustomHeaders(error)
            }
            $crate::state::ConfigMemberRefusal::TooManyCookieNamesInWhiteList(error) => {
                $error::TooManyCookieNamesInWhiteList(error)
            }
            $crate::state::ConfigMemberRefusal::TooManyHeadersInForwardedValues(error) => {
                $error::TooManyHeadersInForwardedValues(error)
            }
            $crate::state::ConfigMemberRefusal::TooManyQueryStringParameters(error) => {
                $error::TooManyQueryStringParameters(error)
            }
            $crate::state::ConfigMemberRefusal::InvalidDefaultRootObject(error) => {
                $error::InvalidDefaultRootObject(error)
            }
            $crate::state::ConfigMemberRefusal::InvalidGeoRestrictionParameter(error) => {
                $error::InvalidGeoRestrictionParameter(error)
            }
            $crate::state::ConfigMemberRefusal::InvalidLocationCode(error) => {
                $error::InvalidLocationCode(error)
            }
            $crate::state::ConfigMemberRefusal::InvalidTTLOrder(error) => {
                $error::InvalidTTLOrder(error)
            }
            $crate::state::ConfigMemberRefusal::NoSuchOrigin(error) => {
                $error::NoSuchOrigin(error)
            }
            $crate::state::ConfigMemberRefusal::NoSuchCachePolicy(error) => {
                $error::NoSuchCachePolicy(error)
            }
            $crate::state::ConfigMemberRefusal::NoSuchOriginRequestPolicy(error) => {
                $error::NoSuchOriginRequestPolicy(error)
            }
            $crate::state::ConfigMemberRefusal::NoSuchResponseHeadersPolicy(error) => {
                $error::NoSuchResponseHeadersPolicy(error)
            }
            $crate::state::ConfigMemberRefusal::NoSuchRealtimeLogConfig(error) => {
                $error::NoSuchRealtimeLogConfig(error)
            }
            $crate::state::ConfigMemberRefusal::NoSuchFieldLevelEncryptionConfig(error) => {
                $error::NoSuchFieldLevelEncryptionConfig(error)
            }
            $crate::state::ConfigMemberRefusal::TrustedKeyGroupDoesNotExist(error) => {
                $error::TrustedKeyGroupDoesNotExist(error)
            }
            $crate::state::ConfigMemberRefusal::InvalidOriginReadTimeout(error) => {
                $error::InvalidOriginReadTimeout(error)
            }
            $crate::state::ConfigMemberRefusal::InvalidOriginKeepaliveTimeout(error) => {
                $error::InvalidOriginKeepaliveTimeout(error)
            }
            $crate::state::ConfigMemberRefusal::InvalidArgument(error) => {
                $error::InvalidArgument(error)
            }
        }
    };
}
