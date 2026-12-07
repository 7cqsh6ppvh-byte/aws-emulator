// SPDX-License-Identifier: CC0-1.0

//! The registration members naming a feature this API NO LONGER PROVIDES.
//!
//! # The rule this module implements
//!
//! A member whose shape the model marks as a feature that is gone —
//! `smithy_query(query="shape",shape="InferenceAccelerator")` carries
//! `deprecated { message: "This feature is no longer available.", since: "2023-04-15" }` —
//! asks for capacity Amazon ECS no longer attaches to a task. The member is still DECLARED,
//! so a request carrying it deserializes and reaches the handler, and the service refuses it
//! naming the FIELD at fault ([`unsupported_field_message`]): there is nothing the caller can
//! put in it that the feature would be provided for.
//!
//! The refusal is weighed before any revision is allocated, so a registration Amazon ECS
//! refuses advances the family's revision counter by nothing. A member the request left out,
//! and one that carries an EMPTY list, asks for no such capacity at all — the same reading
//! every other list a rule of this crate is derived from is given — so neither is refused.

use crate::ops::types::InferenceAccelerator;

/// `RegisterTaskDefinition$inferenceAccelerators`, as a refusal of it names the field.
pub const FIELD_INFERENCE_ACCELERATORS: &str = "inferenceAccelerators";

/// `ClientException$message` for a request that carries a field naming a feature this API no
/// longer provides: Amazon ECS names the FIELD and nothing else of the request — the field is
/// the one thing the caller has to take out.
pub fn unsupported_field_message(field: &str) -> String {
    format!("Unsupported field '{field}'.")
}

/// The refusal a registration earns for asking for Elastic Inference accelerators, or `None`
/// when it asks for none.
pub fn retired_feature_violation(
    inference_accelerators: Option<&[InferenceAccelerator]>,
) -> Option<String> {
    inference_accelerators
        .is_some_and(|accelerators| !accelerators.is_empty())
        .then(|| unsupported_field_message(FIELD_INFERENCE_ACCELERATORS))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: a registration asking for an Elastic Inference accelerator is refused naming the
    /// field, whatever device it asks for and however many; one asking for none is not.
    #[test]
    fn an_elastic_inference_accelerator_is_refused() {
        /// An accelerator of device `name` and type `kind`.
        fn accelerator(name: &str, kind: &str) -> InferenceAccelerator {
            InferenceAccelerator {
                device_name: name.to_string(),
                device_type: kind.to_string(),
            }
        }

        // (case, the member the request carried, refused)
        let rows: &[(&str, Option<Vec<InferenceAccelerator>>, bool)] = &[
            ("the member left out", None, false),
            ("an empty list", Some(vec![]), false),
            (
                "one accelerator",
                Some(vec![accelerator("device1", "eia2.medium")]),
                true,
            ),
            (
                "another device type",
                Some(vec![accelerator("gpu0", "eia2.xlarge")]),
                true,
            ),
            (
                "two accelerators",
                Some(vec![
                    accelerator("device1", "eia2.medium"),
                    accelerator("device2", "eia2.large"),
                ]),
                true,
            ),
        ];
        for (case, declared, refused) in rows {
            let message = unsupported_field_message(FIELD_INFERENCE_ACCELERATORS);
            let answer = retired_feature_violation(declared.as_deref());
            assert_eq!(
                answer.as_deref(),
                refused.then_some(message.as_str()),
                "case {case:?}: expected refused == {refused}, got {answer:?}"
            );
        }
    }
}
