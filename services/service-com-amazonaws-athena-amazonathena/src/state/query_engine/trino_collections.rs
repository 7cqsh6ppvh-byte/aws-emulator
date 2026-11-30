// SPDX-License-Identifier: CC0-1.0

//! The COLLECTION readings of Athena's own SQL library that the engine under [`super`] has no
//! implementation of: the functions that answer over a whole array or a whole map rather than
//! over one scalar.
//!
//! Athena's SQL is Trino's, whose array-functions and map-functions chapters carry
//! `cardinality`, `element_at`, `contains`, `array_position`, `array_join`, `array_max`,
//! `array_min`, `array_distinct`, `array_sort`, `slice`, `map_keys` and `map_values`. The
//! engine under [`super`] (SQLite) carries none of those names and resolves a call of one as
//! no function at all, so a statement AWS answers — the projection of a JSON-SerDe table's
//! nested columns is the standard one — was refused as naming a function that does not exist.
//!
//! Each reading is registered as a function of the engine, under the name Athena's own SQL
//! calls it by, exactly as the aggregates and the date/time readings beside it are
//! ([`super::trino_aggregates`], [`super::trino_datetime`]): a statement that writes the call
//! is planned and run by the engine like any other call, and nothing rewrites or matches on
//! the submitted text.
//!
//! A COLLECTION value is carried in this engine as the JSON document the stored object held
//! it as — which is how a nested column is materialised
//! (`super::super::catalog_sql::data::engine_type` holds it as character data) and the same
//! document the readings INTO such a value address
//! (`super::super::catalog_sql::nested_values`). So each function here reads its argument as
//! that document and computes over the values it holds, and one that answers a collection
//! answers a document of the same kind — so a further reading of its result addresses the
//! same values. What one call may hold is bounded by the engine's own cap on the size of a
//! single value (`super::MAX_VALUE_BYTES`), which is what the document arrives under, and each
//! reading is one pass (or one sort) over the elements that document holds — so no call can
//! spend more on one value than reading it costs.

use ::std::cmp::Ordering;

use ::rusqlite::functions::{Context, FunctionFlags};
use ::rusqlite::types::{Value, ValueRef};
use ::serde_json::Value as Json;

/// `cardinality(x)`: "Returns the cardinality (size) of the array x" — and of a map, which
/// the map-functions chapter gives the same reading.
pub(super) const CARDINALITY: &str = "cardinality";

/// `element_at(array(E), index)`: "Returns element of array at given index … If index < 0,
/// element_at accesses elements from the last to the first"; `element_at(map(K, V), key)`:
/// "Returns value for given key, or NULL if the key is not contained in the map".
pub(super) const ELEMENT_AT: &str = "element_at";

/// `contains(x, element)`: "Returns true if the array x contains the element."
pub(super) const CONTAINS: &str = "contains";

/// `array_position(x, element)`: "Returns the position of the first occurrence of the element
/// in array x (or 0 if not found)."
pub(super) const ARRAY_POSITION: &str = "array_position";

/// `array_join(x, delimiter, null_replacement)`: "Concatenates the elements of the given array
/// using the delimiter and an optional string to replace nulls."
pub(super) const ARRAY_JOIN: &str = "array_join";

/// `array_max(x)`: "Returns the maximum value of input array."
pub(super) const ARRAY_MAX: &str = "array_max";

/// `array_min(x)`: "Returns the minimum value of input array."
pub(super) const ARRAY_MIN: &str = "array_min";

/// `array_distinct(x)`: "Remove duplicate values from the array x."
pub(super) const ARRAY_DISTINCT: &str = "array_distinct";

/// `array_sort(x)`: "Sorts and returns the array x. The elements of x must be orderable. Null
/// elements will be placed at the end of the returned array."
pub(super) const ARRAY_SORT: &str = "array_sort";

/// `slice(x, start, length)`: "Subsets array x starting from index start (or starting from the
/// end if start is negative) with a length of length."
pub(super) const SLICE: &str = "slice";

/// `map_keys(x)`: "Returns all the keys in the map x."
pub(super) const MAP_KEYS: &str = "map_keys";

/// `map_values(x)`: "Returns all the values in the map x."
pub(super) const MAP_VALUES: &str = "map_values";

/// Where an ARRAY's first element is, as Athena's SQL counts: "the first element of an array
/// is at index 1" — the same count the readings into a stored array use
/// (`super::super::catalog_sql::nested_values`).
const FIRST_ELEMENT: i64 = 1;

/// What `array_position` answers for an element the array does not hold: "or 0 if not found",
/// which is no position at all in a count that starts at one.
const NO_POSITION: i64 = 0;

/// Register every collection reading of this module on `connection`, so a statement that
/// calls one is planned and run by the engine like any other call.
pub(super) fn register_trino_collections(
    connection: &::rusqlite::Connection,
) -> ::rusqlite::Result<()> {
    let flags = FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC;
    connection.create_scalar_function(CARDINALITY, 1, flags, size_of_collection)?;
    connection.create_scalar_function(ELEMENT_AT, 2, flags, element_at)?;
    connection.create_scalar_function(CONTAINS, 2, flags, contains)?;
    connection.create_scalar_function(ARRAY_POSITION, 2, flags, array_position)?;
    // The null replacement is optional, so both arities the signature admits are registered.
    for arity in [2, 3] {
        connection.create_scalar_function(ARRAY_JOIN, arity, flags, array_join)?;
    }
    connection.create_scalar_function(ARRAY_MAX, 1, flags, |context| {
        extreme(context, ARRAY_MAX, Extreme::Greatest)
    })?;
    connection.create_scalar_function(ARRAY_MIN, 1, flags, |context| {
        extreme(context, ARRAY_MIN, Extreme::Least)
    })?;
    connection.create_scalar_function(ARRAY_DISTINCT, 1, flags, array_distinct)?;
    connection.create_scalar_function(ARRAY_SORT, 1, flags, array_sort)?;
    connection.create_scalar_function(SLICE, 3, flags, slice)?;
    connection.create_scalar_function(MAP_KEYS, 1, flags, |context| {
        map_members(context, MAP_KEYS, Member::Key)
    })?;
    connection.create_scalar_function(MAP_VALUES, 1, flags, |context| {
        map_members(context, MAP_VALUES, Member::Value)
    })
}

/// The engine's own refusal, carrying the sentence the execution reports.
fn refused(message: String) -> ::rusqlite::Error {
    ::rusqlite::Error::UserFunctionError(message.into())
}

/// What a call reports when its argument is no collection of the kind it reads.
fn not_a_collection(named: &str, kind: &str) -> ::rusqlite::Error {
    refused(format!("{named} takes {kind}"))
}

/// The DOCUMENT one argument carries, or `None` when the argument is NULL — a call over a
/// NULL collection answers NULL, as every reading here does.
fn document(context: &Context<'_>, index: usize) -> ::rusqlite::Result<Option<Json>> {
    let text = match context.get_raw(index) {
        ValueRef::Null => return Ok(None),
        ValueRef::Text(bytes) | ValueRef::Blob(bytes) => String::from_utf8_lossy(bytes).into_owned(),
        // A number or a boolean is one scalar value and no collection at all, so there is no
        // document to read; the caller words the refusal for the kind it wanted.
        ValueRef::Integer(..) | ValueRef::Real(..) => return Ok(Some(Json::Null)),
    };
    Ok(Some(
        ::serde_json::from_str::<Json>(&text).unwrap_or(Json::Null),
    ))
}

/// The ELEMENTS of the array one argument carries, or `None` for a NULL argument.
fn elements(context: &Context<'_>, index: usize, named: &str) -> ::rusqlite::Result<Option<Vec<Json>>> {
    let Some(document) = document(context, index)? else {
        return Ok(None);
    };
    match document {
        Json::Array(elements) => Ok(Some(elements)),
        _ => Err(not_a_collection(named, "an array")),
    }
}

/// `cardinality(x)`: how many elements an array holds, or how many entries a map holds.
fn size_of_collection(context: &Context<'_>) -> ::rusqlite::Result<Value> {
    let Some(document) = document(context, 0)? else {
        return Ok(Value::Null);
    };
    let counted = match document {
        Json::Array(elements) => elements.len(),
        Json::Object(entries) => entries.len(),
        _ => return Err(not_a_collection(CARDINALITY, "an array or a map")),
    };
    Ok(Value::Integer(i64::try_from(counted).unwrap_or(i64::MAX)))
}

/// `element_at(x, index_or_key)`: the element an array holds at a position, counted from one
/// and from the END for a negative position, or the value a map holds under a key.
///
/// An index outside the array, and a key the map does not hold, answer NULL: this reading
/// "returns NULL for out-of-range" where the subscript operator fails.
fn element_at(context: &Context<'_>) -> ::rusqlite::Result<Value> {
    let Some(document) = document(context, 0)? else {
        return Ok(Value::Null);
    };
    let addressed = context.get_raw(1);
    match document {
        Json::Array(held) => {
            let at = match addressed {
                ValueRef::Null => return Ok(Value::Null),
                ValueRef::Integer(number) => number,
                #[allow(clippy::cast_possible_truncation)]
                ValueRef::Real(number) => number as i64,
                ValueRef::Text(..) | ValueRef::Blob(..) => {
                    return Err(refused(format!(
                        "{ELEMENT_AT} addresses an array by a position"
                    )))
                }
            };
            let count = i64::try_from(held.len()).unwrap_or(i64::MAX);
            // A positive position counts from the first element, a negative one back from the
            // last, and zero addresses no element of an array counted from one.
            let from_start = match at.cmp(&0) {
                Ordering::Greater => at - FIRST_ELEMENT,
                Ordering::Less => count + at,
                Ordering::Equal => return Ok(Value::Null),
            };
            Ok(usize::try_from(from_start)
                .ok()
                .and_then(|at| held.get(at))
                .map_or(Value::Null, as_sql))
        }
        Json::Object(held) => {
            let key = match addressed {
                ValueRef::Null => return Ok(Value::Null),
                value => json_of(value),
            };
            // A map's keys are the member names of its document, so a key of any type
            // addresses the member its own text names.
            let named = member_name(&key);
            Ok(held.get(&named).map_or(Value::Null, as_sql))
        }
        _ => Err(not_a_collection(ELEMENT_AT, "an array or a map")),
    }
}

/// `contains(x, element)`: whether an array holds a value equal to the one given.
fn contains(context: &Context<'_>) -> ::rusqlite::Result<Value> {
    let Some(held) = elements(context, 0, CONTAINS)? else {
        return Ok(Value::Null);
    };
    let sought = context.get_raw(1);
    if matches!(sought, ValueRef::Null) {
        return Ok(Value::Null);
    }
    let sought = json_of(sought);
    let found = held.iter().any(|element| equal(element, &sought));
    Ok(Value::Integer(i64::from(found)))
}

/// `array_position(x, element)`: where an array first holds a value equal to the one given,
/// counted from one, and [`NO_POSITION`] for one it does not hold at all.
fn array_position(context: &Context<'_>) -> ::rusqlite::Result<Value> {
    let Some(held) = elements(context, 0, ARRAY_POSITION)? else {
        return Ok(Value::Null);
    };
    let sought = context.get_raw(1);
    if matches!(sought, ValueRef::Null) {
        return Ok(Value::Null);
    }
    let sought = json_of(sought);
    let at = held.iter().position(|element| equal(element, &sought));
    Ok(Value::Integer(at.map_or(NO_POSITION, |at| {
        i64::try_from(at).unwrap_or(i64::MAX).saturating_add(FIRST_ELEMENT)
    })))
}

/// `array_join(x, delimiter[, null_replacement])`: the elements of an array written out one
/// after another with the delimiter between them.
///
/// "Null elements will be omitted" unless the call names a replacement for them, which is what
/// the third argument is.
///
/// The elements and the delimiter are two INDEPENDENT arguments, so the text this answers is
/// the one value here whose size is a PRODUCT of its arguments rather than a pass over one
/// document. It is therefore written incrementally and held to the engine's own cap on a single
/// value ([`max_value_bytes`]): a call that would answer a value past that cap is refused
/// before it is built, rather than allocating it and then being refused by the engine.
fn array_join(context: &Context<'_>) -> ::rusqlite::Result<Value> {
    let Some(held) = elements(context, 0, ARRAY_JOIN)? else {
        return Ok(Value::Null);
    };
    let delimiter = match context.get_raw(1) {
        ValueRef::Null => return Ok(Value::Null),
        value => rendered(&json_of(value)),
    };
    let replacement = if context.len() > 2 {
        match context.get_raw(2) {
            ValueRef::Null => None,
            value => Some(rendered(&json_of(value))),
        }
    } else {
        None
    };
    let cap = max_value_bytes();
    let mut written = String::new();
    for element in &held {
        let piece = match element {
            // A null element is omitted where the call named no replacement for one.
            Json::Null => match &replacement {
                None => continue,
                Some(replacement) => replacement.clone(),
            },
            element => rendered(element),
        };
        let separator = if written.is_empty() { 0 } else { delimiter.len() };
        if written
            .len()
            .saturating_add(separator)
            .saturating_add(piece.len())
            > cap
        {
            return Err(too_large(ARRAY_JOIN));
        }
        if separator > 0 {
            written.push_str(&delimiter);
        }
        written.push_str(&piece);
    }
    Ok(Value::Text(written))
}

/// The engine's own cap on ONE value, as a count of bytes ([`super::MAX_VALUE_BYTES`]): the
/// largest single text the engine will produce, and so the largest a reading here may answer.
fn max_value_bytes() -> usize {
    usize::try_from(super::MAX_VALUE_BYTES).unwrap_or(usize::MAX)
}

/// What a reading reports when the value it would answer is larger than that cap.
fn too_large(named: &str) -> ::rusqlite::Error {
    refused(format!(
        "{named} would answer a value larger than the {} bytes this emulator holds in one \
         value",
        max_value_bytes()
    ))
}

/// Which end of the ordering an extreme reading answers at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Extreme {
    /// `array_max`: the greatest element.
    Greatest,
    /// `array_min`: the least element.
    Least,
}

/// `array_max(x)` and `array_min(x)`: the element at one end of the array's own order.
///
/// An EMPTY array, and one holding a NULL, answer NULL: the reading is over the values the
/// array holds, and a NULL is no value to compare.
fn extreme(context: &Context<'_>, named: &str, end: Extreme) -> ::rusqlite::Result<Value> {
    let Some(held) = elements(context, 0, named)? else {
        return Ok(Value::Null);
    };
    if held.iter().any(|element| matches!(element, Json::Null)) {
        return Ok(Value::Null);
    }
    let mut answer: Option<&Json> = None;
    for element in &held {
        let takes = match answer {
            None => true,
            Some(held) => {
                let ordered = ordering(element, held).ok_or_else(|| unorderable(named))?;
                match end {
                    Extreme::Greatest => ordered == Ordering::Greater,
                    Extreme::Least => ordered == Ordering::Less,
                }
            }
        };
        if takes {
            answer = Some(element);
        }
    }
    Ok(answer.map_or(Value::Null, as_sql))
}

/// `array_distinct(x)`: the array's elements with every repeat of a value dropped, in the
/// order the array first held each one.
///
/// The values seen are kept by their own KEY ([`distinct_key`]) rather than compared against
/// one another, so the work is one pass over the elements however many the document holds.
fn array_distinct(context: &Context<'_>) -> ::rusqlite::Result<Value> {
    let Some(held) = elements(context, 0, ARRAY_DISTINCT)? else {
        return Ok(Value::Null);
    };
    let mut seen: ::std::collections::HashSet<Distinct> =
        ::std::collections::HashSet::with_capacity(held.len());
    let mut kept: Vec<Json> = Vec::with_capacity(held.len());
    for element in held {
        if seen.insert(distinct_key(&element)) {
            kept.push(element);
        }
    }
    Ok(as_document(&kept))
}

/// One element as the KEY it counts as: an element is a repeat of another exactly where the
/// two are the same value as [`equal`] reads them — so two numbers key the same way whichever
/// way each was written, and every other value keys by its own document text.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Distinct {
    /// A number, keyed by the bits of the one value it names.
    Number(u64),
    /// Every other value, keyed by the document it is written as.
    Other(String),
}

/// The key `element` counts as; see [`Distinct`].
fn distinct_key(element: &Json) -> Distinct {
    match element {
        Json::Number(number) => number.as_f64().map_or_else(
            || Distinct::Other(number.to_string()),
            |number| {
                // The two ways of writing zero name one value, so they key the same way.
                let number = if number == 0.0 { 0.0 } else { number };
                Distinct::Number(number.to_bits())
            },
        ),
        element => Distinct::Other(element.to_string()),
    }
}

/// `array_sort(x)`: the array's elements in their own ascending order, with every NULL at the
/// end — "null elements will be placed at the end of the returned array".
fn array_sort(context: &Context<'_>) -> ::rusqlite::Result<Value> {
    let Some(mut held) = elements(context, 0, ARRAY_SORT)? else {
        return Ok(Value::Null);
    };
    // The order is checked across every pair of values BEFORE the sort, so an array whose
    // elements are not orderable fails rather than being put in an order of this engine's.
    let values: Vec<&Json> = held
        .iter()
        .filter(|element| !matches!(element, Json::Null))
        .collect();
    if let Some(first) = values.first() {
        for value in &values {
            if ordering(value, first).is_none() {
                return Err(unorderable(ARRAY_SORT));
            }
        }
    }
    held.sort_by(|left, right| match (left, right) {
        (Json::Null, Json::Null) => Ordering::Equal,
        (Json::Null, _) => Ordering::Greater,
        (_, Json::Null) => Ordering::Less,
        (left, right) => ordering(left, right).unwrap_or(Ordering::Equal),
    });
    Ok(as_document(&held))
}

/// `slice(x, start, length)`: the run of `length` elements the array holds from `start`,
/// counted from one and from the END for a negative start.
fn slice(context: &Context<'_>) -> ::rusqlite::Result<Value> {
    let Some(held) = elements(context, 0, SLICE)? else {
        return Ok(Value::Null);
    };
    let whole = |index: usize| -> ::rusqlite::Result<Option<i64>> {
        match context.get_raw(index) {
            ValueRef::Null => Ok(None),
            ValueRef::Integer(number) => Ok(Some(number)),
            #[allow(clippy::cast_possible_truncation)]
            ValueRef::Real(number) => Ok(Some(number as i64)),
            ValueRef::Text(..) | ValueRef::Blob(..) => Err(refused(format!(
                "{SLICE} takes a start position and a length"
            ))),
        }
    };
    let (Some(start), Some(length)) = (whole(1)?, whole(2)?) else {
        return Ok(Value::Null);
    };
    if length < 0 {
        return Err(refused(format!("{SLICE} takes a length that is not negative")));
    }
    let count = i64::try_from(held.len()).unwrap_or(i64::MAX);
    let from_start = match start.cmp(&0) {
        Ordering::Greater => start - FIRST_ELEMENT,
        // A start further back than the array is long begins at its first element, which is
        // what Trino's own reading of a negative start past the array answers.
        Ordering::Less => (count + start).max(0),
        Ordering::Equal => {
            return Err(refused(format!(
                "{SLICE} counts an array's elements from {FIRST_ELEMENT}"
            )))
        }
    };
    let taken: Vec<Json> = usize::try_from(from_start)
        .ok()
        .map(|at| {
            held.iter()
                .skip(at)
                .take(usize::try_from(length).unwrap_or(0))
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    Ok(as_document(&taken))
}

/// Which half of a map's entries a reading answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Member {
    /// `map_keys`: the keys.
    Key,
    /// `map_values`: the values.
    Value,
}

/// `map_keys(x)` and `map_values(x)`: the keys or the values of a map, as an array.
fn map_members(context: &Context<'_>, named: &str, half: Member) -> ::rusqlite::Result<Value> {
    let Some(document) = document(context, 0)? else {
        return Ok(Value::Null);
    };
    let Json::Object(held) = document else {
        return Err(not_a_collection(named, "a map"));
    };
    let members: Vec<Json> = held
        .into_iter()
        .map(|(key, value)| match half {
            Member::Key => Json::String(key),
            Member::Value => value,
        })
        .collect();
    Ok(as_document(&members))
}

/// What a reading reports when the array it was given holds values no order is defined
/// between: "the elements of x must be orderable".
fn unorderable(named: &str) -> ::rusqlite::Error {
    refused(format!("{named} takes an array whose elements are orderable"))
}

/// A COLLECTION this reading answers, as the engine carries one: the JSON document of it, so a
/// further reading addresses the same values (see the module docs).
fn as_document(elements: &[Json]) -> Value {
    ::serde_json::to_string(elements).map_or(Value::Null, Value::Text)
}

/// One element of a document as the engine's own value, so a reading that answers one element
/// answers it in the storage class that element's own type belongs to.
fn as_sql(element: &Json) -> Value {
    match element {
        Json::Null => Value::Null,
        Json::Bool(truth) => Value::Integer(i64::from(*truth)),
        Json::Number(number) => number
            .as_i64()
            .map_or_else(|| number.as_f64().map_or(Value::Null, Value::Real), Value::Integer),
        Json::String(text) => Value::Text(text.clone()),
        // A nested collection is answered as the document it is, exactly as a column holding
        // one carries it.
        nested => ::serde_json::to_string(nested).map_or(Value::Null, Value::Text),
    }
}

/// One engine value as the document value it stands for, so a value a call was given is
/// compared against the values a document holds.
fn json_of(value: ValueRef<'_>) -> Json {
    match value {
        ValueRef::Null => Json::Null,
        ValueRef::Integer(number) => Json::Number(number.into()),
        ValueRef::Real(number) => ::serde_json::Number::from_f64(number)
            .map_or(Json::Null, Json::Number),
        ValueRef::Text(bytes) | ValueRef::Blob(bytes) => {
            Json::String(String::from_utf8_lossy(bytes).into_owned())
        }
    }
}

/// One value as the TEXT a reading that writes values out renders it as — the digits of a
/// number, the characters of a text, and the document of a nested collection.
fn rendered(value: &Json) -> String {
    match value {
        Json::String(text) => text.clone(),
        Json::Null => String::new(),
        value => value.to_string(),
    }
}

/// What Athena writes between an array's rendered elements: a comma and a space.
const ELEMENT_SEPARATOR: &str = ", ";

/// What Athena renders an element that is NULL as, inside a rendered array: the word for no
/// value, which inside a collection is written rather than left blank.
const RENDERED_NULL: &str = "null";

/// The document `text` holds RENDERED as a value of the array type: its elements between
/// brackets, separated by a comma and a space, each element rendered as a value of its own
/// type — and `None` for text that is no array document, which is reported as it stands.
///
/// This is how Athena reports a value of a collection type: a projected array is one VALUE,
/// not the document the stored object carried it in, so the result set carries that value's
/// own rendering (see [`super::ColumnType::Array`]).
pub(super) fn rendered_array(text: &str) -> Option<String> {
    let Json::Array(elements) = ::serde_json::from_str::<Json>(text).ok()? else {
        return None;
    };
    let written: Vec<String> = elements.iter().map(rendered_element).collect();
    Some(format!("[{}]", written.join(ELEMENT_SEPARATOR)))
}

/// One element of a rendered array, as a value of its own type: a text without its quoting, a
/// number as its digits, a truth value as its own word, a nested array between brackets of its
/// own, and anything else as the document it is.
fn rendered_element(element: &Json) -> String {
    match element {
        Json::Null => RENDERED_NULL.to_string(),
        Json::String(text) => text.clone(),
        Json::Array(elements) => {
            let written: Vec<String> = elements.iter().map(rendered_element).collect();
            format!("[{}]", written.join(ELEMENT_SEPARATOR))
        }
        value => value.to_string(),
    }
}

/// The MEMBER NAME a map key addresses: a map's document holds each entry under its key's own
/// text, so a key of any type addresses the member that text names.
fn member_name(key: &Json) -> String {
    rendered(key)
}

/// Whether two document values are the SAME value: two numbers by their numeric value,
/// whichever way each was written, and every other pair by its own equality.
fn equal(left: &Json, right: &Json) -> bool {
    match (left, right) {
        (Json::Number(left), Json::Number(right)) => match (left.as_f64(), right.as_f64()) {
            (Some(left), Some(right)) => left == right,
            _ => left == right,
        },
        (left, right) => left == right,
    }
}

/// How two document values order, or `None` for a pair no order is defined between.
fn ordering(left: &Json, right: &Json) -> Option<Ordering> {
    match (left, right) {
        (Json::Number(left), Json::Number(right)) => left.as_f64()?.partial_cmp(&right.as_f64()?),
        (Json::String(left), Json::String(right)) => Some(left.cmp(right)),
        (Json::Bool(left), Json::Bool(right)) => Some(left.cmp(right)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A connection carrying every reading of this module, as one a query runs on does.
    fn engine() -> ::rusqlite::Connection {
        let connection = ::rusqlite::Connection::open_in_memory().expect("an engine");
        register_trino_collections(&connection).expect("the collection readings");
        connection
    }

    /// The one value `sql` projects, rendered as the text a result set would carry.
    fn projected(connection: &::rusqlite::Connection, sql: &str) -> Option<String> {
        let answered = connection
            .query_row(sql, [], |row| row.get::<_, Value>(0))
            .unwrap_or_else(|error| panic!("case {sql:?}: the engine refused it: {error}"));
        match answered {
            Value::Null => None,
            Value::Integer(number) => Some(number.to_string()),
            Value::Real(number) => Some(format!("{number:?}")),
            Value::Text(text) => Some(text),
            Value::Blob(bytes) => Some(String::from_utf8_lossy(&bytes).into_owned()),
        }
    }

    /// RULE: each collection reading answers over the document its argument carries, so the
    /// value is the one the collection holds — whatever kind of collection it is and whatever
    /// the call asks of it.
    ///
    /// The rows span what the rule generalises over: the kind of collection (array, map), the
    /// element type (text, number, boolean, a nested collection), the size (empty, one
    /// element, several), the position asked for (the first, a later one, one counted from the
    /// end, one outside the array) and the key asked for (one the map holds, one it does not).
    #[test]
    fn a_collection_reading_answers_over_the_document_its_argument_carries() {
        let connection = engine();
        // (case, the statement, the value it must answer)
        let cases: Vec<(&str, &str, Option<&str>)> = vec![
            (
                "the size of an array of several elements",
                "SELECT cardinality('[\"a\",\"b\",\"c\"]')",
                Some("3"),
            ),
            (
                "the size of an array of one element",
                "SELECT cardinality('[\"solo\"]')",
                Some("1"),
            ),
            ("the size of an empty array", "SELECT cardinality('[]')", Some("0")),
            (
                "the size of a map",
                "SELECT cardinality('{\"a\":1,\"b\":2}')",
                Some("2"),
            ),
            ("the size of a NULL collection", "SELECT cardinality(NULL)", None),
            (
                "an array's first element",
                "SELECT element_at('[\"a\",\"b\"]', 1)",
                Some("a"),
            ),
            (
                "an array's last element, counted from the end",
                "SELECT element_at('[\"a\",\"b\"]', -1)",
                Some("b"),
            ),
            (
                "a position outside the array",
                "SELECT element_at('[\"a\",\"b\"]', 7)",
                None,
            ),
            (
                "a map's value by key",
                "SELECT element_at('{\"a\":1,\"b\":2}', 'b')",
                Some("2"),
            ),
            (
                "a key the map does not hold",
                "SELECT element_at('{\"a\":1}', 'z')",
                None,
            ),
            (
                "a map keyed by numbers, addressed by one of them",
                "SELECT element_at('{\"1\":\"one\",\"2\":\"two\"}', 2)",
                Some("two"),
            ),
            (
                "an element the array holds",
                "SELECT contains('[1,2,3]', 2)",
                Some("1"),
            ),
            (
                "an element it does not hold",
                "SELECT contains('[1,2,3]', 9)",
                Some("0"),
            ),
            (
                "where the array first holds an element",
                "SELECT array_position('[\"a\",\"b\",\"a\"]', 'a')",
                Some("1"),
            ),
            (
                "an element the array does not hold at all",
                "SELECT array_position('[\"a\"]', 'z')",
                Some("0"),
            ),
            (
                "the elements written out with a delimiter",
                "SELECT array_join('[\"a\",\"b\"]', '-')",
                Some("a-b"),
            ),
            (
                "a null element replaced while writing them out",
                "SELECT array_join('[\"a\",null,\"b\"]', '-', 'x')",
                Some("a-x-b"),
            ),
            (
                "a null element omitted while writing them out",
                "SELECT array_join('[\"a\",null,\"b\"]', '-')",
                Some("a-b"),
            ),
            ("the greatest of numbers", "SELECT array_max('[3,10,7]')", Some("10")),
            ("the least of numbers", "SELECT array_min('[3,10,7]')", Some("3")),
            (
                "the greatest of texts",
                "SELECT array_max('[\"alpha\",\"beta\"]')",
                Some("beta"),
            ),
            ("the greatest of an empty array", "SELECT array_max('[]')", None),
            (
                "the greatest of an array holding a null",
                "SELECT array_max('[1,null]')",
                None,
            ),
            (
                "the repeats dropped",
                "SELECT array_distinct('[1,2,1,3,2]')",
                Some("[1,2,3]"),
            ),
            (
                "the elements in their own order, nulls last",
                "SELECT array_sort('[3,1,null,2]')",
                Some("[1,2,3,null]"),
            ),
            (
                "a run of elements from a position",
                "SELECT slice('[1,2,3,4]', 2, 2)",
                Some("[2,3]"),
            ),
            (
                "a run counted from the end",
                "SELECT slice('[1,2,3,4]', -2, 5)",
                Some("[3,4]"),
            ),
            (
                "the keys of a map",
                "SELECT map_keys('{\"a\":1,\"b\":2}')",
                Some("[\"a\",\"b\"]"),
            ),
            (
                "the values of a map",
                "SELECT map_values('{\"a\":1,\"b\":2}')",
                Some("[1,2]"),
            ),
            (
                "the size of an array of nested collections",
                "SELECT cardinality('[[1,2],[3]]')",
                Some("2"),
            ),
            (
                "a nested collection answered as the document it is",
                "SELECT element_at('[[1,2],[3]]', 2)",
                Some("[3]"),
            ),
        ];

        for (case, sql, expected) in &cases {
            let actual = projected(&connection, sql);
            assert_eq!(
                actual.as_deref(),
                *expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }

    /// RULE: an argument that is no collection of the kind the reading addresses fails the
    /// statement rather than being read as one.
    #[test]
    fn a_reading_over_something_that_is_no_collection_fails_the_statement() {
        let connection = engine();
        // (case, the statement)
        let cases: Vec<(&str, &str)> = vec![
            ("the size of a text", "SELECT cardinality('not a collection')"),
            ("the size of a number", "SELECT cardinality(7)"),
            ("the keys of an array", "SELECT map_keys('[1,2]')"),
            ("a position read out of a map's own text", "SELECT element_at('text', 1)"),
            (
                "the greatest of elements no order is defined between",
                "SELECT array_max('[1,\"a\"]')",
            ),
        ];

        for (case, sql) in &cases {
            let answered = connection.query_row(sql, [], |row| row.get::<_, Value>(0));
            assert!(
                answered.is_err(),
                "case {case:?}: {sql} must fail, got {answered:?}"
            );
        }
    }

    /// RULE: a value of the array type is RENDERED as its elements between brackets, separated
    /// by a comma and a space, each element written as a value of its own type; text that is
    /// no array document renders as nothing of its own.
    ///
    /// The rows span what the rule generalises over: the element type (character data, whole
    /// numbers, approximate numbers, truth values, a null, a nested array), the number of
    /// elements (none, one, several) and the documents that are no array at all.
    #[test]
    fn an_array_value_renders_as_its_elements_between_brackets() {
        // (case, the document, the rendering)
        let cases: Vec<(&str, &str, Option<&str>)> = vec![
            (
                "character elements",
                "[\"red\",\"green\",\"blue\"]",
                Some("[red, green, blue]"),
            ),
            ("one element", "[\"solo\"]", Some("[solo]")),
            ("no elements at all", "[]", Some("[]")),
            ("whole numbers", "[1,2,3]", Some("[1, 2, 3]")),
            ("a negative number", "[-3]", Some("[-3]")),
            ("approximate numbers", "[1.5,2.25]", Some("[1.5, 2.25]")),
            ("truth values", "[true,false]", Some("[true, false]")),
            ("a null element", "[\"a\",null]", Some("[a, null]")),
            (
                "elements that are arrays themselves",
                "[[1,2],[3]]",
                Some("[[1, 2], [3]]"),
            ),
            (
                "an element carrying the characters the rendering is written with",
                "[\"a, b\"]",
                Some("[a, b]"),
            ),
            ("a document that is a map", "{\"a\":1}", None),
            ("text that is no document at all", "red, green", None),
        ];

        for (case, document, expected) in &cases {
            let actual = rendered_array(document);
            assert_eq!(
                actual.as_deref(),
                *expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }

    /// RULE: the one reading whose answer is a PRODUCT of two arguments — the elements and the
    /// delimiter written between them — answers only up to the engine's own cap on a single
    /// value, and refuses a call that would pass it rather than building it.
    ///
    /// The rows span both sides of that cap, varying which argument carries the size: many
    /// short elements with a long delimiter, and few elements with a delimiter of its own
    /// length.
    #[test]
    fn writing_an_array_out_answers_no_value_past_the_engines_cap() {
        let connection = engine();
        let cap = max_value_bytes();
        // (case, the element count, the delimiter's length, whether it must be answered)
        let cases: Vec<(&str, usize, usize, bool)> = vec![
            ("a short delimiter between short elements", 16, 1, true),
            ("a delimiter whose repeats just fit", 8, cap / 16, true),
            ("many short elements and a long delimiter", 2_048, cap / 8, false),
            ("two elements and a delimiter past the cap", 2, cap + 1, false),
        ];

        for (case, elements, delimiter, answered) in &cases {
            let document = format!("[{}]", vec!["\"x\""; *elements].join(","));
            let separator = "-".repeat(*delimiter);
            let reading = connection.query_row(
                "SELECT array_join(?1, ?2)",
                ::rusqlite::params![document, separator],
                |row| row.get::<_, Value>(0),
            );
            assert_eq!(
                reading.is_ok(),
                *answered,
                "case {case:?}: expected it answered: {answered}, got {:?}",
                reading.map(|_| "a value")
            );
        }
    }
}
