// SPDX-License-Identifier: CC0-1.0

//! What a suite in this crate reads off a QUEUE call an API Gateway stage placed: the
//! document Amazon SQS answered it in.
//!
//! That api serves the legacy AWS Query request form — an `application/x-www-form-urlencoded`
//! body whose `Action` field names the operation, which is why an integration to a queue
//! carries a request template that renders it — and answers it in the serialization the
//! caller ASKED for. An API Gateway integration asks for `application/json`, the media type
//! it assumes for an integration request, so the document a stage forwards is the query
//! envelope carried as JSON: `{"{Action}Response":{"{Action}Result":…,"ResponseMetadata":…}}`
//! for a call it served and `{"Error":{"Type":…,"Code":…,"Message":…},"RequestId":…}` for one
//! it refused.
//!
//! The suites that drive such a stage read that document, and the reading lives here ONCE
//! because a suite that writes its own drifts from the others: one that reads a different
//! member asserts something slightly different from the suite beside it. A suite driving the
//! queue api DIRECTLY as an old SDK does — which asks for nothing in particular and is
//! answered that form's own XML — reads it with [`crate::query_wire`]'s element readers
//! instead.

use serde_json::Value;

/// The document `answered` carries, parsed — the step the stage's own caller takes.
///
/// Panics quoting the whole answer when the body is not a JSON document, because an answer a
/// suite cannot read is one it can assert nothing about.
pub(crate) fn document(case: &str, answered: &str) -> Value {
    serde_json::from_str(answered).unwrap_or_else(|why| {
        panic!("case {case:?}: the answer must be the queue api's document ({why}): {answered}")
    })
}

/// The `(Type, Code, Message)` a refused call's document states: the fault side, the class a
/// client branches on and the sentence it shows.
pub(crate) fn refusal(case: &str, answered: &str) -> (String, String, String) {
    let document = document(case, answered);
    let stated = |member: &str| {
        document["Error"][member]
            .as_str()
            .unwrap_or_default()
            .to_string()
    };
    (stated("Type"), stated("Code"), stated("Message"))
}
