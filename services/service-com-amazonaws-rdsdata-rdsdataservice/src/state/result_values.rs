// SPDX-License-Identifier: CC0-1.0

//! The VALUE a result set carries, in the form the request asked for.
//!
//! One rule, read twice: a value is returned in the member of the `Field` union its COLUMN's
//! type names ([`field_for`]), and the `formatRecordsAs=JSON` form of the same result set
//! carries that same value in the JSON form of that same member ([`json_for`]) — so a client
//! reading either form sees one value of one type. Everything else here is what those two
//! readings need: the exact numbers, the booleans, the arrays, the documents and the dates and
//! times, each rendered as the database displays it.

use super::*;

/// The `Field` member a stored value is returned in.
///
/// The rule: NULL is `isNull`, and otherwise the COLUMN's PostgreSQL type
/// decides — a boolean is `booleanValue`, an exact number follows
/// `decimalReturnType` (the model documents `STRING` as its default, and
/// `DOUBLE_OR_LONG` as "a Long value if its scale is 0, or a Double value
/// otherwise"), an integer follows `longReturnType` (`LONG` by default, `STRING`
/// on request) and a float is `doubleValue`. For a type whose values the engine
/// stores as they come (text, binary, a date or a time, a type the catalog does
/// not name) the storage class the engine holds the value in decides: real to
/// `doubleValue`, text to `stringValue`, binary to `blobValue`.
pub fn field_for(
    value: &SqlValue,
    column: &ColumnInfo,
    returns: ReturnTypes,
) -> Result<Field, SqlError> {
    // A floating value that is not a number is no value of any of the union's members:
    // `isNull` would tell the caller the value is missing and a number member cannot carry
    // it, so the result is the one this call cannot return, in the modelled refusal's own
    // words. The JSON form of the same result set is what rescues it ([`json_for`]).
    if non_finite_in(value, column).is_some() {
        return Err(SqlError::UnsupportedResult(
            postgres::NON_FINITE_FLOAT.to_string(),
        ));
    }
    Ok(match value {
        SqlValue::Null => Field::isNull(true),
        SqlValue::Integer(number) => {
            if column.is_boolean() {
                Field::booleanValue(*number != 0)
            } else if column.is_decimal() {
                if returns.decimal_as_number {
                    // The same rule the Real arm below follows, because it is the
                    // COLUMN's declared scale that decides, not how the engine
                    // happens to hold the value: "a Long value if its scale is 0,
                    // or a Double value otherwise".
                    if column.pg.scale == 0 {
                        Field::longValue(*number)
                    } else {
                        Field::doubleValue(*number as f64)
                    }
                } else {
                    Field::stringValue(exact_integer_text(*number, column))
                }
            } else if column.pg.class == TypeClass::Float {
                // A float column holding a whole number is still a float.
                Field::doubleValue(*number as f64)
            } else if returns.long_as_string {
                Field::stringValue(number.to_string())
            } else {
                Field::longValue(*number)
            }
        }
        SqlValue::Real(number) => {
            if column.is_decimal() {
                if returns.decimal_as_number {
                    // "a Long value if its scale is 0, or a Double value otherwise",
                    // and a value no integer can hold stays a double.
                    match (
                        exact_scale_is_zero(*number, column),
                        in_integer_range(*number),
                    ) {
                        (true, true) => Field::longValue(*number as i64),
                        _ => Field::doubleValue(*number),
                    }
                } else {
                    Field::stringValue(exact_text(*number, column))
                }
            } else {
                Field::doubleValue(*number)
            }
        }
        SqlValue::Text(text) if column.pg.class == TypeClass::Array => {
            Field::arrayValue(array_value(text, &column.pg)?)
        }
        // A BOOLEAN column's value is carried in the `booleanValue` member whichever class the
        // engine holds it in: a truth value written as TEXT is held as that text, and it is the
        // same truth value the integer arm above reads off the 0/1 the engine stores.
        SqlValue::Text(text) if column.is_boolean() => match boolean_of_text(text) {
            Some(truth) => Field::booleanValue(truth),
            None => Field::stringValue(text.clone()),
        },
        // A document column holds the DOCUMENT a value names, so what comes back is
        // that document written out and not the text that named it.
        SqlValue::Text(text) if column.pg.document => Field::stringValue(document_text(text)),
        // And a date-and-time column holds an INSTANT, so what comes back is that
        // instant in the form the database displays it.
        SqlValue::Text(text) if column.pg.class == TypeClass::Temporal => {
            Field::stringValue(temporal_text(text, &column.pg))
        }
        SqlValue::Text(text) => Field::stringValue(text.clone()),
        // An exact number the engine holds as the DIGITS it has ([`exact_digits`]), which is
        // the number it is and not a binary value: it follows the request's own return types
        // exactly as the integer and real arms above do.
        SqlValue::Blob(bytes) => match exact_digits(bytes).filter(|_| holds_an_exact_number(column))
        {
            Some(digits) => match exact_number(digits, column, returns)? {
                ExactNumber::Text(text) => Field::stringValue(text.to_string()),
                ExactNumber::Long(whole) => Field::longValue(whole),
                ExactNumber::Double(number) => Field::doubleValue(number),
            },
            None => Field::blobValue(bytes.clone()),
        },
    })
}

/// Whether `column` holds an EXACT number, which is the column an exact value's digits are read
/// for: a fixed-point column, and an integer one — including the unsigned integer types of the
/// MySQL family, whose published maximum is wider than the `longValue` member that carries them
/// ([`postgres::is_unsigned_integer`]).
pub(super) fn holds_an_exact_number(column: &ColumnInfo) -> bool {
    column.is_decimal()
        || column.pg.class == TypeClass::Integer
        || postgres::is_unsigned_integer(&column.pg.name)
}

/// Which member of the `Field` union an exact number's digits are carried in.
pub(super) enum ExactNumber<'a> {
    /// The digits themselves, as text.
    Text(&'a str),
    /// A 64-bit integer.
    Long(i64),
    /// A double.
    Double(f64),
}

/// The member an exact number whose DIGITS are `digits` is carried in, for the column that
/// holds it and the return types the request asked for — ONE reading of that rule, for both
/// forms of a result set ([`field_for`], [`json_for`]).
///
/// A fixed-point column follows `decimalReturnType`: the model documents `STRING` as its
/// default, and `DOUBLE_OR_LONG` as "a Long value if its scale is 0, or a Double value
/// otherwise". An INTEGER column is carried as a `longValue` — as a string where
/// `longReturnType` asks for one — and a whole number outside that member's range is a result
/// this API cannot read, which is what it says ([`postgres::outside_long_range`]).
pub(super) fn exact_number<'a>(
    digits: &'a str,
    column: &ColumnInfo,
    returns: ReturnTypes,
) -> Result<ExactNumber<'a>, SqlError> {
    if column.is_decimal() {
        if !returns.decimal_as_number {
            return Ok(ExactNumber::Text(digits));
        }
        return Ok(match (column.pg.scale == 0, digits.parse::<i64>()) {
            (true, Ok(whole)) => ExactNumber::Long(whole),
            _ => ExactNumber::Double(digits.parse::<f64>().unwrap_or_default()),
        });
    }
    match digits.parse::<i64>() {
        Ok(_) if returns.long_as_string => Ok(ExactNumber::Text(digits)),
        Ok(whole) => Ok(ExactNumber::Long(whole)),
        Err(_) => Err(SqlError::Engine(postgres::outside_long_range(digits))),
    }
}

/// The DECIMAL TEXT of an exact number the engine holds as a BYTE STRING, or `None` for a byte
/// string that is no number — which is the binary value it is.
///
/// A value of an exact numeric column that no storage class of the engine carries exactly — a
/// decimal past a double's mantissa, a 64-bit unsigned integer — is held in the cluster's
/// storage as the ASCII of its own decimal text, at the scale its column declares, because that
/// is the one class the engine's affinity rules never convert. The surface that WRITES such a
/// value keeps that convention (`service-com-amazonaws-rds-amazonrdsv19`'s engine endpoints,
/// which open their connections onto the same backing as this service does), so this is where
/// this service reads it: a row written through one door of a DB cluster is a row the other
/// door reports the same number for.
pub(super) fn exact_digits(bytes: &[u8]) -> Option<&str> {
    let text = ::std::str::from_utf8(bytes).ok()?.trim();
    let digits = text.strip_prefix('-').unwrap_or(text);
    let well_formed = digits.chars().any(|digit| digit.is_ascii_digit())
        && digits
            .chars()
            .all(|digit| digit.is_ascii_digit() || digit == '.')
        && digits.chars().filter(|digit| *digit == '.').count() <= 1;
    well_formed.then_some(text)
}

/// One array value, as the `ArrayValue` union carries it: the elements of the
/// array the engine holds as text, each in the member the array's ELEMENT type
/// names.
///
/// The text is read in either of the two forms an array value reaches the engine
/// in: the JSON document this data plane builds for an array constructor, and
/// PostgreSQL's own braced literal, which a caller can store as text.
///
/// `Err` for a result the union cannot carry: an array of arrays (the
/// multidimensional array the model names), a value that is not an array at all,
/// and an element the modelled list has no room for — `booleanValues`,
/// `longValues`, `doubleValues` and `stringValues` are generated here as
/// `Vec<bool>`, `Vec<i64>`, `Vec<f64>` and `Vec<String>` (see
/// `ops/types/shared_types.rs`), which hold a value per element and nothing
/// else, so an array carrying a NULL among its elements is refused rather than
/// returned with that element silently dropped.
pub(super) fn array_value(text: &str, pg: &PgType) -> Result<ArrayValue, SqlError> {
    let unsupported = || unsupported_type(pg);
    let elements = read_array(text).ok_or_else(unsupported)?;
    if holds_an_array(&elements) {
        return Err(multidimensional_array());
    }
    let element = pg.element().ok_or_else(unsupported)?;
    Ok(match element.class {
        TypeClass::Boolean => ArrayValue::booleanValues(
            elements
                .iter()
                .map(boolean_element)
                .collect::<Option<Vec<bool>>>()
                .ok_or_else(unsupported)?,
        ),
        TypeClass::Integer => ArrayValue::longValues(
            elements
                .iter()
                .map(integer_element)
                .collect::<Option<Vec<i64>>>()
                .ok_or_else(unsupported)?,
        ),
        TypeClass::Float => {
            let numbers = elements
                .iter()
                .map(float_element)
                .collect::<Option<Vec<f64>>>()
                .ok_or_else(unsupported)?;
            // An element that is not a number is no value of `doubleValues` either, so
            // it earns the same refusal a scalar one does.
            if numbers.iter().any(|number| !number.is_finite()) {
                return Err(SqlError::UnsupportedResult(
                    postgres::NON_FINITE_FLOAT.to_string(),
                ));
            }
            ArrayValue::doubleValues(numbers)
        }
        TypeClass::Decimal | TypeClass::Text | TypeClass::Temporal => ArrayValue::stringValues(
            elements
                .iter()
                .map(text_element)
                .collect::<Option<Vec<String>>>()
                .ok_or_else(unsupported)?,
        ),
        // Binary has no array member of its own, and an array of arrays was
        // refused above.
        TypeClass::Binary | TypeClass::Array | TypeClass::Other => return Err(unsupported()),
    })
}

/// The elements of an array value the engine holds as text: the JSON document
/// this data plane builds for an array constructor, or PostgreSQL's braced array
/// literal. `None` when the text is neither.
pub(super) fn read_array(text: &str) -> Option<Vec<serde_json::Value>> {
    let text = text.trim();
    if text.starts_with('[') {
        return match serde_json::from_str(text) {
            Ok(serde_json::Value::Array(elements)) => Some(elements),
            _ => None,
        };
    }
    read_braced_array(&mut text.chars().peekable(), 0)
}

/// PostgreSQL's braced array literal (`{1,2}`, `{"a","b"}`, `{NULL}`,
/// `{{1,2},{3,4}}`), as the elements it holds: a quoted or bare element is its
/// text, `NULL` is a null, and a brace opens a nested array, which the caller
/// refuses as multidimensional.
///
/// Bounded by [`MAX_ARRAY_DEPTH`], so a literal cannot nest without limit.
pub(super) fn read_braced_array(
    characters: &mut std::iter::Peekable<std::str::Chars<'_>>,
    depth: usize,
) -> Option<Vec<serde_json::Value>> {
    if depth > MAX_ARRAY_DEPTH || characters.next() != Some('{') {
        return None;
    }
    let mut elements = Vec::new();
    loop {
        // Whatever comes next: the end of the array, a separator, a nested
        // array, a quoted element or a bare one.
        while characters.peek().is_some_and(|c| c.is_whitespace()) {
            characters.next();
        }
        match characters.peek() {
            None => return None,
            Some('}') => {
                characters.next();
                return Some(elements);
            }
            Some(',') => {
                characters.next();
            }
            Some('{') => elements.push(serde_json::Value::Array(read_braced_array(
                characters,
                depth + 1,
            )?)),
            Some('"') => {
                characters.next();
                let mut quoted = String::new();
                loop {
                    match characters.next()? {
                        '\\' => quoted.push(characters.next()?),
                        '"' => break,
                        character => quoted.push(character),
                    }
                }
                elements.push(serde_json::Value::String(quoted));
            }
            Some(_) => {
                let mut bare = String::new();
                while characters
                    .peek()
                    .is_some_and(|c| *c != ',' && *c != '}' && *c != '{')
                {
                    bare.push(characters.next()?);
                }
                let bare = bare.trim();
                elements.push(if bare.eq_ignore_ascii_case("NULL") {
                    serde_json::Value::Null
                } else {
                    serde_json::Value::String(bare.to_string())
                });
            }
        }
    }
}

/// How deeply an array literal may nest. An array of arrays is already a result
/// this service cannot return, so this only has to be deep enough to SEE that
/// nesting.
pub(super) const MAX_ARRAY_DEPTH: usize = 2;

/// One element of an array as a boolean: the engine's own `true`/`false`, or the
/// text PostgreSQL writes a boolean as.
pub(super) fn boolean_element(element: &serde_json::Value) -> Option<bool> {
    match element {
        serde_json::Value::Bool(value) => Some(*value),
        serde_json::Value::Number(number) => Some(number.as_f64().is_some_and(|n| n != 0.0)),
        serde_json::Value::String(text) => boolean_of_text(text),
        _ => None,
    }
}

/// The truth value a piece of TEXT carries, or `None` for text that is no boolean.
///
/// The spellings are the ones PostgreSQL's "Boolean Type" documents for a boolean's input and
/// output (`t`/`f`, `true`/`false`, `yes`/`no`, `on`/`off`, `1`/`0`), read case-insensitively
/// as that type's input is. ONE reading of them, for a value of a boolean COLUMN and for an
/// element of a boolean array alike.
pub(super) fn boolean_of_text(text: &str) -> Option<bool> {
    match text.trim().to_ascii_lowercase().as_str() {
        "t" | "true" | "yes" | "on" | "1" => Some(true),
        "f" | "false" | "no" | "off" | "0" => Some(false),
        _ => None,
    }
}

/// One element of an array as an integer.
pub(super) fn integer_element(element: &serde_json::Value) -> Option<i64> {
    match element {
        serde_json::Value::Number(number) => number.as_i64(),
        serde_json::Value::String(text) => text.trim().parse().ok(),
        _ => None,
    }
}

/// One element of an array as a floating-point number.
pub(super) fn float_element(element: &serde_json::Value) -> Option<f64> {
    match element {
        serde_json::Value::Number(number) => number.as_f64(),
        serde_json::Value::String(text) => text.trim().parse().ok(),
        _ => None,
    }
}

/// One element of an array as text.
pub(super) fn text_element(element: &serde_json::Value) -> Option<String> {
    match element {
        serde_json::Value::String(text) => Some(text.clone()),
        serde_json::Value::Number(number) => Some(number.to_string()),
        serde_json::Value::Bool(value) => Some(value.to_string()),
        _ => None,
    }
}

/// A fixed-point value as text, at the column's declared scale — clamped to
/// [`MAX_DECIMAL_SCALE`], so a declared scale cannot size an allocation.
pub(super) fn decimal_text(number: f64, scale: i32) -> String {
    let places = decimal_places(scale);
    format!("{number:.places$}")
}

/// An exact number the engine holds as an INTEGER, as the text an exact number is
/// reported as.
///
/// Built from the integer itself, never through a float, so a value beyond a float's
/// 53 significant bits keeps every digit. A type that declared no scale carries each
/// value's own, so the value keeps the digits it has instead of being padded to a
/// scale nobody declared.
pub(super) fn exact_integer_text(number: i64, column: &ColumnInfo) -> String {
    match column.pg.declared_scale {
        Some(scale) => decimal_text_of_integer(number, scale),
        None => number.to_string(),
    }
}

/// An exact number the engine holds as a REAL, as that same text: at the scale the
/// column's declaration gave, and otherwise with the digits the value has.
pub(super) fn exact_text(number: f64, column: &ColumnInfo) -> String {
    match column.pg.declared_scale {
        Some(scale) => decimal_text(number, scale),
        None => number.to_string(),
    }
}

/// An integer held in a fixed-point column as text, at the column's declared
/// scale. The integer is exact, so its digits are kept and the scale only decides
/// how many zeros follow the point.
pub(super) fn decimal_text_of_integer(number: i64, scale: i32) -> String {
    let places = decimal_places(scale);
    if places == 0 {
        return number.to_string();
    }
    format!("{number}.{}", "0".repeat(places))
}

/// How many fractional digits a declared scale asks for, bounded.
pub(super) fn decimal_places(scale: i32) -> usize {
    usize::try_from(scale.clamp(0, MAX_DECIMAL_SCALE)).unwrap_or(0)
}

/// Whether a float is a value an `i64` can hold exactly enough to report as one.
pub(super) fn in_integer_range(number: f64) -> bool {
    number.is_finite() && number >= -(2_f64.powi(63)) && number < 2_f64.powi(63)
}

/// Whether the SCALE of an exact number this result cell holds is ZERO — the question
/// `decimalReturnType=DOUBLE_OR_LONG` decides the member by ("a Long value if its scale is
/// 0, or a Double value otherwise").
///
/// A column whose DECLARATION gave a scale carries that scale whatever value it holds; a
/// `numeric` with no declared scale carries each VALUE's own scale, so the value is what
/// says whether it has fractional digits — the same reading [`exact_text`] renders such a
/// value with.
pub(super) fn exact_scale_is_zero(number: f64, column: &ColumnInfo) -> bool {
    match column.pg.declared_scale {
        Some(scale) => scale == 0,
        None => number.fract() == 0.0,
    }
}

/// The non-finite floating value this result cell holds, as the DATABASE DISPLAYS it, and
/// `None` for every other value.
///
/// A floating value that is not a number reaches this data plane in either of two forms,
/// because the engine has a form for only one of them: an infinity is a real the engine
/// holds, while a `NaN` is held as the text the database displays it as (see
/// [`float_input`]) — a column declared with a floating type is the one place such text can
/// be. The two are one value as far as a caller is concerned, so one answer settles both:
/// `records` cannot carry it ([`field_for`]) and the JSON form renders it as that text
/// ([`json_for`]).
pub(super) fn non_finite_in(value: &SqlValue, column: &ColumnInfo) -> Option<&'static str> {
    match value {
        SqlValue::Real(number) => postgres::non_finite_display(*number),
        SqlValue::Text(text) if column.pg.class == TypeClass::Float => {
            postgres::non_finite_float(text)
        }
        _ => None,
    }
}

/// What the modelled `UnsupportedResultException` says about a result carrying a
/// value of a type it has no form for — the model's own wording for the
/// condition: "It contained an unsupported data type".
pub(super) fn unsupported_type(pg: &PgType) -> SqlError {
    SqlError::UnsupportedResult(format!(
        "The result contains the unsupported data type {}.",
        pg.name.to_ascii_uppercase()
    ))
}

/// The same exception for the OTHER result the model names: "It contained a
/// multidimensional array". Worded once, in the type catalog, so a nested array
/// is refused in the same words whichever form the result set was asked for.
pub(super) fn multidimensional_array() -> SqlError {
    SqlError::UnsupportedResult(postgres::MULTIDIMENSIONAL_ARRAY.to_string())
}

/// Whether an array value holds an array among its elements, which is the
/// multidimensional array the model names.
pub(super) fn holds_an_array(elements: &[serde_json::Value]) -> bool {
    elements
        .iter()
        .any(|element| matches!(element, serde_json::Value::Array(_)))
}

/// One value inside a `formatRecordsAs=JSON` result set.
///
/// The rule: a value is rendered in the JSON form of the `Field` member its
/// COLUMN's type names, so a client reading the JSON string sees the same value,
/// of the same JSON type, as it would in `records` — `resultSetOptions` included, because
/// those options are about how a NUMBER is represented and not about which result member
/// carries it: a `LONG` asked for as a string is a JSON string here too, and an exact
/// number asked for as a number is a JSON number. The `Field` union models
/// `booleanValue` as a boolean and `blobValue` as a blob — which this protocol
/// carries base64-encoded — so a boolean column is one of the JSON literals
/// `true`/`false` and a binary column is its base64 text; an EXACT number is a JSON
/// string under the default `decimalReturnType`, as `records` reports it, because neither
/// form turns an exact number into a float; an inexact one is a JSON number, text and a
/// date or time are JSON strings, a NULL is `null`, and an array column is a JSON array
/// whose elements take the form their ELEMENT type names (see [`json_element`]).
pub(super) fn json_for(
    value: &SqlValue,
    column: &ColumnInfo,
    returns: ReturnTypes,
) -> Result<serde_json::Value, SqlError> {
    // JSON has no NUMBER form for a value that is not a number, and the database renders
    // such a value in JSON as the STRING it displays it as — which is why asking for the
    // JSON form of a result set `records` cannot carry answers it instead of refusing it.
    if let Some(displayed) = non_finite_in(value, column) {
        return Ok(serde_json::Value::String(displayed.to_string()));
    }
    Ok(match value {
        SqlValue::Null => serde_json::Value::Null,
        SqlValue::Integer(number) => {
            if column.is_boolean() {
                serde_json::Value::Bool(*number != 0)
            } else if column.is_decimal() {
                // "a Long value if its scale is 0, or a Double value otherwise", for a
                // caller that asked for an exact number as a number; the text of its own
                // digits otherwise, which is the documented default.
                if returns.decimal_as_number {
                    if column.pg.scale == 0 {
                        serde_json::Value::from(*number)
                    } else {
                        serde_json::Value::from(*number as f64)
                    }
                } else {
                    serde_json::Value::String(exact_integer_text(*number, column))
                }
            } else if returns.long_as_string {
                serde_json::Value::String(number.to_string())
            } else {
                serde_json::Value::from(*number)
            }
        }
        // An exact number keeps its digits and its scale, which is what the text form
        // is for.
        SqlValue::Real(number) if column.is_decimal() => {
            if returns.decimal_as_number {
                match (
                    exact_scale_is_zero(*number, column),
                    in_integer_range(*number),
                ) {
                    (true, true) => serde_json::Value::from(*number as i64),
                    _ => serde_json::Value::from(*number),
                }
            } else {
                serde_json::Value::String(exact_text(*number, column))
            }
        }
        SqlValue::Real(number) => serde_json::Number::from_f64(*number)
            .map(serde_json::Value::Number)
            .ok_or_else(|| {
                SqlError::UnsupportedResult(postgres::NON_FINITE_FLOAT.to_string())
            })?,
        // A truth value the engine holds as TEXT is a boolean here too, for the reason
        // [`field_for`] gives.
        SqlValue::Text(text) if column.is_boolean() && boolean_of_text(text).is_some() => {
            serde_json::Value::Bool(boolean_of_text(text).unwrap_or_default())
        }
        // An array column's value is the list of its elements, not the text the
        // engine holds that list as.
        SqlValue::Text(text) if column.pg.class == TypeClass::Array => {
            let elements = read_array(text).ok_or_else(|| unsupported_type(&column.pg))?;
            if holds_an_array(&elements) {
                return Err(multidimensional_array());
            }
            let element_type = column.pg.element().ok_or_else(|| unsupported_type(&column.pg))?;
            serde_json::Value::Array(
                elements
                    .iter()
                    .map(|element| json_element(element, element_type))
                    .collect::<Option<Vec<serde_json::Value>>>()
                    .ok_or_else(|| unsupported_type(&column.pg))?,
            )
        }
        SqlValue::Text(text) if column.pg.document => {
            serde_json::Value::String(document_text(text))
        }
        SqlValue::Text(text) if column.pg.class == TypeClass::Temporal => {
            serde_json::Value::String(temporal_text(text, &column.pg))
        }
        SqlValue::Text(text) => serde_json::Value::String(text.clone()),
        // An exact number the engine holds as the DIGITS it has is a number here too, in the
        // same form `records` carries it ([`exact_number`]).
        SqlValue::Blob(bytes)
            if exact_digits(bytes).is_some() && holds_an_exact_number(column) =>
        {
            match exact_number(exact_digits(bytes).unwrap_or_default(), column, returns)? {
                ExactNumber::Text(text) => serde_json::Value::String(text.to_string()),
                ExactNumber::Long(whole) => serde_json::Value::from(whole),
                ExactNumber::Double(number) => serde_json::Value::from(number),
            }
        }
        // A blob is what the `Field` union's `blobValue` carries, and this
        // protocol carries a blob as its base64 text — so that is the text a
        // binary column is rendered as here too, and a client that base64-decodes
        // it gets the bytes that are stored. Coded by the same standard-alphabet
        // codec the protocol itself uses, so the two cannot disagree.
        SqlValue::Blob(bytes) => {
            serde_json::Value::String(::aws_smithy_types::base64::encode(bytes))
        }
    })
}

/// One element of an array column inside a `formatRecordsAs=JSON` result set: the
/// JSON form the array's ELEMENT type names, read off the element the engine
/// holds — the same element-type mapping [`array_value`] uses to choose the
/// `ArrayValue` list an element comes back in, with the one difference JSON
/// itself makes: a NULL element has a JSON form where the union's lists have no room
/// for one.
///
/// `None` for an element whose type has no form of its own: an array of arrays,
/// or an array of a type the `Field` union cannot carry.
pub(super) fn json_element(element: &serde_json::Value, element_type: &PgType) -> Option<serde_json::Value> {
    // JSON has a form for a missing value, so an array's NULL element is reported
    // as that form whatever the element type is. It is the `ArrayValue` union's
    // lists that have no room for one.
    if element.is_null() {
        return Some(serde_json::Value::Null);
    }
    match element_type.class {
        TypeClass::Boolean => boolean_element(element).map(serde_json::Value::Bool),
        TypeClass::Integer => integer_element(element).map(serde_json::Value::from),
        // An inexact number is a JSON number, as a scalar one is above; one that is not a
        // number at all is the string the database displays it as, for the reason
        // [`json_for`] gives.
        TypeClass::Float => {
            let number = float_element(element)?;
            match postgres::non_finite_display(number) {
                Some(displayed) => Some(serde_json::Value::String(displayed.to_string())),
                None => serde_json::Number::from_f64(number).map(serde_json::Value::Number),
            }
        }
        // And an exact one is the text of its own digits, which is what both forms
        // report an exact number as.
        TypeClass::Decimal | TypeClass::Text | TypeClass::Temporal => {
            text_element(element).map(serde_json::Value::String)
        }
        TypeClass::Binary | TypeClass::Array | TypeClass::Other => None,
    }
}

/// The document a document column holds, written out: the form [`json_document`]
/// gives it, and the text as it is for a value that is no document at all — which the
/// engine has no form of its own for either.
pub(super) fn document_text(text: &str) -> String {
    json_document(text).unwrap_or_else(|| text.to_string())
}

/// The instant a date-and-time column holds, in the form the DATABASE displays that
/// type in: `YYYY-MM-DD` for a date, `HH:MM:SS` for a time of day, the two separated
/// by a SPACE for a timestamp — and with no zone designator, which is the zone a Data
/// API caller does not get back.
///
/// A value of such a type can be WRITTEN in more forms than one (ISO 8601's `T`
/// separator and its `Z`, an offset, a space), and what the column holds is the instant
/// they all name rather than the spelling one caller chose; a zone the value carries is
/// read as that zone and displayed in UTC, which is the session's. The FRACTION of a
/// second is kept as the value carries it, because that is the precision the value was
/// given at.
///
/// Parsed by the `time` crate, so no calendar or clock arithmetic is written here; text
/// that is no date or time at all is returned as it is, which is what the engine holds.
pub(super) fn temporal_text(text: &str, pg: &PgType) -> String {
    match pg.name.as_str() {
        "date" => time::Date::parse(text, DATE_FORMAT)
            .ok()
            .and_then(|date| date.format(DATE_FORMAT).ok()),
        "time" | "timetz" => time_text(text),
        _ => timestamp_text(text),
    }
    .unwrap_or_else(|| text.to_string())
}

/// A time of day in the form the database displays it, read in either of the forms it
/// is written in — with a fraction of a second and without.
pub(super) fn time_text(text: &str) -> Option<String> {
    let clock = time::Time::parse(text, TIME_FORMAT)
        .or_else(|_| time::Time::parse(text, TIME_WITH_SUBSECOND_FORMAT))
        .ok()?;
    let displayed = clock.format(TIME_FORMAT).ok()?;
    Some(format!("{displayed}{}", written_fraction(text)))
}

/// A timestamp in the form the database displays it, read in any of the forms it is
/// WRITTEN in: with the date and the time separated by a space or by ISO 8601's `T`,
/// with or without a zone (`Z` or an offset), and with or without a fraction of a
/// second.
pub(super) fn timestamp_text(text: &str) -> Option<String> {
    let displayed = timestamp_instant(text)?.format(TIMESTAMP_FORMAT).ok()?;
    Some(format!("{displayed}{}", written_fraction(text)))
}

/// The instant a timestamp's text names, with a zone it carries read as that zone and
/// answered in the session's, which is UTC.
pub(super) fn timestamp_instant(text: &str) -> Option<time::PrimitiveDateTime> {
    for description in TIMESTAMP_INPUT_FORMATS {
        if let Ok(parsed) = time::PrimitiveDateTime::parse(text, description) {
            return Some(parsed);
        }
    }
    let zoned = ZONED_TIMESTAMP_INPUT_FORMATS
        .iter()
        .find_map(|description| time::OffsetDateTime::parse(text, description).ok())
        .or_else(|| {
            time::OffsetDateTime::parse(text, &time::format_description::well_known::Rfc3339).ok()
        })?;
    let utc = zoned.to_offset(time::UtcOffset::UTC);
    Some(time::PrimitiveDateTime::new(utc.date(), utc.time()))
}

/// The forms a timestamp carrying NO zone is written in: the separator is a space or
/// ISO 8601's `T`, and the fraction of a second is optional.
pub(super) const TIMESTAMP_INPUT_FORMATS: &[&[time::format_description::FormatItem<'static>]] = &[
    TIMESTAMP_FORMAT,
    TIMESTAMP_WITH_SUBSECOND_FORMAT,
    time::macros::format_description!("[year]-[month]-[day]T[hour]:[minute]:[second]"),
    time::macros::format_description!(
        "[year]-[month]-[day]T[hour]:[minute]:[second].[subsecond digits:1+]"
    ),
];

/// And the forms one carrying a zone as an OFFSET is written in, which is how
/// PostgreSQL itself displays such a value (`+00`, `+02:00`). ISO 8601's `T` form,
/// including its `Z`, is read by the `time` crate's own well-known description.
pub(super) const ZONED_TIMESTAMP_INPUT_FORMATS: &[&[time::format_description::FormatItem<'static>]] = &[
    time::macros::format_description!(
        "[year]-[month]-[day] [hour]:[minute]:[second][offset_hour sign:mandatory]"
    ),
    time::macros::format_description!(
        "[year]-[month]-[day] [hour]:[minute]:[second][offset_hour sign:mandatory]:[offset_minute]"
    ),
    time::macros::format_description!(
        "[year]-[month]-[day] [hour]:[minute]:[second].[subsecond digits:1+]\
         [offset_hour sign:mandatory]"
    ),
    time::macros::format_description!(
        "[year]-[month]-[day] [hour]:[minute]:[second].[subsecond digits:1+]\
         [offset_hour sign:mandatory]:[offset_minute]"
    ),
];

/// The fraction of a second a date-and-time value's text carries, with its point, and
/// empty for a value written without one.
pub(super) fn written_fraction(text: &str) -> String {
    let Some((_, rest)) = text.split_once('.') else {
        return String::new();
    };
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    if digits.is_empty() {
        String::new()
    } else {
        format!(".{digits}")
    }
}
