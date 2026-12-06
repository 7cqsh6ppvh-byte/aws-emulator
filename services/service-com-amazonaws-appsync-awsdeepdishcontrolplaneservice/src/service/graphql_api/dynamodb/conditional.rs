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
//! What the comparison is made against is the result the write ASKED FOR. A put carries the whole
//! row it would have left, so that row is what the key is compared with. A DELETE carries no row
//! because the result it asks for is that the key hold NO item at all: a read answering nothing is
//! that result, so the refusal of a delete of an item that is already gone is absorbed the same
//! way a put's is, and the field answers what a delete that removed nothing answers.
//!
//! An UPDATE states its row as an expression in DynamoDB's own update language rather than
//! carrying it, and names no result of its own either, so there is nothing to compare for it and
//! the refusal its own service answered stands.
//!
//! A difference the comparison does find is still not the field's answer where the write names a
//! handler for exactly this failure: a function the caller supplies decides what becomes of such
//! a write, so it is invoked — with the request object the write was built from and the item the
//! table holds now — before anything is reported, and its verdict ([`Verdict`]) decides. The
//! handler is the request object's OWN: the `condition` it stated says what becomes of a failure
//! in its [`CONDITIONAL_CHECK_FAILED_HANDLER_MEMBER`], and only the strategy that decides it
//! with a function the caller supplies ([`CUSTOM_STRATEGY`]) names one to invoke. A write whose
//! condition names no such function is reported as the refusal it has — as is one whose handler
//! rejects it, with the row that handler was SHOWN carried beside the refusal's sentence, since
//! that row is what a caller rebases the write it was refused onto.
//!
//! A retry is that same write MADE AGAIN, so the mapping the handler states it with may restate
//! what the write carries and not WHICH write it is: a mapping naming another key, or another
//! operation, asks for a write of an item the request never addressed, which is no retry of this
//! failure at all ([`redirected`]). Such a mapping is not performed — nothing is written, for
//! either item — and the condition failure is reported as the one the write already has, worded
//! as the failure a second failure was met while handling ([`handling_failed`]).
//!
//! Nothing is written here: the row is read, the handler that names one is consulted, and the
//! refusal is either reported, replaced by the row that is already there, or answered by the
//! write being MADE AGAIN from the mapping that handler stated — which the caller of this
//! module does, since it is the one that makes a write.

use super::*;

/// The members of the `condition` object this comparison is shaped by.
const EQUALS_IGNORE_MEMBER: &str = "equalsIgnore";

/// The class DynamoDB refuses a write whose condition did not hold with
/// (`com.amazonaws.dynamodb#ConditionalCheckFailedException`), as [`answered_error_type`] words
/// it for a field: the one refusal this comparison is made for.
const CONDITION_FAILED: &str = "ConditionalCheckFailedException";

/// The member of the `condition` object that says what becomes of a condition that did not hold,
/// and the two members that object carries: the strategy the failure is decided by and the
/// function that strategy invokes.
const CONDITIONAL_CHECK_FAILED_HANDLER_MEMBER: &str = "conditionalCheckFailedHandler";
const STRATEGY_MEMBER: &str = "strategy";
const LAMBDA_ARN_MEMBER: &str = "lambdaArn";

/// The strategy that decides the failure with a function the caller supplies; every other
/// strategy names no function to invoke, so the failure is reported as it stands.
const CUSTOM_STRATEGY: &str = "Custom";

/// The actions such a function decides a condition failure with, beside the rejection every
/// other answer is: the write is made AGAIN from a mapping of the handler's own, or the mutation
/// is DISCARDED and the field answers the row the table holds.
///
/// Read in whatever CASE the handler wrote its answer: these are the verdicts of the request
/// object's own handler, which the DynamoDB resolver reference writes in lower case, while a
/// resolver's `syncConfig` handler answers its own verdicts in upper case ([`versioned`]) — so
/// neither spelling of one verdict is taken for a different verdict.
const RETRY_ACTION: &str = "retry";
const DISCARD_ACTION: &str = "discard";

/// The members of the event such a handler is invoked with that are this handler's own: the
/// request object the resolver's request half returned, which is the mapping the handler rewrites
/// to retry the write, and the item the table holds NOW — both as the attribute values a request
/// object and a row carry, so a value read out of either can be written straight into the
/// mapping the handler answers with.
const REQUEST_MAPPING_MEMBER: &str = "requestMapping";
const CURRENT_VALUE_MEMBER: &str = "currentValue";

/// The members the mapping a retry is made from may be stated in: the mapping of its OWN the
/// handler answers beside its action, named either as the mapping to retry with or as the request
/// mapping it rewrote.
const RETRY_MAPPING_MEMBERS: &[&str] = &["retryMapping", REQUEST_MAPPING_MEMBER];

/// The members of a request object such a mapping RESTATES: the key the write addresses, the
/// values it writes, the change it makes and the condition it is refused on.
///
/// The `operation` is not among them — the write a retry makes is the write the resolver asked
/// for, made again — so a mapping naming a DIFFERENT one is no retry of this write at all
/// ([`redirected`]) rather than a member the retry reads.
const RESTATED_MEMBERS: &[&str] = &[
    KEY_MEMBER,
    ATTRIBUTE_VALUES_MEMBER,
    UPDATE_MEMBER,
    CONDITION_MEMBER,
];

/// The sentence AppSync states after the refusal it reports where handling that refusal met a
/// SECOND failure of its own, which a handler answering a retry that is no retry of this write
/// is.
const HANDLING_FAILED: &str = " An additional exception was encountered handling this exception.";

/// The status DynamoDB answers a write whose condition did not hold with, which the `httpError`
/// of that refusal's own class carries (`smithy_query(query="shape",
/// shape="ConditionalCheckFailedException",
/// model_path="services/service-com-amazonaws-dynamodb-dynamodb-20120810/smithy-model/com-amazonaws-dynamodb-dynamodb-20120810.json")`).
const CONDITION_FAILED_STATUS: u16 = 400;

/// Whether `refusal` is the one DynamoDB answers a write whose condition did not hold with.
pub(super) fn condition_failed(refusal: &Refused) -> bool {
    refusal.error_type == answered_error_type(CONDITION_FAILED)
}

/// What the write `write` came to after its condition did not hold: the result the key already
/// holds, where that result is the one the write asked for, and `refusal` itself where it is not.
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
    // An UPDATE describes its row as an expression rather than stating the result it asks for,
    // so there is nothing the row the key holds can be compared against and the refusal the
    // table answered is what the field reports.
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
        // A delete asks for the key to hold no item, so a key holding none is the result it
        // asked for however it came to be empty, and the refusal is absorbed. What the field
        // answers is what a delete that removed nothing answers: the values it replaced, of
        // which there are none.
        versioned::Write::Delete => {
            if absent {
                Ok(Json::Null)
            } else {
                Err(refusal)
            }
        }
        versioned::Write::Update => Err(refusal),
    }
}

/// What the conflict handler a write names made of a condition that did not hold.
pub(super) enum Verdict {
    /// Nothing is decided: the refusal the write already has is what the field reports, with
    /// the row the table holds — the one the handler was shown — carried beside its sentence,
    /// and `None` where the key holds none. The handler read that row to decide the failure, so
    /// the error reporting the failure it REJECTED reports it too, which is what lets the
    /// caller build the write it makes against the row as it now stands.
    Reject(Option<Json>),
    /// The mutation is DISCARDED, and the field answers this row — the one the table holds, or
    /// `null` where the key holds none.
    Discard(Json),
    /// The write is MADE AGAIN from this request object, the one the handler's mapping states.
    Retry(Json),
    /// The mapping the handler answered its retry with is no retry of THIS write: it names
    /// another item or another call ([`redirected`]). Nothing is made again, and the refusal the
    /// write already has is what the field reports — as the failure a second failure was met
    /// while handling ([`handling_failed`]).
    Redirected,
}

/// What the conflict handler the write names decides its failed condition with, or
/// [`Verdict::Reject`] where it names none.
///
/// The handler is shown the request object the write was built from and the item the table holds
/// now, beside the field's arguments, who is making the write and which resolver of which table
/// it is of ([`versioned::resolver_context`]) — everything its verdict can rest on, and
/// everything the mapping a retry is made from can be composed out of.
///
/// `requested` is the resolver's own request object.
pub(super) async fn handed(
    context: &PlaneContext,
    sync: &versioned::Syncing<'_>,
    region: &str,
    table: &str,
    requested: &Json,
) -> Result<Verdict, Refused> {
    let stated = requested.get(CONDITION_MEMBER);
    let Some(configured) = handler_arn(stated) else {
        return Ok(Verdict::Reject(None));
    };
    let Ok(addressed) = object(requested, KEY_MEMBER) else {
        return Ok(Verdict::Reject(None));
    };
    let key = wire_values(&addressed);
    let held = match stored(context, region, table, &key, consistently(stated)).await {
        Ok(held) => held,
        // The row the handler would be shown could not be read, so there is no failure to hand
        // it and the refusal the write already has is what the field reports.
        Err(_) => return Ok(Verdict::Reject(None)),
    };
    let mut event = JsonMap::new();
    event.insert(REQUEST_MAPPING_MEMBER.to_string(), wire_values(requested));
    event.insert(
        CURRENT_VALUE_MEMBER.to_string(),
        held.clone().unwrap_or(Json::Null),
    );
    event.insert(
        versioned::ARGUMENTS_MEMBER.to_string(),
        sync.arguments.clone(),
    );
    event.insert(
        versioned::RESOLVER_MEMBER.to_string(),
        versioned::resolver_context(sync, region, table),
    );
    event.insert(
        versioned::IDENTITY_MEMBER.to_string(),
        sync.identity.clone(),
    );
    let decision = versioned::invoked(context, Some(configured), &Json::Object(event)).await?;
    let action = decision
        .get(versioned::ACTION_MEMBER)
        .and_then(Json::as_str)
        .unwrap_or_default();
    // The row the table holds NOW, as the plain value a field answers, or `None` for a key
    // holding none — the tombstone a versioned delete left being such a key. It is what the
    // mutation answers where the handler DISCARDED it, and what the refusal carries where the
    // handler left it the refusal it has.
    let current = held
        .as_ref()
        .filter(|row| !versioned::tombstoned(row))
        .map(plain_value);
    // The mutation is dropped and the field resolves to the item the table holds; or the write is
    // made again from the mapping the handler stated ([`retried`]). Every other answer leaves the
    // write the refusal it has.
    if action.eq_ignore_ascii_case(DISCARD_ACTION) {
        return Ok(Verdict::Discard(current.unwrap_or(Json::Null)));
    }
    if action.eq_ignore_ascii_case(RETRY_ACTION) {
        let mapping = retry_mapping(&decision);
        if redirected(requested, mapping) {
            return Ok(Verdict::Redirected);
        }
        return Ok(Verdict::Retry(retried(requested, mapping)));
    }
    Ok(Verdict::Reject(current))
}

/// The mapping a retry is made from, as the handler stated it: the object it answered beside its
/// action ([`RETRY_MAPPING_MEMBERS`]), or the members it stated beside that action where it
/// answered no such object.
fn retry_mapping(decision: &Json) -> &Json {
    RETRY_MAPPING_MEMBERS
        .iter()
        .find_map(|member| decision.get(*member))
        .unwrap_or(decision)
}

/// Whether the mapping a retry would be made from names another ITEM or another CALL than the
/// write the resolver asked for, which a retry may not do: a retry is that same write made
/// again, so it addresses the same key and makes the same operation, and a mapping moving it to
/// another key or another operation is not performed at all.
///
/// A mapping saying nothing about either member names neither, so it is no redirection; one
/// RESTATING the key the write addresses names the same item, in whatever representation it
/// writes those values ([`plain_value`]), while one stating a key of other values — or none at
/// all — addresses another item. The operation is compared as the CALL each name stands for, so
/// a name this data source does not serve is no retry of the call that failed either.
fn redirected(requested: &Json, mapping: &Json) -> bool {
    let asked = requested.get(OPERATION_MEMBER).and_then(Json::as_str);
    if let Some(named) = mapping.get(OPERATION_MEMBER).and_then(Json::as_str) {
        let same = match (Call::named(named), asked.and_then(Call::named)) {
            (Some(named), Some(asked)) => named == asked,
            _ => Some(named) == asked,
        };
        if !same {
            return true;
        }
    }
    match mapping.get(KEY_MEMBER) {
        None => false,
        Some(restated) => {
            let addressed = requested.get(KEY_MEMBER).cloned().unwrap_or(Json::Null);
            !same_item(&addressed, restated, &[])
        }
    }
}

/// The refusal a condition failure is reported with where the retry its handler asked for was
/// NOT performed: the refusal the write already has, worded as the failure a second failure was
/// met while handling.
///
/// The sentence the TABLE answered opens it, then the clause naming the call that sentence came
/// from, then the one sentence AppSync states for the failure it met handling that one. Nothing
/// of the row is carried beside it: what the field reports is the condition failure itself rather
/// than a value to rebase onto, because no verdict was reached. A refusal no service documented
/// is reported as the sentence it already states, with that one sentence after it.
pub(super) fn handling_failed(refusal: &Refused) -> Refused {
    let stated = refusal
        .document
        .as_deref()
        .map(answered_message)
        .filter(|sentence| sentence != NOT_ANSWERED);
    let message = match stated {
        Some(sentence) => format!(
            "{sentence}{}{HANDLING_FAILED}",
            ::service_common::relayed_refusal::relay_detail_of(
                ::service_common::relayed_refusal::RelayedCall::once(
                    RELAYED_SERVICE,
                    CONDITION_FAILED_STATUS,
                ),
                &minted_request_id(),
            )
        ),
        None => format!("{}{HANDLING_FAILED}", refusal.message),
    };
    Refused {
        message,
        error_type: refusal.error_type.clone(),
        data: None,
        document: refusal.document.clone(),
    }
}

/// The request object the retried write is made from: the one the resolver returned, with every
/// member the handler's mapping restates ([`RESTATED_MEMBERS`]) replaced by what it states.
///
/// A member the mapping states as `null` is one the retry does NOT carry — which is how a handler
/// retries a write under no condition at all — and a member it says nothing about is the one the
/// resolver asked for.
fn retried(requested: &Json, mapping: &Json) -> Json {
    let mut restated = requested.as_object().cloned().unwrap_or_default();
    for member in RESTATED_MEMBERS {
        match mapping.get(*member) {
            None => {}
            Some(Json::Null) => {
                restated.remove(*member);
            }
            Some(value) => {
                restated.insert((*member).to_string(), value.clone());
            }
        }
    }
    Json::Object(restated)
}

/// The function that decides this write's failed condition, or `None` where the `condition` the
/// request stated names none.
///
/// The handler is the condition's own: only the strategy that decides the failure with a function
/// the caller supplies ([`CUSTOM_STRATEGY`]) names one, and that function is the
/// [`LAMBDA_ARN_MEMBER`] it names beside it. Nothing of the resolver's `syncConfig` is read here:
/// the handler that configuration names decides a conflict between the row a write was built
/// from and the row the table holds ([`versioned`]), which is a different thing from the grounds
/// a request stated its own write was to be refused on.
fn handler_arn(stated: Option<&Json>) -> Option<&str> {
    stated
        .and_then(|condition| condition.get(CONDITIONAL_CHECK_FAILED_HANDLER_MEMBER))
        .filter(|handler| {
            handler
                .get(STRATEGY_MEMBER)
                .and_then(Json::as_str)
                .is_some_and(|strategy| strategy.eq_ignore_ascii_case(CUSTOM_STRATEGY))
        })
        .and_then(|handler| handler.get(LAMBDA_ARN_MEMBER))
        .and_then(Json::as_str)
        .map(str::trim)
        .filter(|arn| !arn.is_empty())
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

    /// RULE: a retry is the write the resolver asked for MADE AGAIN, so the mapping a handler
    /// answers it with may restate what that write carries and not which write it is: a mapping
    /// naming another key, or another operation, is a redirection and is not performed. The rows
    /// span what a mapping can state about either member — nothing, the same value in either
    /// representation, another value, no value at all, and a name no call stands for — and the
    /// mapping is read under each of the members a handler may answer it in.
    #[test]
    fn a_mapping_naming_another_item_or_another_call_is_a_redirection() {
        let requested = json!({
            OPERATION_MEMBER: "PutItem",
            KEY_MEMBER: {"id": {"S": "a"}},
            ATTRIBUTE_VALUES_MEMBER: {"label": {"S": "owner"}},
        });
        // (case, what the handler answered, whether that mapping redirects the write)
        let rows: &[(&str, Json, bool)] = &[
            (
                "a mapping restating neither member",
                json!({"action": "retry", "retryMapping": {CONDITION_MEMBER: Json::Null}}),
                false,
            ),
            (
                "a mapping restating the same key",
                json!({"action": "retry", "retryMapping": {KEY_MEMBER: {"id": {"S": "a"}}}}),
                false,
            ),
            (
                "a mapping naming another key",
                json!({"action": "retry", "retryMapping": {KEY_MEMBER: {"id": {"S": "b"}}}}),
                true,
            ),
            (
                "a mapping naming another key attribute",
                json!({"action": "retry", "retryMapping": {KEY_MEMBER: {"other": {"S": "a"}}}}),
                true,
            ),
            (
                "a mapping carrying no key at all",
                json!({"action": "retry", "retryMapping": {KEY_MEMBER: Json::Null}}),
                true,
            ),
            (
                "a mapping restating the same operation",
                json!({"action": "retry", "retryMapping": {OPERATION_MEMBER: "PutItem"}}),
                false,
            ),
            (
                "a mapping naming another operation",
                json!({"action": "retry", "retryMapping": {OPERATION_MEMBER: "DeleteItem"}}),
                true,
            ),
            (
                "a mapping naming an operation no call stands for",
                json!({"action": "retry", "retryMapping": {OPERATION_MEMBER: "PutItems"}}),
                true,
            ),
            (
                "a mapping stating its members beside the action",
                json!({"action": "retry", KEY_MEMBER: {"id": {"S": "b"}}}),
                true,
            ),
            (
                "a mapping answered as the request mapping it rewrote",
                json!({"action": "retry", REQUEST_MAPPING_MEMBER: {OPERATION_MEMBER: "UpdateItem"}}),
                true,
            ),
        ];
        for (case, decision, want) in rows {
            let mapping = retry_mapping(decision);
            let moved = redirected(&requested, mapping);
            assert_eq!(
                moved, *want,
                "case {case:?}: expected the mapping to redirect {want:?}, got {moved:?}"
            );
        }
    }

    /// RULE: the key a mapping restates names the same item whatever representation it writes
    /// those values in, so such a mapping is applied rather than refused.
    #[test]
    fn a_key_restated_in_another_representation_is_the_same_item() {
        let requested = json!({
            OPERATION_MEMBER: "UpdateItem",
            KEY_MEMBER: {"id": {"S": "a"}, "at": {"N": 7}},
        });
        let mapping = json!({KEY_MEMBER: {"id": {"S": "a"}, "at": {"N": "7"}}});
        let moved = redirected(&requested, &mapping);
        assert!(
            !moved,
            "case \"a number the mapping writes as the number it is\": expected the same item, \
             got a redirection"
        );
        let retried = retried(&requested, &mapping);
        assert_eq!(
            retried[KEY_MEMBER], mapping[KEY_MEMBER],
            "case \"a number the mapping writes as the number it is\": expected the retry to \
             address the key the mapping states, got {retried}"
        );
    }
}
