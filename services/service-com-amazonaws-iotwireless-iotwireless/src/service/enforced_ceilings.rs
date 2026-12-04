// SPDX-License-Identifier: CC0-1.0

//! The numeric ceilings this service ENFORCES below the `@range` maximum its shipped model
//! declares.
//!
//! # The rule
//!
//! A shipped model's `@range` is the WIDEST value the shape admits; where the service itself
//! admits less, the narrower ceiling is the one that decides both halves of the answer — the
//! value a create is accepted at, and the limit the refusal of a wider value quotes. A client
//! that reads the refusal to learn the permitted ceiling, and a create that the emulator
//! accepts, must therefore agree with the service rather than with the model snapshot.
//!
//! One row per such member ([`ENFORCED_CEILINGS`]), keyed on the OPERATION as well as the
//! member path, because a path is a position in one input and two inputs can spell the same
//! position: `loRaWAN.maxEirp` is the LoRaWAN device profile's `MaxEirp` on a device-profile
//! create and the gateway's own, differently bounded, `GatewayMaxEirp` on a gateway create
//! (`smithy_query(query="shape", shape="LoRaWANDeviceProfile,LoRaWANGateway")`). The
//! operation being served is in scope throughout the walk
//! (`service_common::restated_refusal::served_operation`), so the row can name it.
//!
//! The two halves are served from that one table:
//!
//! * the boundary validator refuses a value above the MODEL's maximum and reports that
//!   maximum, so the clause is restated at the enforced one
//!   ([`at_the_enforced_ceiling`], reached from [`super::refusal_wording`]);
//! * a value between the enforced ceiling and the model's maximum reaches the HANDLER, which
//!   refuses it there in the same sentence the front door would have stated
//!   ([`above_the_ceiling_message`]).
//!
//! Nothing about the envelope, the clause or the requirement's wording is spelled here: both
//! come out of the shared layers that word every refusal of this service
//! (`service_common::validation_message`), so a ceiling the handler refuses reads exactly
//! like one the front door refused.

use aws_smithy_schema_server::constraints::{Violation, ViolationKind};
use service_common::validation_message;

/// One member whose numeric ceiling this service enforces below the model's declared
/// `@range` maximum.
#[derive(Debug, Clone, Copy)]
pub struct EnforcedCeiling {
    /// The operation whose input carries the member, as the routing table names it.
    pub operation: &'static str,
    /// The member's dotted lowerCamel path in that input, as the validating walk spells it.
    pub member_path: &'static str,
    /// The ceiling the service admits up to and states, inclusive.
    pub ceiling: i64,
}

/// The member path a device profile's LoRaWAN EIRP sits at on a device-profile create.
pub const DEVICE_PROFILE_MAX_EIRP_PATH: &str = "loRaWAN.maxEirp";

/// The EIRP ceiling this service admits for a LoRaWAN device profile.
///
/// The shipped model declares `LoRaWANDeviceProfile$MaxEirp` over `@range` 0..36
/// (`smithy_query(query="shape", shape="LoRaWANDeviceProfile")`), which is wider than the
/// service: a recorded refusal of a value above the limit quotes 15, so 15 is the highest
/// value a profile is created at and the limit the refusal states.
pub const DEVICE_PROFILE_MAX_EIRP: i64 = 15;

/// Every member this service enforces a narrower ceiling for — see the module header for why
/// a row names its operation.
pub const ENFORCED_CEILINGS: &[EnforcedCeiling] = &[EnforcedCeiling {
    operation: "CreateDeviceProfile",
    member_path: DEVICE_PROFILE_MAX_EIRP_PATH,
    ceiling: DEVICE_PROFILE_MAX_EIRP,
}];

/// The ceiling this service enforces for `member_path` on `operation`, or `None` for a member
/// whose model-declared maximum is the one the service enforces.
#[must_use]
pub fn enforced_ceiling(operation: &str, member_path: &str) -> Option<i64> {
    ENFORCED_CEILINGS
        .iter()
        .find(|row| row.operation == operation && row.member_path == member_path)
        .map(|row| row.ceiling)
}

/// `violation` with the numeric ceiling it states replaced by the one this service enforces.
///
/// Only the limit moves: the member path, the value half and the requirement's wording keep
/// coming from the one place that writes them. A violation of any other class, a member with
/// no row, and a refusal raised outside a served operation (where no row can be matched) come
/// back untouched.
#[must_use]
pub fn at_the_enforced_ceiling(violation: &Violation, operation: Option<&str>) -> Violation {
    if !matches!(violation.kind, ViolationKind::MaxValue(_)) {
        return violation.clone();
    }
    let Some(ceiling) = operation.and_then(|operation| enforced_ceiling(operation, &violation.path))
    else {
        return violation.clone();
    };
    Violation {
        kind: ViolationKind::MaxValue(ceiling.to_string()),
        ..violation.clone()
    }
}

/// The whole message this service states for a value above an enforced ceiling, for the
/// HANDLER that checks one the boundary validator cannot — the enforced ceiling being below
/// the model's, a value between the two passes the front door and is refused where the
/// resource is created.
///
/// The same envelope and clause as a refusal the front door raised for the same member, built
/// from the same shared layers, so one value above the ceiling reads alike whichever of the
/// two refused it. The value half is dropped for the same reason the front door drops it on
/// this stack ([`super::refusal_envelope`]): the submitted value is withheld.
///
/// TOTAL: a clause this builds always carries the value half the drop removes, and one clause
/// is always an envelope, so neither shared layer can decline it — and a handler refusing a
/// request must have a sentence to refuse it with, so each falls back to what it was handed
/// rather than to no message at all.
#[must_use]
pub fn above_the_ceiling_message(member_path: &str, ceiling: i64) -> String {
    let violation = Violation {
        path: member_path.to_string(),
        kind: ViolationKind::MaxValue(ceiling.to_string()),
        // No value half: this stack withholds the value the request submitted, and the
        // framework's `null` is not that value either.
        value: None,
        sensitive: false,
    };
    let clause =
        validation_message::valueless_clause(&violation).unwrap_or_else(|| violation.message());
    validation_message::envelope_over(std::slice::from_ref(&clause)).unwrap_or(clause)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One violation at `path` holding `value`.
    fn violation(path: &str, kind: ViolationKind, value: Option<&str>) -> Violation {
        Violation {
            path: path.to_string(),
            kind,
            value: value.map(str::to_string),
            sensitive: false,
        }
    }

    /// RULE: a numeric ceiling is stated at the value the service enforces, which is the
    /// row's and not the model's — and only for the operation whose row names the member.
    #[test]
    fn a_narrowed_ceiling_is_stated_at_the_value_the_service_enforces() {
        // (case, the operation served, the path, the ceiling the walk carried, the one stated)
        let rows: &[(&str, Option<&str>, &str, &str, &str)] = &[
            (
                "the device profile EIRP, whose model range is wider",
                Some("CreateDeviceProfile"),
                DEVICE_PROFILE_MAX_EIRP_PATH,
                "36",
                "15",
            ),
            (
                "the gateway EIRP, the same path on another input",
                Some("CreateWirelessGateway"),
                DEVICE_PROFILE_MAX_EIRP_PATH,
                "30",
                "30",
            ),
            (
                "another member of the same input",
                Some("CreateDeviceProfile"),
                "loRaWAN.maxDutyCycle",
                "100",
                "100",
            ),
            (
                "a refusal raised with no operation in scope",
                None,
                DEVICE_PROFILE_MAX_EIRP_PATH,
                "36",
                "36",
            ),
        ];

        for (case, operation, path, carried, stated) in rows {
            let carried = violation(path, ViolationKind::MaxValue((*carried).to_string()), Some("99"));
            let restated = at_the_enforced_ceiling(&carried, *operation);
            assert_eq!(
                restated.kind,
                ViolationKind::MaxValue((*stated).to_string()),
                "case {case:?}: expected the ceiling stated as {stated}, got {:?}",
                restated.kind
            );
            assert_eq!(
                (restated.path, restated.value),
                (carried.path, carried.value),
                "case {case:?}: only the ceiling moves"
            );
        }
    }

    /// RULE: a violation of any other class is stated exactly as the framework states it,
    /// whichever member carried it.
    #[test]
    fn another_constraint_class_is_untouched() {
        // (case, the violation)
        let rows: &[(&str, Violation)] = &[
            (
                "a numeric floor on the narrowed member",
                violation(
                    DEVICE_PROFILE_MAX_EIRP_PATH,
                    ViolationKind::MinValue("0".to_string()),
                    Some("-1"),
                ),
            ),
            (
                "a length ceiling",
                violation("name", ViolationKind::MaxLength(256), Some("x")),
            ),
            (
                "an absent required member",
                violation("loRaWAN", ViolationKind::MissingRequiredMember, None),
            ),
        ];

        for (case, carried) in rows {
            assert_eq!(
                at_the_enforced_ceiling(carried, Some("CreateDeviceProfile")).message(),
                carried.message(),
                "case {case:?}: expected the framework's own clause"
            );
        }
    }

    /// RULE: a handler's own refusal of a value above the ceiling states the sentence the
    /// front door states for the same member and ceiling.
    #[test]
    fn a_handler_states_the_front_doors_sentence() {
        let carried = violation(
            DEVICE_PROFILE_MAX_EIRP_PATH,
            ViolationKind::MaxValue("36".to_string()),
            Some("40"),
        );
        let front_door = at_the_enforced_ceiling(&carried, Some("CreateDeviceProfile"));
        let stated = above_the_ceiling_message(DEVICE_PROFILE_MAX_EIRP_PATH, DEVICE_PROFILE_MAX_EIRP);
        assert_eq!(
            stated,
            "1 validation error detected: Value at 'loRaWAN.maxEirp' failed to satisfy \
             constraint: Member must have value less than or equal to 15",
            "expected the one sentence above the ceiling, got {stated:?}"
        );
        assert!(
            stated.ends_with(
                validation_message::valueless_clause(&front_door)
                    .expect("the front door's clause drops its value half")
                    .as_str()
            ),
            "expected the front door's own clause, got {stated:?}"
        );
    }
}
