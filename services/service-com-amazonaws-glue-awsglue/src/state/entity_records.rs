// SPDX-License-Identifier: CC0-1.0

//! The RECORDS behind ONE entity of a connection: the preview data `GetEntityRecords` reports.
//!
//! "This API is used to query preview data from a given connection type", and it "[r]eturns
//! records as an array of JSON blobs. Each record is formatted using Jackson JsonNode based on
//! the field type defined by the `DescribeEntity` API" — so a record is ONE object of the
//! source, rendered as the JSON document its attributes make, and never a record of this
//! service's own. Which source that is, and whether there is a connector for it here at all,
//! is decided exactly as it is for the listing of the same entities and the description of one
//! ([`super::connector_entities`]).
//!
//! The records are read ONE SEGMENT at a time: `Limit` "[l]imits the number of records fetched
//! with the request", so one answer carries at most that many records and the source's own read
//! is resumed from the position the previous segment stopped at. Nothing of the source is
//! buffered here beyond the segment being built, and how many of the source's own pages one
//! segment walks is bounded ([`MAX_SOURCE_PAGES_PER_SEGMENT`]), because a filter can leave a
//! page of the source carrying no record of the answer.
//!
//! A read: it reports what the source holds and writes nothing, here or at the source.

use ::aws_sdk_dynamodb::types::AttributeValue;
use ::aws_smithy_types::error::display::DisplayErrorContext;
use ::aws_smithy_types::{Document, Number};

use super::*;

/// How many PAGES of the source's own read one segment of a preview read walks.
///
/// CHOSEN: a segment carries at most `Limit` records, and a page of the source can carry fewer
/// records than it evaluated items — a `FilterPredicate` selects among them — so the walk needs
/// a bound of its own rather than reading on until the segment is full. A segment that stops on
/// this bound reports where it stopped, so the next call carries on from there: the records of
/// the entity are reported across segments either way.
pub const MAX_SOURCE_PAGES_PER_SEGMENT: usize = 10;

/// The member a key attribute's TEXT value travels in inside the position a segment stops at,
/// as that store's own definition of a scalar attribute type spells it
/// (`ScalarAttributeType$S`).
const KEY_TEXT: &str = "S";

/// The same for a NUMBER key attribute (`ScalarAttributeType$N`).
const KEY_NUMBER: &str = "N";

/// The same for a BINARY key attribute (`ScalarAttributeType$B`), whose bytes travel as the
/// base64 text they are carried as on the wire.
const KEY_BINARY: &str = "B";

/// ONE segment of the records an entity holds.
#[derive(Debug, Default)]
pub struct RecordPage {
    /// The records of this segment, in the order the read answers with them: the source's own
    /// order, or the order the request's `OrderBy` asks for.
    pub records: Vec<Document>,
    /// Where the NEXT segment resumes, as the source's own read names that position, or `None`
    /// when this segment reached the end of the source.
    pub resume_from: Option<String>,
}

/// What ONE preview read asks of a source.
#[derive(Debug)]
pub struct RecordQuery<'request> {
    /// The entity whose records are read, as the request names it.
    pub entity_name: &'request str,
    /// How many records this segment carries at most (`Limit`), which the modelled range
    /// already holds to 1..1000.
    pub limit: usize,
    /// Where this segment resumes, as a previous one named that position.
    pub after: Option<&'request str>,
    /// The fields the records are projected to (`SelectedFields`), or `None` to report every
    /// field each record carries.
    pub selected_fields: Option<&'request [String]>,
    /// The filter the records are selected by (`FilterPredicate`), already read.
    pub filter: Option<&'request EntityRecordFilter>,
    /// The order the records of the answer are reported in (`OrderBy`), already read.
    pub ordering: Option<&'request EntityRecordOrdering>,
}

impl RecordQuery<'_> {
    /// How many records one segment carries: at least one, so a read always makes progress.
    /// The modelled range (`Limit`, 1..1000) is what bounds it from above, and is applied
    /// before this handler runs.
    ///
    /// Visible to the readings beside this one ([`super::catalog_entity_records`]), so every
    /// source a preview read is served from carries the same number of records per segment.
    pub(super) fn segment_size(&self) -> usize {
        self.limit.max(1)
    }
}

/// The segment of `source`'s records `query` asks for, or `None` when the source holds no
/// entity under that name — as the source's own read of that one object answers.
pub async fn read_entity_records(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    source: EntitySource,
    query: &RecordQuery<'_>,
) -> Result<Option<RecordPage>, EntitySourceRefusal> {
    match source {
        EntitySource::DynamoDbTables => dynamodb_table_records(ctx, region, query).await,
    }
}

/// The records of the Amazon DynamoDB table `query` names: its ITEMS, read with that store's
/// own scan — the read that answers what a table holds without naming a key — resumed from the
/// position the previous segment stopped at.
///
/// The table's own description is read first, because it is what establishes the table is there
/// at all (a name the store serves no table under is the miss it answers) and what names the
/// attributes that address one item, which is the position a segment stops at.
async fn dynamodb_table_records(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    query: &RecordQuery<'_>,
) -> Result<Option<RecordPage>, EntitySourceRefusal> {
    let client = dynamodb_client(ctx, region);
    let described = match client
        .describe_table()
        .table_name(query.entity_name)
        .send()
        .await
    {
        Ok(described) => described,
        Err(error) => {
            if error.as_service_error().is_some_and(
                ::aws_sdk_dynamodb::operation::describe_table::DescribeTableError::is_resource_not_found_exception,
            ) {
                return Ok(None);
            }
            return Err(EntitySourceRefusal::SourceNotReached(format!(
                "the table store answered {} to the description",
                DisplayErrorContext(&error)
            )));
        }
    };
    let key_attributes: Vec<String> = described
        .table()
        .map(|description| {
            description
                .key_schema()
                .iter()
                .map(|element| element.attribute_name().to_string())
                .collect()
        })
        .unwrap_or_default();
    let resumed = match query.after {
        Some(position) => Some(read_item_key(position).ok_or_else(|| {
            EntitySourceRefusal::SourceNotReached(
                "the position the previous segment stopped at is no key of this object"
                    .to_string(),
            )
        })?),
        None => None,
    };

    let segment_size = query.segment_size();
    // "The maximum number of items to evaluate" (`Scan$Limit`): one page of the source's read
    // evaluates no more items than the segment can carry records, so a preview read of a large
    // table costs the segment rather than the table.
    let page_limit = i32::try_from(segment_size).unwrap_or(i32::MAX);
    let mut start_key = resumed;
    let mut records: Vec<Document> = Vec::new();
    let mut resume_from: Option<String> = None;
    for page in 1..=MAX_SOURCE_PAGES_PER_SEGMENT {
        let answered = client
            .scan()
            .table_name(query.entity_name)
            .limit(page_limit)
            .set_exclusive_start_key(start_key.clone())
            .send()
            .await
            .map_err(|error| {
                EntitySourceRefusal::SourceNotReached(format!(
                    "the table store answered {} to the scan",
                    DisplayErrorContext(&error)
                ))
            })?;
        let items = answered.items.unwrap_or_default();
        let evaluated = items.len();
        // "Use this value to start a new operation, excluding this value in the new request"
        // (`Scan$LastEvaluatedKey`): where the store's own read carries on, or nothing when it
        // reached the end of the table.
        let stopped_at = answered
            .last_evaluated_key
            .filter(|key: &::std::collections::HashMap<String, AttributeValue>| !key.is_empty());
        let mut filled = false;
        for (position, item) in items.iter().enumerate() {
            let record = record_of(item);
            // "A filter predicate that you can apply in the query request": the predicate is
            // read against the WHOLE record, before any projection of it, exactly as a
            // `WHERE` clause is read before a select list.
            if query.filter.is_some_and(|filter| !filter.selects(&record)) {
                continue;
            }
            records.push(record);
            if records.len() >= segment_size {
                // The next segment resumes after THIS item — unless it was the last item the
                // source holds, in which case this segment reached the end and there is no
                // further one.
                let last_of_the_source = position + 1 == evaluated && stopped_at.is_none();
                if !last_of_the_source {
                    resume_from = Some(write_item_key(&item_key(item, &key_attributes)));
                }
                filled = true;
                break;
            }
        }
        if filled {
            break;
        }
        match stopped_at {
            // The source has no more items, so this segment is the last one.
            None => break,
            // The walk stops on its own bound with the source carrying on: the position it
            // stopped at travels back, so the next call resumes exactly there.
            Some(key) if page >= MAX_SOURCE_PAGES_PER_SEGMENT => {
                resume_from = Some(write_item_key(&key));
                break;
            }
            Some(key) => start_key = Some(key),
        }
    }

    // "A parameter that orders the response preview data": the ordering is applied to the
    // records of THIS answer, and before they are projected, so a record can be ordered by a
    // field the answer does not report — as a `SELECT` can be ordered by a column it does not
    // select.
    if let Some(ordering) = query.ordering {
        ordering.order(&mut records);
    }
    Ok(Some(RecordPage {
        records: records
            .into_iter()
            .map(|record| projected(record, query.selected_fields))
            .collect(),
        resume_from,
    }))
}

/// The record ONE item of a source is: the JSON document its attributes make, one member per
/// attribute the item carries, under the name the item carries it by.
fn record_of(item: &::std::collections::HashMap<String, AttributeValue>) -> Document {
    Document::Object(
        item.iter()
            .map(|(attribute, value)| (attribute.clone(), attribute_document(value, 0)))
            .collect(),
    )
}

/// The JSON value ONE attribute of an item is, by what the attribute HOLDS — which is the
/// rendering "based on the field type defined by the `DescribeEntity` API", read off the value
/// itself because the items of this source are schemaless and an attribute its definition does
/// not declare is still an attribute of the item:
///
/// * text is a JSON string and a number a JSON number, the two scalar types a field of this
///   source is typed by (`STRING` and `DECIMAL`, [`super::connector_entities`]);
/// * a boolean is a JSON boolean and the store's own null is JSON `null`;
/// * BYTES are the base64 text they are carried as, which is what a binary value renders as in
///   a JSON document;
/// * a list and a set are JSON arrays — a set of one scalar type being a collection with no
///   order of its own — and a map is a JSON object; and
/// * a value nested past [`MAX_JSON_TYPE_DEPTH`] levels carries no value, which is the depth
///   the other readings this service makes of these same values are bounded by
///   ([`super::dynamodb_crawl_source`]): the documents are written by callers, so the recursion
///   is bounded here rather than by the item.
fn attribute_document(value: &AttributeValue, depth: usize) -> Document {
    if depth >= MAX_JSON_TYPE_DEPTH {
        return Document::Null;
    }
    match value {
        AttributeValue::S(text) => Document::String(text.clone()),
        AttributeValue::N(number) => number_document(number),
        AttributeValue::Bool(truth) => Document::Bool(*truth),
        AttributeValue::Null(_) => Document::Null,
        AttributeValue::B(bytes) => Document::String(base64_text(bytes.as_ref())),
        AttributeValue::Ss(members) => Document::Array(
            members
                .iter()
                .map(|text| Document::String(text.clone()))
                .collect(),
        ),
        AttributeValue::Ns(members) => {
            Document::Array(members.iter().map(|number| number_document(number)).collect())
        }
        AttributeValue::Bs(members) => Document::Array(
            members
                .iter()
                .map(|bytes| Document::String(base64_text(bytes.as_ref())))
                .collect(),
        ),
        AttributeValue::L(elements) => Document::Array(
            elements
                .iter()
                .map(|element| attribute_document(element, depth + 1))
                .collect(),
        ),
        AttributeValue::M(members) => Document::Object(
            members
                .iter()
                .map(|(member, value)| (member.clone(), attribute_document(value, depth + 1)))
                .collect(),
        ),
        // The attribute types of the data plane are the ones above; a value of a type this
        // build of the SDK does not name carries no value a record can report.
        _ => Document::Null,
    }
}

/// The JSON number the text of a numeric attribute spells: whole where it spells a whole
/// number, so a number beyond the range a float holds exactly is reported exactly, and
/// otherwise the real number it spells. Text that is no number at all carries no value.
///
/// Visible to the reading beside this one ([`super::catalog_entity_records`]), so a number a
/// record carries renders the same way whichever source the record came from.
pub(super) fn number_document(number: &str) -> Document {
    if let Ok(whole) = number.parse::<u64>() {
        return Document::Number(Number::PosInt(whole));
    }
    if let Ok(whole) = number.parse::<i64>() {
        return Document::Number(Number::NegInt(whole));
    }
    number
        .parse::<f64>()
        .ok()
        .filter(|real| real.is_finite())
        .map_or(Document::Null, |real| Document::Number(Number::Float(real)))
}

/// The base64 text a binary value is carried as.
fn base64_text(bytes: &[u8]) -> String {
    ::aws_smithy_types::base64::encode(bytes)
}

/// The record `record` projected to `selected`: "list of fields that we want to fetch as part
/// of preview data" (`SelectedFields`), so a record carries exactly those of its members the
/// request asked for, in the order it asked for them. A selected field the record holds no
/// value for is a member the record does not carry.
///
/// A request that selects nothing reports every field each record carries.
///
/// Visible to the reading beside this one ([`super::catalog_entity_records`]), so the
/// projection is the same whichever source the records came from.
pub(super) fn projected(record: Document, selected: Option<&[String]>) -> Document {
    let Some(selected) = selected else {
        return record;
    };
    let Document::Object(members) = &record else {
        return record;
    };
    Document::Object(
        selected
            .iter()
            .filter_map(|field| {
                members
                    .get_key_value(field)
                    .map(|(name, value)| (name.clone(), value.clone()))
            })
            .collect(),
    )
}

/// The key that addresses ONE item: the attributes the table's own key schema names, read off
/// the item.
fn item_key(
    item: &::std::collections::HashMap<String, AttributeValue>,
    key_attributes: &[String],
) -> ::std::collections::HashMap<String, AttributeValue> {
    key_attributes
        .iter()
        .filter_map(|attribute| {
            item.get_key_value(attribute)
                .map(|(name, value)| (name.clone(), value.clone()))
        })
        .collect()
}

/// The position a segment stopped at, written as the text it travels inside a continuation
/// token as ([`super::pagination`]): a JSON document naming each key attribute and the value it
/// holds, under the type code that store's own definition of a scalar attribute spells.
///
/// The text is sealed inside the token, so it is read by the store that minted it and by
/// nobody else.
fn write_item_key(key: &::std::collections::HashMap<String, AttributeValue>) -> String {
    let members: ::serde_json::Map<String, ::serde_json::Value> = key
        .iter()
        .filter_map(|(attribute, value)| {
            key_value(value).map(|(code, text)| {
                (
                    attribute.clone(),
                    ::serde_json::json!({ code: text }),
                )
            })
        })
        .collect();
    ::serde_json::Value::Object(members).to_string()
}

/// The type code and the text ONE key attribute's value travels as, or `None` for a value no
/// key attribute of this source is: a key attribute is one of the three scalar types.
fn key_value(value: &AttributeValue) -> Option<(&'static str, String)> {
    match value {
        AttributeValue::S(text) => Some((KEY_TEXT, text.clone())),
        AttributeValue::N(number) => Some((KEY_NUMBER, number.clone())),
        AttributeValue::B(bytes) => Some((KEY_BINARY, base64_text(bytes.as_ref()))),
        _ => None,
    }
}

/// The position `written` names, or `None` when it names none — which a position this store did
/// not write cannot be, because the token it travelled in is sealed, and which a key attribute
/// of a type this reading does not name would be.
fn read_item_key(
    written: &str,
) -> Option<::std::collections::HashMap<String, AttributeValue>> {
    let document: ::serde_json::Value = ::serde_json::from_str(written).ok()?;
    let members = document.as_object()?;
    let mut key: ::std::collections::HashMap<String, AttributeValue> =
        ::std::collections::HashMap::with_capacity(members.len());
    for (attribute, held) in members {
        let held = held.as_object()?;
        let (code, text) = held.iter().next()?;
        let text = text.as_str()?;
        let value = match code.as_str() {
            KEY_TEXT => AttributeValue::S(text.to_string()),
            KEY_NUMBER => AttributeValue::N(text.to_string()),
            KEY_BINARY => AttributeValue::B(::aws_smithy_types::Blob::new(
                ::aws_smithy_types::base64::decode(text).ok()?,
            )),
            _ => return None,
        };
        key.insert(attribute.clone(), value);
    }
    (!key.is_empty()).then_some(key)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A record is the JSON document an item's attributes make, each member rendered by what
    /// the attribute holds.
    #[test]
    fn a_record_renders_each_attribute_by_what_it_holds() {
        let item: ::std::collections::HashMap<String, AttributeValue> = [
            ("id".to_string(), AttributeValue::S("a-1".to_string())),
            ("total".to_string(), AttributeValue::N("120".to_string())),
            ("rate".to_string(), AttributeValue::N("1.5".to_string())),
            ("owed".to_string(), AttributeValue::N("-7".to_string())),
            ("open".to_string(), AttributeValue::Bool(true)),
            ("note".to_string(), AttributeValue::Null(true)),
            (
                "payload".to_string(),
                AttributeValue::B(::aws_smithy_types::Blob::new(vec![1_u8, 2, 3])),
            ),
            (
                "tags".to_string(),
                AttributeValue::Ss(vec!["a".to_string(), "b".to_string()]),
            ),
            (
                "history".to_string(),
                AttributeValue::L(vec![AttributeValue::N("1".to_string())]),
            ),
            (
                "address".to_string(),
                AttributeValue::M(
                    [("city".to_string(), AttributeValue::S("Rome".to_string()))]
                        .into_iter()
                        .collect(),
                ),
            ),
        ]
        .into_iter()
        .collect();

        let Document::Object(record) = record_of(&item) else {
            panic!("a record is a JSON object");
        };
        for (member, expected) in [
            ("id", Document::String("a-1".to_string())),
            ("total", Document::Number(Number::PosInt(120))),
            ("rate", Document::Number(Number::Float(1.5))),
            ("owed", Document::Number(Number::NegInt(-7))),
            ("open", Document::Bool(true)),
            ("note", Document::Null),
            ("payload", Document::String("AQID".to_string())),
            (
                "tags",
                Document::Array(vec![
                    Document::String("a".to_string()),
                    Document::String("b".to_string()),
                ]),
            ),
            (
                "history",
                Document::Array(vec![Document::Number(Number::PosInt(1))]),
            ),
            (
                "address",
                Document::Object(
                    [("city".to_string(), Document::String("Rome".to_string()))]
                        .into_iter()
                        .collect(),
                ),
            ),
        ] {
            assert_eq!(
                record.get(member),
                Some(&expected),
                "case {member}: expected the value the attribute holds"
            );
        }
    }

    /// A position a segment stopped at round-trips through the text it travels as, for every
    /// type a key attribute of this source is.
    #[test]
    fn a_position_round_trips_through_the_text_it_travels_as() {
        for (case, key) in [
            (
                "a text key",
                vec![("id".to_string(), AttributeValue::S("a-1".to_string()))],
            ),
            (
                "a composite key of text and a number",
                vec![
                    ("id".to_string(), AttributeValue::S("a-1".to_string())),
                    ("placed".to_string(), AttributeValue::N("17".to_string())),
                ],
            ),
            (
                "a binary key",
                vec![(
                    "blob".to_string(),
                    AttributeValue::B(::aws_smithy_types::Blob::new(vec![9_u8, 8])),
                )],
            ),
        ] {
            let key: ::std::collections::HashMap<String, AttributeValue> =
                key.into_iter().collect();
            let written = write_item_key(&key);
            assert_eq!(
                read_item_key(&written),
                Some(key),
                "case {case}: the position must round-trip through {written}"
            );
        }

        for (case, written) in [
            ("no document at all", "not a document"),
            ("an empty position", "{}"),
            ("a type code this source has no key of", r#"{"id":{"X":"1"}}"#),
        ] {
            assert_eq!(
                read_item_key(written),
                None,
                "case {case}: text that names no position must name none"
            );
        }
    }
}
