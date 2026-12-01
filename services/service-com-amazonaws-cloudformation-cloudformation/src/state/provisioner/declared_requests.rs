// SPDX-License-Identifier: CC0-1.0

//! The two readings every per-type arm of [`super`] needs about ONE declaration and the answer
//! the owning service gave it: the request a declaration describes, and the identifier that
//! service minted for the resource it created.
//!
//! Both are the same question for every type whose properties ARE the members of its create,
//! spelled identically on both sides — which is most of the catalogue — so they live here
//! rather than once per arm.

use super::*;

/// The request one declaration describes: the members named identically on both sides
/// (`members`), each exactly as the declaration resolved it.
///
/// The values are passed through rather than re-rendered as text: a number, a boolean, a map
/// and a list of structures are each that on the owning service's side as well as on the
/// template's, so a value re-spelled as a string would be a value that service refuses. A
/// property declared as `null` states no value at all, so it is left out rather than sent as a
/// null member.
pub(super) fn declared_request(properties: &Value, members: &[&str]) -> Map<String, Value> {
    let mut request = Map::new();
    if let Some(declared) = properties.as_object() {
        for member in members {
            match declared.get(*member) {
                Some(Value::Null) | None => continue,
                Some(value) => request.insert((*member).to_string(), value.clone()),
            };
        }
    }
    request
}

/// The id the owning service minted for the resource it answered with, under the member that
/// carries it.
///
/// An answer carrying none would leave no handle a client could call that service with and
/// nothing for the stack to publish, so it is a failed create rather than a created resource.
/// `what` is the resource in the service's own words, which is what the report names.
pub(super) fn answered_id(answered: &Value, member: &str, what: &str) -> Result<String, Refusal> {
    let id = reported_text(answered, member).unwrap_or_default();
    if id.is_empty() {
        return Err(Refusal {
            code: "InternalFailure".to_string(),
            message: format!("AWS Systems Manager answered a created {what} without a {member}"),
        });
    }
    Ok(id)
}
