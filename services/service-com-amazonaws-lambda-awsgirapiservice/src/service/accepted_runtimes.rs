// SPDX-License-Identifier: CC0-1.0

//! WHICH runtime identifiers a layer listing's compatibility FILTER admits, and the one
//! sentence a value outside that set is refused with.
//!
//! # The rule
//!
//! `ListLayers$CompatibleRuntime` and `ListLayerVersions$CompatibleRuntime` are both "a
//! runtime identifier" a listing narrows its answer by, and both target the model's
//! `Runtime` enum (`smithy_query(query="operation",
//! operation="ListLayers,ListLayerVersions")`). The set of identifiers Lambda ADMITS at that
//! filter is WIDER than the set that enum publishes: beside every published runtime it takes
//! the retired identifiers the enum no longer carries and the Greengrass runtime ARNs a
//! layer's compatibility can be declared against ([`ACCEPTED_RUNTIMES`]). So the filter
//! takes any of them — answering the layers whose newest held version declares the
//! identifier, which for one no held layer declares is an empty page rather than a refusal —
//! and refuses everything else, naming the whole admitted set in the clause.
//!
//! That set is therefore what the refusal STATES as well as what the filter takes: the
//! value set an enumerated member's clause lists is the set that member accepts, so a client
//! that reads the list to pick a usable value is never told about a value the listing would
//! refuse, nor refused one it would have taken. The order the set is listed in is the
//! service's own — neither the model's declaration order nor a sort of the values — so it is
//! recorded here rather than computed.
//!
//! # What is this module's and what is not
//!
//! Only the admitted SET and the member it is stated at. The clause and the envelope around
//! it are the framework's own rendering of a violation
//! (`aws_smithy_schema_server::envelope` over a `ViolationKind::EnumValue`), the same one the
//! boundary walk's refusal of any other enumerated member goes through, so one rejected
//! value reads alike whichever check refused it; and the ORDER every OTHER enum of this
//! model is stated in stays [`super::reported_enum_order`]'s.
//!
//! The check runs in the two listing handlers rather than at the request boundary, because
//! the boundary walk judges a member against the model's own enum and so could admit only
//! the published runtimes: both members therefore carry `skip_validation` on their input
//! shapes (see [`crate::ops::types::list_layers_types`] and
//! [`crate::ops::types::list_layer_versions_types`]), which takes those two members — and
//! only those two — out of that walk.
//!
//! A function's own `Runtime` is NOT this question: that member names the execution
//! environment a function RUNS in, which this service provides one of per published runtime,
//! so it keeps the model's set and the boundary walk's judgement of it.

use smithy_server_runtime::{Violation, ViolationKind};

/// The member path a clause about either listing's compatibility filter is stated at: the
/// lower-camel wire name of the `CompatibleRuntime` member, which is how the framework's own
/// constraint walk spells a member in a violation path.
const COMPATIBLE_RUNTIME: &str = "compatibleRuntime";

/// Every runtime identifier a layer listing's compatibility filter admits, in the order this
/// service states them in.
///
/// It holds every value the model's `Runtime` enum publishes
/// (`smithy_query(query="shape", shape="Runtime")`, which
/// [`crate::ops::RUNTIME_VALUES`] carries and this table's own test checks it against) PLUS
/// the identifiers Lambda still admits at this filter that the enum does not publish: the
/// retired runtimes `ruby2.6`, `python2.7-greengrass`, `go1.9`, `nodejs8.x`, `nodejs8.9` and
/// `python3.4`, the internal identifiers `nasa` and `byol`, and the Greengrass runtime ARN of
/// each partition.
///
/// Both the membership and the ORDER are recorded from the answer the corpus unit
/// `lambda-lls-list-filter-and-paging-parameter-mistakes` carries for a `CompatibleRuntime`
/// outside the set, at `ListLayers` and at `ListLayerVersions` alike — neither is derivable
/// from the model, which publishes fewer values and declares them in another order.
pub(crate) const ACCEPTED_RUNTIMES: &[&str] = &[
    "ruby2.6",
    "dotnetcore1.0",
    "python3.7",
    "nodejs8.10",
    "nasa",
    "ruby2.7",
    "python2.7-greengrass",
    "dotnetcore2.0",
    "python3.8",
    "java21",
    "java8.al2023",
    "dotnet6",
    "dotnetcore2.1",
    "python3.9",
    "java11",
    "nodejs6.10",
    "provided",
    "dotnetcore3.1",
    "dotnet8",
    "arn:aws-cn:greengrass:::runtime/function/executable",
    "java25",
    "java17",
    "nodejs",
    "nodejs4.3",
    "java8.al2",
    "java17.al2023",
    "arn:aws-us-gov:greengrass:::runtime/function/executable",
    "custom",
    "go1.x",
    "dotnet10",
    "nodejs20.x",
    "go1.9",
    "byol",
    "nodejs10.x",
    "provided.al2023",
    "nodejs22.x",
    "java11.al2023",
    "python3.10",
    "java8",
    "nodejs12.x",
    "python3.11",
    "nodejs24.x",
    "nodejs8.x",
    "python3.12",
    "nodejs14.x",
    "nodejs8.9",
    "nodejs26.x",
    "python3.13",
    "python3.14",
    "nodejs16.x",
    "python3.15",
    "provided.al2",
    "ruby4.0",
    "nodejs4.3-edge",
    "nodejs18.x",
    "arn:aws:greengrass:::runtime/function/executable",
    "ruby3.2",
    "python3.4",
    "ruby3.3",
    "ruby3.4",
    "ruby2.5",
    "python3.6",
    "python2.7",
];

/// Whether `runtime` is an identifier a layer listing's compatibility filter admits, which
/// is also every identifier its refusal advertises ([`ACCEPTED_RUNTIMES`]).
#[must_use]
pub(crate) fn is_accepted_runtime(runtime: &str) -> bool {
    ACCEPTED_RUNTIMES.contains(&runtime)
}

/// The whole refusal message for the compatibility filter a listing was given, or `None`
/// when the value is one the filter admits — and when no filter was given at all, which
/// narrows nothing and so can break nothing.
///
/// The sentence is the framework's own clause for a value outside an enumerated member's
/// set, in the envelope it words one broken constraint in, over the set this service admits
/// at that member: the refusal the boundary walk would have raised, with the service's own
/// value set in place of the model's.
#[must_use]
pub(crate) fn refusing_compatible_runtime(runtime: Option<&str>) -> Option<String> {
    let runtime = runtime?;
    if is_accepted_runtime(runtime) {
        return None;
    }
    ::aws_smithy_schema_server::envelope(&[Violation {
        path: COMPATIBLE_RUNTIME.to_string(),
        kind: ViolationKind::EnumValue(
            ACCEPTED_RUNTIMES
                .iter()
                .map(|value| (*value).to_string())
                .collect(),
        ),
        value: Some(runtime.to_string()),
        sensitive: false,
    }])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every runtime the model publishes is one the filter admits: the set this service
    /// states is the model's plus the identifiers it still takes, never fewer, so a runtime
    /// added to the model cannot silently drop out of the filter's answer.
    #[test]
    fn every_published_runtime_is_admitted() {
        for published in crate::ops::RUNTIME_VALUES {
            assert!(
                is_accepted_runtime(published),
                "case {published:?}: the model publishes this runtime, so the compatibility \
                 filter must admit it; the admitted set is {ACCEPTED_RUNTIMES:?}"
            );
        }
    }

    /// The identifiers beyond the model's are the recorded ones, and the set holds each value
    /// once: a clause lists a value set, so a repeated value would state the same identifier
    /// twice.
    #[test]
    fn the_admitted_set_is_the_recorded_one() {
        let beyond: Vec<&str> = ACCEPTED_RUNTIMES
            .iter()
            .copied()
            .filter(|value| !crate::ops::RUNTIME_VALUES.contains(value))
            .collect();
        assert_eq!(
            beyond,
            vec![
                "ruby2.6",
                "nasa",
                "python2.7-greengrass",
                "arn:aws-cn:greengrass:::runtime/function/executable",
                "arn:aws-us-gov:greengrass:::runtime/function/executable",
                "go1.9",
                "byol",
                "nodejs8.x",
                "nodejs8.9",
                "arn:aws:greengrass:::runtime/function/executable",
                "python3.4",
            ],
            "the identifiers admitted beyond the ones the model publishes must be the \
             recorded ones, got {beyond:?}"
        );
        let mut unique: Vec<&str> = ACCEPTED_RUNTIMES.to_vec();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(
            unique.len(),
            ACCEPTED_RUNTIMES.len(),
            "the admitted set must hold each identifier once, got {ACCEPTED_RUNTIMES:?}"
        );
    }

    /// A value outside the set is refused with the clause the framework words for an
    /// enumerated member, naming the member and quoting the value as it was submitted; one
    /// inside it, and an absent filter, are refused with nothing.
    #[test]
    fn a_value_outside_the_set_is_refused_naming_the_member() {
        let refused = refusing_compatible_runtime(Some("Nodejs20.x"))
            .expect("a value outside the admitted set is refused");
        assert_eq!(
            refused,
            format!(
                "1 validation error detected: Value 'Nodejs20.x' at 'compatibleRuntime' failed \
                 to satisfy constraint: Member must satisfy enum value set: [{}]",
                ACCEPTED_RUNTIMES.join(", ")
            ),
            "the refusal must state the clause over the admitted set, got {refused:?}"
        );
        for admitted in ["nodejs20.x", "python3.4", "byol"] {
            assert!(
                refusing_compatible_runtime(Some(admitted)).is_none(),
                "case {admitted:?}: an admitted identifier must not be refused"
            );
        }
        assert!(
            refusing_compatible_runtime(None).is_none(),
            "a listing that names no runtime narrows nothing, so nothing is refused"
        );
    }
}
