// SPDX-License-Identifier: CC0-1.0

//! The OBJECT rendering a DynamoDB constraint clause quotes a refused structure value in,
//! written here from the REQUEST the suites send — so a suite asserts the whole message AWS
//! states rather than a transcribed one.
//!
//! A clause of AWS's request validator quotes the value that broke the constraint, and for a
//! member carrying request OBJECTS (a transaction's action list, a batched write's request
//! map) that value is the service's own rendering of those objects: every structure member
//! spelled out in the order the model declares it, every member the request left out rendered
//! `null`, and every attribute value written over the whole frame of the service's attribute
//! value object. A suite builds the rendering of what it SENT and compares the refusal with
//! it, so no row carries a value transcribed from one recorded run. What one clause quotes is
//! bounded ([`quoted`]), so a rendering past that bound is quoted as far as it goes.
//!
//! The field names and their order are the model's own
//! (`smithy_query(query="shape", shape="com.amazonaws.dynamodb#TransactWriteItem")` gives
//! `ConditionCheck Put Delete Update`; `…#Put` gives `Item TableName ConditionExpression
//! ExpressionAttributeNames ExpressionAttributeValues ReturnValuesOnConditionCheckFailure`;
//! `…#Delete` and `…#ConditionCheck` the same with `Key` first; `…#Update` the same with `Key
//! UpdateExpression TableName` first; and `…#Get` gives `Key TableName ProjectionExpression
//! ExpressionAttributeNames`), with the workload-profile field the service's own request
//! objects carry beside them, which no request can set.

use serde_json::Value;

/// The fields of the service's own attribute value object, in the order it states them. Six
/// of them belong to no member this model declares, so nothing a request sends can fill one;
/// they are part of the frame all the same, because the frame is what the refusal states.
const ATTRIBUTE_VALUE_FIELDS: [&str; 16] = [
    "s", "n", "b", "iNT", "dECIMAL", "dOUBLE", "sS", "nS", "bS", "iNTSET", "dECIMALSET",
    "dOUBLESET", "m", "l", "nULL", "bOOL",
];

/// How the rendering writes a member the request left unset.
const NULL: &str = "null";

/// The field this rendering writes one wire datatype under.
fn field_of(datatype: &str) -> &'static str {
    match datatype {
        "S" => "s",
        "N" => "n",
        "B" => "b",
        "SS" => "sS",
        "NS" => "nS",
        "BS" => "bS",
        "M" => "m",
        "L" => "l",
        "NULL" => "nULL",
        "BOOL" => "bOOL",
        other => panic!("{other} is no AttributeValue datatype"),
    }
}

/// One `AttributeValue` as the rendering states it: its whole frame, with the one datatype it
/// carries filled in and every other field unset.
pub(crate) fn attribute_value(value: &Value) -> String {
    let members = value
        .as_object()
        .unwrap_or_else(|| panic!("an AttributeValue is an object, got {value}"));
    let (datatype, held) = members
        .iter()
        .next()
        .unwrap_or_else(|| panic!("an AttributeValue carries one datatype, got {value}"));
    let rendered = match datatype.as_str() {
        "S" | "N" | "B" => held.as_str().unwrap_or_default().to_string(),
        "BOOL" | "NULL" => held.to_string(),
        "SS" | "NS" | "BS" => {
            let members: Vec<String> = held
                .as_array()
                .unwrap_or_else(|| panic!("a set carries a list, got {held}"))
                .iter()
                .map(|member| member.as_str().unwrap_or_default().to_string())
                .collect();
            format!("[{}]", members.join(", "))
        }
        "L" => {
            let elements: Vec<String> = held
                .as_array()
                .unwrap_or_else(|| panic!("a list carries a list, got {held}"))
                .iter()
                .map(attribute_value)
                .collect();
            format!("[{}]", elements.join(", "))
        }
        "M" => value_map(held),
        other => panic!("{other} is no AttributeValue datatype"),
    };
    frame(field_of(datatype), &rendered)
}

/// The attribute value frame with `field` carrying `rendered`.
fn frame(field: &str, rendered: &str) -> String {
    let fields: Vec<String> = ATTRIBUTE_VALUE_FIELDS
        .iter()
        .map(|declared| {
            if *declared == field {
                format!("{declared}={rendered}")
            } else {
                format!("{declared}={NULL}")
            }
        })
        .collect();
    format!("AttributeValue({})", fields.join(", "))
}

/// A map of attribute values — an `Item`, a `Key`, an `ExpressionAttributeValues` table — as
/// the rendering states it: the entries in NAME order, because the map a request sent does not
/// keep the order it wrote them in.
pub(crate) fn value_map(map: &Value) -> String {
    let entries: Vec<String> = ordered(map)
        .into_iter()
        .map(|(name, value)| format!("{name}={}", attribute_value(value)))
        .collect();
    format!("{{{}}}", entries.join(", "))
}

/// A map of NAMES — an `ExpressionAttributeNames` table — as the rendering states it, in name
/// order for the same reason.
fn name_map(map: &Value) -> String {
    let entries: Vec<String> = ordered(map)
        .into_iter()
        .map(|(token, name)| format!("{token}={}", name.as_str().unwrap_or_default()))
        .collect();
    format!("{{{}}}", entries.join(", "))
}

/// One map's entries in name order.
fn ordered(map: &Value) -> Vec<(&String, &Value)> {
    let mut entries: Vec<(&String, &Value)> = map
        .as_object()
        .unwrap_or_else(|| panic!("a map is an object, got {map}"))
        .iter()
        .collect();
    entries.sort_by(|one, two| one.0.cmp(two.0));
    entries
}

/// One field of a structure frame carrying text, or the unset field for a member the request
/// left out.
fn text_field(name: &str, carried: Option<&Value>) -> String {
    match carried.and_then(Value::as_str) {
        Some(text) => format!(", {name}={text}"),
        None => format!(", {name}={NULL}"),
    }
}

/// One field carrying a map of attribute values, or the unset field.
fn value_map_field(name: &str, carried: Option<&Value>) -> String {
    match carried {
        Some(map) => format!(", {name}={}", value_map(map)),
        None => format!(", {name}={NULL}"),
    }
}

/// One field carrying a map of names, or the unset field.
fn name_map_field(name: &str, carried: Option<&Value>) -> String {
    match carried {
        Some(map) => format!(", {name}={}", name_map(map)),
        None => format!(", {name}={NULL}"),
    }
}

/// The members every action of a transactional WRITE carries after the item or key it
/// addresses and the table it named, closing that action's frame.
fn action_tail(action: &Value) -> String {
    format!(
        "{}{}{}{}, workloadProfileName={NULL})",
        text_field("conditionExpression", action.get("ConditionExpression")),
        name_map_field(
            "expressionAttributeNames",
            action.get("ExpressionAttributeNames")
        ),
        value_map_field(
            "expressionAttributeValues",
            action.get("ExpressionAttributeValues")
        ),
        text_field(
            "returnValuesOnConditionCheckFailure",
            action.get("ReturnValuesOnConditionCheckFailure")
        ),
    )
}

/// One `TransactWriteItems` element as the rendering states it: all four action members, the
/// one it carries rendered and the others unset.
fn transact_write_item(element: &Value) -> String {
    let rendered = |member: &str| -> String {
        let Some(action) = element.get(member) else {
            return NULL.to_string();
        };
        let opening = match member {
            "Put" => format!("Put(item={}", value_map(&action["Item"])),
            "Delete" => format!("Delete(key={}", value_map(&action["Key"])),
            "ConditionCheck" => format!("ConditionCheck(key={}", value_map(&action["Key"])),
            "Update" => format!(
                "Update(key={}{}",
                value_map(&action["Key"]),
                text_field("updateExpression", action.get("UpdateExpression"))
            ),
            other => panic!("{other} is no TransactWriteItem member"),
        };
        format!(
            "{opening}{}{}",
            text_field("tableName", action.get("TableName")),
            action_tail(action)
        )
    };
    format!(
        "TransactWriteItem(conditionCheck={}, put={}, delete={}, update={})",
        rendered("ConditionCheck"),
        rendered("Put"),
        rendered("Delete"),
        rendered("Update"),
    )
}

/// One `TransactGetItems` element as the rendering states it.
fn transact_get_item(element: &Value) -> String {
    let get = &element["Get"];
    format!(
        "TransactGetItem(get=Get(key={}{}{}{}, workloadProfileName={NULL}))",
        value_map(&get["Key"]),
        text_field("tableName", get.get("TableName")),
        text_field("projectionExpression", get.get("ProjectionExpression")),
        name_map_field(
            "expressionAttributeNames",
            get.get("ExpressionAttributeNames")
        ),
    )
}

/// The whole `TransactItems` list of a transactional WRITE, as the clause refusing that
/// member quotes it.
pub(crate) fn transact_write_items(elements: &[Value]) -> String {
    let rendered: Vec<String> = elements.iter().map(transact_write_item).collect();
    quoted(format!("[{}]", rendered.join(", ")))
}

/// The same for a transactional READ.
pub(crate) fn transact_get_items(elements: &[Value]) -> String {
    let rendered: Vec<String> = elements.iter().map(transact_get_item).collect();
    quoted(format!("[{}]", rendered.join(", ")))
}

/// `rendered` as much as ONE clause quotes of it: every byte of the service's rendering goes
/// through a buffer that stops at the ceiling which bounds what one request can make a refusal
/// carry, so a longer rendering is quoted as far as it goes. The ceiling is read off the crate
/// under test rather than transcribed here.
fn quoted(rendered: String) -> String {
    let ceiling =
        service_com_amazonaws_dynamodb_dynamodb_20120810::state::MAX_RENDERED_VALUE_BYTES;
    if rendered.len() <= ceiling {
        return rendered;
    }
    let mut end = ceiling;
    while !rendered.is_char_boundary(end) {
        end -= 1;
    }
    rendered[..end].to_string()
}
