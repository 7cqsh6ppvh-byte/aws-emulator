// SPDX-License-Identifier: CC0-1.0

//! Which resource type NAMES Config accepts, and how it refuses one that is no resource
//! type at all.
//!
//! Config's own `ResourceType` enumerates the types it RECORDS, and the model declares
//! that set as a closed enum. The set of type names Config can be ASKED about is wider
//! than it: the configuration state of a CloudFormation registry type — a custom
//! resource type, recorded through `PutResourceConfig` — is held under the registry's own
//! type name, which the enum does not list, so a listing of the resources discovered
//! under such a name is a question Config answers (with the resources it holds under that
//! exact name, none when it holds none) rather than one it refuses.
//!
//! So a member naming ONE resource type on a discovered-resource LISTING admits either
//! spelling: a type the model enumerates, or a CloudFormation registry type name. A value
//! that is neither names no resource type in either sense, and is refused with Config's
//! own fixed sentence about a resource type it does not support
//! ([`UNSUPPORTED_RESOURCE_TYPE_MESSAGE`]).
//!
//! The members that take a resource type to RECORD it — the resource types a
//! configuration recorder is told to record — are a narrower question, but not the
//! modelled set either: those name types Config's PUBLISHED CATALOGUE covers, and that
//! catalogue grows between the snapshots a model carries, so a recorder may be told to
//! record a type the enum here does not happen to list. What such a name has to be is a
//! resource type of a SERVICE whose resources Config records ([`is_recordable_resource_type`]):
//! the catalogue grows by types, so a type name under a service namespace the enum already
//! carries is one Config supports or will, while a name under no such namespace names
//! nothing Config records and earns the same fixed sentence. A type the recorder cannot
//! OBSERVE is still storable in a recording group — it simply records nothing of it.

/// How Config refuses a value that is no resource type it supports.
///
/// Config records the resource types its published catalogue covers and that catalogue
/// GROWS, so the service does not read its current value set back to the caller: the
/// sentence is FIXED and request-independent — it quotes neither the value sent nor the
/// types Config supports — and tells the caller to verify the type it named. Recorded on
/// the resource-type association path and stated for the shape rather than for one
/// operation, so it holds wherever a member carrying a resource type is given a value
/// that names none.
pub const UNSUPPORTED_RESOURCE_TYPE_MESSAGE: &str =
    "The resource type you specified is not supported by AWS Config. Verify the resource \
     type, and try again.";

/// The form of a CloudFormation registry type name, as the CloudFormation API's own model
/// declares it (`smithy_query(query="shape", shape="TypeName",
/// model_path="services/service-com-amazonaws-cloudformation-cloudformation/smithy-model/com-amazonaws-cloudformation-cloudformation.json")`
/// gives this `@pattern` beside `@length(10, 204)`): three `::`-separated segments of
/// between two and sixty-four alphanumerics, optionally followed by the module marker.
///
/// The expression is the published one verbatim, so a registry type name is matched by
/// the rule CloudFormation publishes rather than by a reading of it.
const REGISTRY_TYPE_NAME_PATTERN: &str =
    r"^[A-Za-z0-9]{2,64}::[A-Za-z0-9]{2,64}::[A-Za-z0-9]{2,64}(::MODULE){0,1}$";

/// The declared length of a CloudFormation registry type name, from the same shape as
/// [`REGISTRY_TYPE_NAME_PATTERN`] (`@length(10, 204)`).
const REGISTRY_TYPE_NAME_LENGTH: std::ops::RangeInclusive<usize> = 10..=204;

/// [`REGISTRY_TYPE_NAME_PATTERN`], compiled once for the process.
///
/// `None` where the expression could not be compiled — which cannot happen for a constant
/// of this crate, and is carried rather than asserted so no request can be answered with a
/// panic: an uncompilable pattern then admits the value, the same direction the framework's
/// own `@pattern` check takes ("we never reject a value because of an unparseable model
/// pattern", `aws_smithy_schema_server::constraints`).
static REGISTRY_TYPE_NAME: std::sync::LazyLock<Option<::regex::Regex>> =
    std::sync::LazyLock::new(|| ::regex::Regex::new(REGISTRY_TYPE_NAME_PATTERN).ok());

/// Whether `value` is one of the resource types this service's model enumerates — the
/// types Config itself records.
///
/// Read off the generated value set of `com.amazonaws.configservice#ResourceType` rather
/// than a list written here, so this and the request boundary judge the same set.
pub fn is_recorded_resource_type(value: &str) -> bool {
    crate::ops::types::RESOURCE_TYPE_VALUES.contains(&value)
}

/// Whether `value` is a CloudFormation registry type name — the name a custom resource
/// type is registered, and its configuration state recorded, under.
pub fn is_registry_resource_type_name(value: &str) -> bool {
    REGISTRY_TYPE_NAME_LENGTH.contains(&value.chars().count())
        && REGISTRY_TYPE_NAME
            .as_ref()
            .is_none_or(|pattern| pattern.is_match(value))
}

/// The SERVICE NAMESPACE a resource type name carries: everything before its last `::`
/// separator, which is the partition and the service a type belongs to (`AWS::SSM` for
/// `AWS::SSM::Parameter`). `None` for a value carrying no separator at all.
fn service_namespace(value: &str) -> Option<&str> {
    value.rsplit_once("::").map(|(namespace, _)| namespace)
}

/// Every service namespace the modelled set carries, read off that set once for the
/// process — the services whose resources Config records.
static RECORDED_SERVICE_NAMESPACES: std::sync::LazyLock<
    std::collections::HashSet<&'static str>,
> = std::sync::LazyLock::new(|| {
    crate::ops::types::RESOURCE_TYPE_VALUES
        .iter()
        .filter_map(|value| service_namespace(value))
        .collect()
});

/// Whether `value` names a resource type a configuration recorder can be TOLD TO RECORD.
///
/// Either a type the model enumerates, or a well-formed resource type name under a service
/// namespace that set carries: Config publishes the catalogue it records and that catalogue
/// GROWS, so a snapshot of the enum is a lower bound on it rather than its edge, and a type
/// of a service Config already records is one the account may name. A value under no
/// namespace Config records, and one that is no resource type name at all, names nothing
/// this can record.
pub fn is_recordable_resource_type(value: &str) -> bool {
    if is_recorded_resource_type(value) {
        return true;
    }
    is_registry_resource_type_name(value)
        && service_namespace(value)
            .is_some_and(|namespace| RECORDED_SERVICE_NAMESPACES.contains(namespace))
}

/// The refusal a member naming a resource type to RECORD answers `value` with, or `None`
/// when `value` names a type a recorder can be told to record
/// ([`is_recordable_resource_type`]).
///
/// Config's own fixed sentence, the same one a listing answers a value that names no
/// resource type with: the service states it for the shape rather than for one operation.
pub fn unrecordable_resource_type_refusal(value: &str) -> Option<&'static str> {
    (!is_recordable_resource_type(value)).then_some(UNSUPPORTED_RESOURCE_TYPE_MESSAGE)
}

/// The refusal a member naming SEVERAL resource types to record answers with: the one its
/// first unrecordable value earns, or `None` when every value names a recordable type.
pub fn unrecordable_resource_types_refusal<'a>(
    values: impl IntoIterator<Item = &'a str>,
) -> Option<&'static str> {
    values
        .into_iter()
        .find_map(unrecordable_resource_type_refusal)
}

/// How many resource type names ONE list of a recording group may carry.
///
/// A recording group names types out of Config's published catalogue, so that catalogue's own
/// size is the most one of its lists can name — this emulator's snapshot of the catalogue
/// being the modelled value set ([`is_recorded_resource_type`] reads it off the same place) —
/// and a group naming more than that is one the service refuses ("You have reached the limit
/// of the number of resource types you can provide for the recording group", which
/// `InvalidRecordingGroupException` documents). It is what keeps the recording group a
/// recorder holds bounded however many names a sequence of calls offers it.
pub const RECORDING_GROUP_RESOURCE_TYPES_LIMIT: usize = crate::ops::types::RESOURCE_TYPE_VALUES.len();

/// How Config words `ValidationException` for a request naming more resource types for a
/// recorder to record, or to stop recording, than a recording group may carry.
///
/// Neither the model nor a recording states a sentence for this refusal on those operations —
/// the sentence `InvalidRecordingGroupException` documents belongs to the refusal of a
/// recording GROUP, which is a different error class and is what
/// `PutConfigurationRecorder` answers — so this is worded the way this service's other
/// unmodelled input refusals are: about the member that broke the bound and the bound it
/// broke, which is read from the catalogue rather than from the request.
pub fn too_many_recorded_resource_types_message(limit: usize) -> String {
    format!("ResourceTypes must not name more than {limit} resource types")
}

/// The refusal a request naming the resource types a recorder is to record, or to stop
/// recording, earns — or `None` when the list is one such a request may name.
///
/// The LENGTH is judged first, so neither this reading nor the change behind it is sized by
/// what the caller sent: more names than a recording group may carry
/// ([`RECORDING_GROUP_RESOURCE_TYPES_LIMIT`]) earns
/// [`too_many_recorded_resource_types_message`]; then each name is held to the catalogue
/// ([`unrecordable_resource_types_refusal`]).
pub fn recorded_resource_type_list_refusal(values: &[String]) -> Option<String> {
    if values.len() > RECORDING_GROUP_RESOURCE_TYPES_LIMIT {
        return Some(too_many_recorded_resource_types_message(
            RECORDING_GROUP_RESOURCE_TYPES_LIMIT,
        ));
    }
    unrecordable_resource_types_refusal(values.iter().map(String::as_str))
        .map(str::to_string)
}

/// The refusal a discovered-resource listing answers `value` with, or `None` when `value`
/// names a resource type such a listing can be asked about.
///
/// Both spellings are a type name: one the model enumerates, or a CloudFormation registry
/// type name. Everything else — a name with characters no type name carries, an empty
/// value — names no resource type, and earns Config's own fixed sentence.
pub fn unsupported_resource_type_refusal(value: &str) -> Option<&'static str> {
    let named = is_recorded_resource_type(value) || is_registry_resource_type_name(value);
    (!named).then_some(UNSUPPORTED_RESOURCE_TYPE_MESSAGE)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A listing admits a type the model enumerates and a CloudFormation registry type
    /// name, and refuses a value that is neither — whatever way it misses.
    #[test]
    fn a_listing_admits_either_spelling_of_a_resource_type_name() {
        // Accepted rows differ along WHICH spelling they are: types the model
        // enumerates (`crate::ops::types::RESOURCE_TYPE_VALUES`, from
        // `smithy_query(query="shape", shape="ResourceType")`), a third-party registry
        // type, a registry type under another organization's own namespace, one at the
        // published minimum length, and a module type.
        let enumerated = crate::ops::types::RESOURCE_TYPE_VALUES;
        let accepted: Vec<&str> = [
            "AWS::S3::Bucket",
            "AWS::Config::ResourceCompliance",
            enumerated[0],
            enumerated[enumerated.len() - 1],
            "Sim2Real::FidelityProbe::Widget",
            "Organization::Service::Resource",
            // Ten characters: the published minimum length of a registry type name.
            "Ab::Cd::Ef",
            "My::Name::Space::MODULE",
            // A supported type mis-cased is no type Config records, but it IS a
            // registry type name, so a listing is asked about it and holds nothing.
            "aws::s3::bucket",
        ]
        .to_vec();

        for value in accepted {
            let refusal = unsupported_resource_type_refusal(value);
            assert!(
                refusal.is_none(),
                "case {value:?}: a resource type name is admitted, got {refusal:?}"
            );
        }

        // Refused rows differ along HOW the value is no type name at all: characters no
        // segment carries, too few and too many segments, an empty segment, the empty
        // value, and one segment shorter than the published minimum.
        for value in [
            "not-a-resource-type",
            "AWS::S3",
            "AWS::S3::Bucket::Extra",
            "AWS::::Bucket",
            "",
            "A::B::C",
            "AWS::S3::Bucket ",
        ] {
            assert_eq!(
                unsupported_resource_type_refusal(value),
                Some(UNSUPPORTED_RESOURCE_TYPE_MESSAGE),
                "case {value:?}: a value that names no resource type is refused with \
                 Config's own sentence"
            );
        }
    }

    /// A recorder is told to record the types Config's published catalogue covers, which
    /// grows past the modelled snapshot: a type name under a service namespace that
    /// snapshot carries is admitted whether the snapshot lists the type itself or not,
    /// and everything else earns Config's own sentence.
    #[test]
    fn a_recording_member_admits_a_type_of_a_service_config_records() {
        let enumerated = crate::ops::types::RESOURCE_TYPE_VALUES;
        // Admitted rows differ along WHY the name is recordable: types the snapshot
        // enumerates (`crate::ops::types::RESOURCE_TYPE_VALUES`, from
        // `smithy_query(query="shape", shape="ResourceType")`), and types the snapshot does
        // NOT list under service namespaces it does — the Systems Manager parameter, a
        // second type of a service listed once, and a type of a service listed many times.
        for value in [
            "AWS::S3::Bucket",
            enumerated[0],
            enumerated[enumerated.len() - 1],
            "AWS::SSM::Parameter",
            "AWS::QLDB::Journal",
            "AWS::EC2::ThingConfigDoesNotRecordYet",
        ] {
            let refusal = unrecordable_resource_type_refusal(value);
            assert!(
                refusal.is_none(),
                "case {value:?}: a type of a service Config records is admitted, got \
                 {refusal:?}"
            );
        }

        // Refused rows differ along HOW the name is none Config records: a service
        // namespace the catalogue does not carry, a namespace mis-cased, a registry type
        // of another organisation, a module type, and the ways a value is no type name at
        // all (characters no segment carries, too few segments, an empty segment, empty).
        for value in [
            "AWS::NotAReal::ResourceType",
            "aws::s3::bucket",
            "Sim2Real::FidelityProbe::Widget",
            "My::Name::Space::MODULE",
            "not-a-resource-type",
            "AWS::S3",
            "AWS::::Bucket",
            "",
        ] {
            assert_eq!(
                unrecordable_resource_type_refusal(value),
                Some(UNSUPPORTED_RESOURCE_TYPE_MESSAGE),
                "case {value:?}: a type Config records none of is refused with Config's own \
                 sentence"
            );
        }

        // A list is refused for its first unrecordable value, wherever it sits, and
        // admitted when every value names a recordable type.
        for (case, values, refused) in [
            ("every value recordable", vec!["AWS::S3::Bucket", "AWS::SSM::Parameter"], false),
            ("the first value unrecordable", vec!["AWS::Nope::Thing", "AWS::S3::Bucket"], true),
            ("a later value unrecordable", vec!["AWS::S3::Bucket", "AWS::Nope::Thing"], true),
            ("no values at all", Vec::new(), false),
        ] {
            let refusal = unrecordable_resource_types_refusal(values.iter().copied());
            assert_eq!(
                refusal.is_some(),
                refused,
                "case {case:?}: expected refused={refused}, got {refusal:?} for {values:?}"
            );
        }
    }

    /// The two spellings are distinct questions: the modelled set is what Config
    /// RECORDS, and a registry type name is a name, so neither test subsumes the other.
    #[test]
    fn a_registry_type_name_is_not_a_type_config_records() {
        for value in ["Sim2Real::FidelityProbe::Widget", "aws::s3::bucket"] {
            assert!(
                is_registry_resource_type_name(value),
                "case {value:?}: expected a registry type name"
            );
            assert!(
                !is_recorded_resource_type(value),
                "case {value:?}: expected no type Config records"
            );
        }
        for value in ["AWS::S3::Bucket", "AWS::EC2::Volume"] {
            assert!(
                is_recorded_resource_type(value),
                "case {value:?}: expected a type Config records"
            );
        }
    }
}
