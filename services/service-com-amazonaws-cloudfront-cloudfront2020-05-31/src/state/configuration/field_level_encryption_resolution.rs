// SPDX-License-Identifier: CC0-1.0

//! Resolving a SUBMITTED field-level encryption configuration — and the profile configuration
//! beside it — into the record this service stores: every member CloudFront materialises for a
//! request that leaves it out, and nothing else.
//!
//! The same rule [`resolve_distribution_config`] states, over the field-level encryption
//! resources: the resolution happens ONCE, where the configuration is stored, so the create,
//! every later read and every read-modify-write round trip answer from the one resolved record.
//! A SUBMODULE of [`super`] so that one concern lives in one file; `pub use` keeps every name
//! reachable as `crate::state::<name>`.

use super::*;

/// Resolve every member of a submitted `FieldLevelEncryptionConfig` that the SERVICE
/// supplies.
///
/// [`resolve_distribution_config`]'s rule, over a field-level encryption configuration:
///
/// * `Comment` is "An optional comment about the configuration" — free text the
///   configuration carries, which for one that states none is the empty text rather than no
///   member at all, so a round trip through `UpdateFieldLevelEncryptionConfig` does not turn
///   the member's presence into its absence;
/// * `QueryArgProfileConfig` is the mapping every stored configuration carries — an update
///   of one cannot leave it out ([`QUERY_ARG_PROFILE_CONFIG_REQUIRED_MESSAGE`]) — so a
///   configuration created without one carries the mapping that maps nothing and forwards
///   what it cannot resolve ([`default_query_arg_profile_config`]);
/// * `QueryArgProfileConfig$QueryArgProfiles$Items` is the list that wrapper's `Quantity`
///   counts, carried by every mapping this service stores — empty where the wrapper maps
///   nothing ([`resolve_query_arg_profiles`]), so a read reports the empty list beside the
///   quantity rather than leaving the member out;
///   `QueryArgProfileConfig$ForwardWhenQueryArgProfileIsUnknown` is a `@required` member of
///   the section the request states, so nothing is supplied for it here
///   ([`resolve_query_arg_profile_config`]) — which boolean the RECORD is held with is read
///   where the record is written ([`stored_field_level_encryption_config`]);
/// * `ContentTypeProfileConfig` is the content type-profile mapping every stored
///   configuration carries, so a configuration created without one carries the mapping
///   CloudFront supplies for it ([`default_content_type_profile_config`]).
///
/// Nothing else is supplied: a section the request DID state is stored as stated, down to
/// whether it states its wrapper at all, with that wrapper's `Items` list filled in
/// ([`resolve_query_arg_profiles`]) and its forwarding flag read as above.
pub fn resolve_field_level_encryption_config(
    mut config: FieldLevelEncryptionConfig,
) -> FieldLevelEncryptionConfig {
    config.comment = Some(config.comment.unwrap_or_default());
    config.query_arg_profile_config = Some(
        config
            .query_arg_profile_config
            .map(resolve_query_arg_profile_config)
            .unwrap_or_else(default_query_arg_profile_config),
    );
    config.content_type_profile_config = Some(
        config
            .content_type_profile_config
            .unwrap_or_else(default_content_type_profile_config),
    );
    config
}

/// The content type-profile mapping a field-level encryption configuration that states none
/// carries.
///
/// Field-level encryption reads the fields it encrypts out of a request BODY, and the one
/// body layout it can read them from is the one the model's `Format` enum admits a single
/// value for — `URLEncoded`, the layout of an `application/x-www-form-urlencoded` body
/// (`smithy_query(query="shape",shape="Format,ContentTypeProfile")`). So the mapping
/// CloudFront supplies covers that one content type under that one format, names no profile
/// of its own — `ContentTypeProfile$ProfileId` is "the profile ID for a field-level
/// encryption content type-profile mapping", and a supplied mapping designates none, leaving
/// the profile to the query argument-profile mapping beside it — and does not forward a body
/// whose content type it does not cover.
pub fn default_content_type_profile_config() -> ContentTypeProfileConfig {
    ContentTypeProfileConfig {
        forward_when_content_type_is_unknown: false,
        content_type_profiles: Some(ContentTypeProfiles {
            quantity: 1,
            items: Some(vec![ContentTypeProfile {
                format: URL_ENCODED_FORMAT.to_string(),
                profile_id: Some(String::new()),
                content_type: FORM_URLENCODED_CONTENT_TYPE.to_string(),
            }]),
        }),
    }
}

/// The only value the model's `Format` enum admits for a content type-profile mapping
/// (`smithy_query(query="shape",shape="Format")` lists it and nothing else).
pub const URL_ENCODED_FORMAT: &str = "URLEncoded";

/// The content type whose body layout `URL_ENCODED_FORMAT` names, and the one the mapping
/// CloudFront supplies covers.
pub const FORM_URLENCODED_CONTENT_TYPE: &str = "application/x-www-form-urlencoded";

/// Resolve the one member of a submitted `QueryArgProfileConfig` the SERVICE supplies: the
/// `Items` list of the wrapper the section states ([`resolve_query_arg_profiles`]).
///
/// `ForwardWhenQueryArgProfileIsUnknown` is NOT among them. It is a `@required` boolean the
/// model gives no `@default` and no value of its own — "Flag to set if you want a request to be
/// forwarded to the origin even if the profile specified by the field-level encryption query
/// argument, fle-profile, is unknown" — so the document this resolution produces, which is the
/// one the mutation that submitted it answers with, carries the boolean that request submitted.
/// WHICH boolean the RECORD is then held with is a separate reading of the same section
/// ([`stored_field_level_encryption_config`]).
pub(super) fn resolve_query_arg_profile_config(
    mut config: QueryArgProfileConfig,
) -> QueryArgProfileConfig {
    config.query_arg_profiles = config.query_arg_profiles.map(resolve_query_arg_profiles);
    config
}

/// The configuration RECORD this service holds for the resolved configuration `config` — the
/// one every read of the resource answers from, and the one the edge enforces.
///
/// It differs from the document the request submitted in ONE member. A configuration whose
/// query argument-profile section maps at least one query argument to a profile is HELD
/// forwarding a request whose named profile it cannot resolve: the record carries
/// `QueryArgProfileConfig$ForwardWhenQueryArgProfileIsUnknown` SET whenever that section's
/// `QueryArgProfiles` maps anything at all, whatever boolean the request submitted for it, and
/// every reader of the record — the resource read, the configuration-document read, the summary
/// a listing carries — therefore reports it set. A section that maps NOTHING is held with the
/// boolean it submitted, which is what leaves a configuration able to hold back a request naming
/// a profile at all.
///
/// Recorded behaviour: the model states no normalisation of this member (it is a `@required`
/// boolean with no `@default`), and the call that SUBMITTED the document answers with the
/// document as submitted ([`resolve_query_arg_profile_config`]) rather than with the record —
/// so the create's and the update's own answers report the submitted boolean while the reads
/// report the stored one.
///
/// Applied wherever a configuration record is WRITTEN — the create and the update alike — so the
/// two cannot disagree about what is held, and so a read-modify-write round trip of the stored
/// record holds the same thing again.
pub fn stored_field_level_encryption_config(
    mut config: FieldLevelEncryptionConfig,
) -> FieldLevelEncryptionConfig {
    if let Some(section) = config.query_arg_profile_config.as_mut() {
        if maps_a_query_argument(section) {
            section.forward_when_query_arg_profile_is_unknown = true;
        }
    }
    config
}

/// Whether a query argument-profile section maps at least one query argument to a profile: the
/// `QueryArgProfiles` wrapper it states carries an entry.
///
/// A section stating no wrapper, and one whose wrapper carries no entries, map nothing — so the
/// `fle-profile` query argument of every request is a profile such a section cannot resolve.
fn maps_a_query_argument(section: &QueryArgProfileConfig) -> bool {
    section
        .query_arg_profiles
        .as_ref()
        .is_some_and(|profiles| {
            profiles
                .items
                .as_ref()
                .is_some_and(|items| !items.is_empty())
        })
}

/// Resolve the `Items` list of a `QueryArgProfiles` wrapper a request states: the mapping
/// CloudFront stores carries its list, so a wrapper that carries no entries carries the EMPTY
/// list rather than no list member at all.
///
/// The wrapper is "a `Quantity` beside the `Items` the quantity counts", and the stored
/// mapping that maps nothing is the one this service supplies for a configuration stating no
/// mapping at all ([`empty_query_arg_profiles`]) — `Quantity` 0 beside an empty list, which is
/// the mapping CloudFront's own answers report for such a configuration. A request that states
/// the wrapper without its optional `Items` describes that same mapping, so it is stored as
/// that mapping and every later read reports the empty list beside the quantity rather than
/// turning a list the request stated as empty into a member that is absent.
pub(super) fn resolve_query_arg_profiles(mut profiles: QueryArgProfiles) -> QueryArgProfiles {
    profiles.items = Some(profiles.items.unwrap_or_default());
    profiles
}

/// The `QueryArgProfiles` wrapper of a mapping that maps no query argument to a profile:
/// `Quantity` 0 beside no entries.
pub(super) fn empty_query_arg_profiles() -> QueryArgProfiles {
    QueryArgProfiles {
        quantity: 0,
        items: Some(Vec::new()),
    }
}

/// The query argument-profile mapping a field-level encryption configuration that states
/// none carries: a mapping of no query argument to any profile, which forwards every request
/// whose query-argument profile it cannot resolve.
///
/// A mapping the SERVICE supplies maps NOTHING, so every profile a viewer could name in the
/// `fle-profile` query argument is unknown to it. The flag that decides what happens to such
/// a request — "Flag to set if you want a request to be forwarded to the origin even if the
/// profile specified by the field-level encryption query argument, fle-profile, is unknown"
/// — is therefore the only setting of the supplied mapping that leaves the configuration
/// usable: set, every request the mapping cannot resolve reaches the origin and the content
/// type-profile mapping beside it decides whether its fields are encrypted
/// ([`default_content_type_profile_config`]); unset, a mapping that resolves nothing would
/// have CloudFront hold back every request naming a profile, which is not a posture a
/// configuration that stated no mapping at all asked for.
///
/// The sibling mapping this service supplies differs because it is not empty: it COVERS the
/// one content type field-level encryption reads fields from, so a content type it cannot
/// resolve is a genuine exception rather than every request, and its own flag stays unset
/// ([`default_content_type_profile_config`]).
///
/// `QueryArgProfileConfig$ForwardWhenQueryArgProfileIsUnknown` is REQUIRED by the model and
/// carries no `@default`, so the mapping cannot be half-present: a configuration that leaves
/// the whole block out still carries the flag, and an update of one cannot leave the block
/// out either ([`QUERY_ARG_PROFILE_CONFIG_REQUIRED_MESSAGE`]), so every reader reports this
/// mapping and a read-modify-write round trip of the configuration stores it again
/// unchanged. A section the request DID state is held under the reading
/// [`stored_field_level_encryption_config`] gives it: the submitted flag for a section that
/// maps nothing, and the flag SET for one that maps a query argument to a profile.
pub fn default_query_arg_profile_config() -> QueryArgProfileConfig {
    QueryArgProfileConfig {
        forward_when_query_arg_profile_is_unknown: true,
        query_arg_profiles: Some(empty_query_arg_profiles()),
    }
}

/// Resolve every member of a submitted `FieldLevelEncryptionProfileConfig` that the SERVICE
/// supplies.
///
/// `Comment` is "An optional comment for the field-level encryption profile" — free text the
/// profile carries, which for one that states none is the empty text rather than no member
/// at all, so a round trip through `UpdateFieldLevelEncryptionProfile` does not turn the
/// member's presence into its absence. `Name`, `CallerReference` and `EncryptionEntities`
/// are required, so nothing is supplied for them.
pub fn resolve_field_level_encryption_profile_config(
    mut config: FieldLevelEncryptionProfileConfig,
) -> FieldLevelEncryptionProfileConfig {
    config.comment = Some(config.comment.unwrap_or_default());
    config
}
