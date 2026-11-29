// SPDX-License-Identifier: CC0-1.0

//! What becomes of a single-item write of an `AMAZON_DYNAMODB` data source whose CONDITION did
//! not hold: the comparison AppSync makes between the row the key holds and the row the write
//! would have made, which decides whether the mutation is reported as a failure at all.
//!
//! A conditional write is how a resolver claims a key ("`attribute_not_exists(id)`") or writes
//! the row it read ("`#version = :expected`"), and such a write is RETRIED by every client that
//! did not see its answer. The retry is refused by DynamoDB — the key is taken, or the version
//! is no longer the one the request states — although the work the caller asked for is already
//! done. So AppSync does not report the refusal before it has looked: the item the key holds is
//! read back and compared with the item the write tried to write, and where the two are the same
//! the mutation is reported as a SUCCESS answering the row the table holds. Only a genuine
//! difference — a write that would have changed the stored row — is surfaced as the condition
//! failure its own service worded.
//!
//! Two members of the request object's `condition` shape that comparison:
//!
//! * [`EQUALS_IGNORE_MEMBER`] — the attributes left OUT of it, which is what lets a row carrying
//!   a value the caller does not write (a counter the row keeps, a stamp a trigger left) still
//!   compare equal to the item the caller sent;
//! * [`CONSISTENT_READ_MEMBER`] — whether that read is strongly consistent, because a write
//!   accepted a moment ago is a write the comparison has to see.
//!
//! The attributes AppSync itself stamps on a VERSIONED data source's rows are left out of it
//! too ([`versioned::system_attribute`]): they are not values the caller wrote, so what either
//! row carries for them says nothing about whether the caller's write is already done.
//!
//! The comparison a DELETE is absorbed by is the same one read the other way round: the write
//! asked for the row to be gone, so a key holding no row — or holding the tombstone a versioned
//! delete left ([`versioned::tombstoned`]) — is that work already done, and the mutation is
//! reported as the success it would have been.
//!
//! An UPDATE states its row as an expression in DynamoDB's own update language rather than
//! carrying it, so there is no row to compare and its refusal stands as that service answered
//! it.
//!
//! Nothing is written here: the row is read and the refusal is either reported or replaced by
//! the row that is already there.

use super::*;

/// The members of the `condition` object this comparison is shaped by.
const EQUALS_IGNORE_MEMBER: &str = "equalsIgnore";

/// The class DynamoDB refuses a write whose condition did not hold with
/// (`com.amazonaws.dynamodb#ConditionalCheckFailedException`), as [`answered_error_type`] words
/// it for a field: the one refusal this comparison is made for.
const CONDITION_FAILED: &str = "ConditionalCheckFailedException";

/// Whether `refusal` is the one DynamoDB answers a write whose condition did not hold with.
pub(super) fn condition_failed(refusal: &Refused) -> bool {
    refusal.error_type == answered_error_type(CONDITION_FAILED)
}

/// What the write `write` came to after its condition did not hold: the row the key holds, where
/// that row is the one the write would have left, and `refusal` itself where it is not.
///
/// `requested` is the resolver's own request object — the key the write addresses and the
/// `condition` it stated are read off it — and `body` is the call built from it, which carries
/// the item a put would have written.
pub(super) async fn absorbed(
    context: &PlaneContext,
    region: &str,
    table: &str,
    write: versioned::Write,
    requested: &Json,
    body: &Json,
    refusal: Refused,
) -> Result<Json, Refused> {
    if !condition_failed(&refusal) {
        return Err(refusal);
    }
    // An update describes its row as an expression rather than carrying it, so there is nothing
    // to compare it with.
    if write == versioned::Write::Update {
        return Err(refusal);
    }
    let Ok(addressed) = object(requested, KEY_MEMBER) else {
        return Err(refusal);
    };
    let key = wire_values(&addressed);
    let stated = requested.get(CONDITION_MEMBER);
    let held = match stored(context, region, table, &key, consistently(stated)).await {
        Ok(held) => held,
        // The comparison could not be made, so there is nothing to absorb the refusal with and
        // the one the write already has is what the field reports.
        Err(_) => return Err(refusal),
    };
    let absent = held.as_ref().is_none_or(versioned::tombstoned);
    match write {
        // A delete asked for the row to be gone: a key holding none — or holding the tombstone a
        // versioned delete left — is that removal already made, and a delete answers the row it
        // removed, which is no row at all.
        versioned::Write::Delete => {
            if absent {
                Ok(Json::Null)
            } else {
                Err(refusal)
            }
        }
        // A put carries the whole row it writes, so the row the key holds is compared with it.
        versioned::Write::Put => {
            let Some(held) = held.filter(|_| !absent) else {
                return Err(refusal);
            };
            let intended = body.get(ITEM_INPUT).cloned().unwrap_or(Json::Null);
            if same_item(&held, &intended, &ignored(stated)) {
                Ok(plain_value(&held))
            } else {
                Err(refusal)
            }
        }
        versioned::Write::Update => Err(refusal),
    }
}

/// The item `key` addresses as the table holds it now, or `None` for a key holding none.
///
/// `consistent` is what the request's own `condition` asked of this read.
async fn stored(
    context: &PlaneContext,
    region: &str,
    table: &str,
    key: &Json,
    consistent: bool,
) -> Result<Option<Json>, Refused> {
    let input = json!({
        TABLE_NAME_INPUT: table,
        KEY_INPUT: key.clone(),
        CONSISTENT_READ_INPUT: consistent,
    });
    let answered = called(context, region, Call::GetItem.target(), &input).await?;
    Ok(answered
        .get(ITEM_OUTPUT)
        .filter(|item| item.is_object())
        .cloned())
}

/// Whether the comparison's read is strongly consistent, which only a condition asking for it
/// makes it.
fn consistently(stated: Option<&Json>) -> bool {
    stated
        .and_then(|condition| condition.get(CONSISTENT_READ_MEMBER))
        .and_then(Json::as_bool)
        .unwrap_or(false)
}

/// The attributes the condition states are left OUT of the comparison, in the order it names
/// them. A condition naming none leaves nothing out.
fn ignored(stated: Option<&Json>) -> Vec<String> {
    stated
        .and_then(|condition| condition.get(EQUALS_IGNORE_MEMBER))
        .and_then(Json::as_array)
        .map(|named| {
            named
                .iter()
                .filter_map(Json::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// Whether the row `held` is the row `intended` would have left, attribute for attribute.
///
/// Compared as the PLAIN values the two rows hold rather than as the attribute values carrying
/// them, so a number the caller wrote and the number the table answers — which DynamoDB carries
/// as text — are the same value. Left out of the comparison are the attributes the condition
/// named and the ones AppSync stamps itself, and nothing else: an attribute only one of the two
/// rows carries is a difference, because a write adding or dropping one is a write that has not
/// been made yet.
fn same_item(held: &Json, intended: &Json, ignored: &[String]) -> bool {
    compared(held, ignored) == compared(intended, ignored)
}

/// One row as the comparison reads it: its attributes, unmarshalled, without the ones left out.
fn compared(item: &Json, ignored: &[String]) -> JsonMap<String, Json> {
    item.as_object()
        .map(|members| {
            members
                .iter()
                .filter(|(name, _)| {
                    !versioned::system_attribute(name)
                        && !ignored.iter().any(|left_out| left_out == *name)
                })
                .map(|(name, value)| (name.clone(), plain_value(value)))
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: the comparison that absorbs a failed condition reads two rows as the same row when
    /// every attribute neither the condition nor AppSync owns holds the same value, whatever
    /// representation each row carries it in. The rows span what can differ between them.
    #[test]
    fn two_rows_compare_equal_exactly_when_the_write_is_already_made() {
        let rows: &[(&str, Json, Json, Vec<String>, bool)] = &[
            (
                "the same values",
                json!({"id": {"S": "a"}, "title": {"S": "gold"}}),
                json!({"id": {"S": "a"}, "title": {"S": "gold"}}),
                vec![],
                true,
            ),
            (
                "a differing value",
                json!({"id": {"S": "a"}, "title": {"S": "gold"}}),
                json!({"id": {"S": "a"}, "title": {"S": "silver"}}),
                vec![],
                false,
            ),
            (
                "a number the table carries as text",
                json!({"id": {"S": "a"}, "hits": {"N": "7"}}),
                json!({"id": {"S": "a"}, "hits": {"N": "7"}}),
                vec![],
                true,
            ),
            (
                "an attribute only the stored row carries",
                json!({"id": {"S": "a"}, "seen": {"BOOL": true}}),
                json!({"id": {"S": "a"}}),
                vec![],
                false,
            ),
            (
                "that same attribute left out by the condition",
                json!({"id": {"S": "a"}, "seen": {"BOOL": true}}),
                json!({"id": {"S": "a"}}),
                vec!["seen".to_string()],
                true,
            ),
            (
                "the attributes AppSync stamps itself",
                json!({"id": {"S": "a"}, "_version": {"N": "3"}}),
                json!({"id": {"S": "a"}, "_version": {"N": "1"}}),
                vec![],
                true,
            ),
            (
                "a nested map that differs deeper in",
                json!({"id": {"S": "a"}, "at": {"M": {"city": {"S": "ab"}}}}),
                json!({"id": {"S": "a"}, "at": {"M": {"city": {"S": "ba"}}}}),
                vec![],
                false,
            ),
        ];
        for (case, held, intended, ignored, want) in rows {
            let same = same_item(held, intended, ignored);
            assert_eq!(
                same, *want,
                "case {case:?}: expected the rows to compare {want:?}, got {same:?}"
            );
        }
    }
}
