// SPDX-License-Identifier: CC0-1.0

//! What a `null` a field resolved to does to the result AROUND it: the coercion of a resolved
//! value against the type the API's schema declares for that field.
//!
//! "Note that fields can still be set to nullable or non-nullable. If a non-nullable field
//! produces an error, the error will be thrown upwards to the first nullable field available"
//! (`UpdateGraphqlApiRequest$queryDepthLimit`). So a field that did not resolve is never left
//! holding `null` in a position the schema forbids one in: the null travels up to the nearest
//! ancestor whose own type admits one, the error of the field that failed is reported exactly
//! where it failed, and a request no position of which admits the null is answered with `data`
//! itself null.
//!
//! The rule is read against the DECLARED type of each field, whatever it is wrapped in, so it
//! holds for a member of an object and for an element of a list alike.

use super::*;

/// `value` as the type `declared` admits it, or `None` where the null must be PROPAGATED to
/// the field's own parent — a `null` in a position the type declares non-null.
///
/// Read for the value of EVERY field that was resolved, at every level, so one reading serves
/// the operation's root fields, the members of an object and the elements of a list:
///
/// * a non-null position holding `null` admits nothing, so the parent takes the null instead;
/// * a LIST whose element type is non-null and that holds such a null IS the nearest position
///   above that element, so the list itself becomes the null — and, where the list is non-null
///   too, that null travels on to the list's own parent;
/// * every other value stands as it is.
pub(super) fn coerced(declared: &crate::state::TypeRef, value: Json) -> Option<Json> {
    use crate::state::TypeRef;
    match declared {
        TypeRef::NonNull(inner) => match coerced(inner, value) {
            Some(Json::Null) | None => None,
            admitted => admitted,
        },
        TypeRef::List(inner) => match value {
            Json::Array(elements) => {
                let mut admitted = Vec::with_capacity(elements.len());
                for element in elements {
                    let Some(element) = coerced(inner, element) else {
                        return Some(Json::Null);
                    };
                    admitted.push(element);
                }
                Some(Json::Array(admitted))
            }
            other => Some(other),
        },
        TypeRef::Named(_) => Some(value),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::TypeRef;

    /// The named type `name`, as a field's declared type names one.
    fn named(name: &str) -> TypeRef {
        TypeRef::Named(name.to_string())
    }

    /// A `null` is admitted exactly where the declared type admits one, and propagated to the
    /// parent where it does not.
    #[test]
    fn a_null_is_admitted_only_where_the_declared_type_admits_one() {
        /// One row: the type the schema declares, the value the field resolved to, and what
        /// the result holds — `None` for a null the parent must take.
        struct Row {
            case: &'static str,
            declared: TypeRef,
            value: Json,
            expected: Option<Json>,
        }
        // The rows differ along what the rule generalises over: whether the position is
        // nullable, the value's own form (a null, a scalar, a list, an object), and how the
        // declared type is wrapped (a name, a non-null name, a list of either, a non-null
        // list).
        let rows: &[Row] = &[
            Row {
                case: "a null in a nullable position",
                declared: named("String"),
                value: Json::Null,
                expected: Some(Json::Null),
            },
            Row {
                case: "a null in a non-null position",
                declared: TypeRef::NonNull(Box::new(named("String"))),
                value: Json::Null,
                expected: None,
            },
            Row {
                case: "a value in a non-null position",
                declared: TypeRef::NonNull(Box::new(named("String"))),
                value: json!("kept"),
                expected: Some(json!("kept")),
            },
            Row {
                case: "an object in a nullable position",
                declared: named("Widget"),
                value: json!({"id": "w-1"}),
                expected: Some(json!({"id": "w-1"})),
            },
            Row {
                case: "a null element of a list of nullable elements",
                declared: TypeRef::List(Box::new(named("String"))),
                value: json!(["one", Json::Null]),
                expected: Some(json!(["one", Json::Null])),
            },
            Row {
                case: "a null element of a list of non-null elements",
                declared: TypeRef::List(Box::new(TypeRef::NonNull(Box::new(named("String"))))),
                value: json!(["one", Json::Null]),
                expected: Some(Json::Null),
            },
            Row {
                case: "a null element of a non-null list of non-null elements",
                declared: TypeRef::NonNull(Box::new(TypeRef::List(Box::new(TypeRef::NonNull(
                    Box::new(named("String")),
                ))))),
                value: json!([Json::Null]),
                expected: None,
            },
            Row {
                case: "a null element of a nested list of non-null elements",
                declared: TypeRef::List(Box::new(TypeRef::List(Box::new(TypeRef::NonNull(
                    Box::new(named("String")),
                ))))),
                value: json!([["one"], [Json::Null]]),
                expected: Some(json!([["one"], Json::Null])),
            },
            Row {
                case: "a null list in a nullable position",
                declared: TypeRef::List(Box::new(TypeRef::NonNull(Box::new(named("String"))))),
                value: Json::Null,
                expected: Some(Json::Null),
            },
        ];
        for row in rows {
            let actual = coerced(&row.declared, row.value.clone());
            assert_eq!(
                actual, row.expected,
                "case {:?}: expected {:?}, got {actual:?}",
                row.case, row.expected
            );
        }
    }
}
