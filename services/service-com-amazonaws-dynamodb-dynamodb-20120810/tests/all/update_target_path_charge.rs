// SPDX-License-Identifier: CC0-1.0

//! What the TARGET PATH of a `SET` costs the item-size accounting, read off the boundary of
//! the largest operand one `UpdateItem` accepts.
//!
//! RULE under test: a document element's ADDRESS is charged exactly once. A map entry is
//! addressed by a NAME the document stores, so the item the write leaves carries those bytes
//! ("Lists and maps: 3 bytes of overhead, plus the size of each element or key-value pair",
//! Developer Guide, "Item sizes and formats"); a list element is addressed by a POSITION the
//! document stores nothing of, so the index the request names is charged as part of what that
//! request ASKS for — the same place a `REMOVE`'s path is charged. So an assignment reaching
//! into a one-element list and one reaching into a one-entry map keyed by one character
//! accept an operand the same number of bytes shorter than a plain assignment does, and an
//! index spelled in two digits costs one byte more than the same assignment into a
//! single-digit position of the same list.
//!
//! The absolute boundary of a plain single-assignment update is the item ceiling's own
//! accounting and is not this suite's rule (`request_shape_validation_classes.rs` reads the
//! per-clause frames off the same baseline); what is asserted here are the DIFFERENCES from
//! it, which no part of that accounting moves.
//!
//! Every number below is measured: each row bisects the largest operand its expression
//! accepts and the assertions compare those boundaries, so a row that happens to be wrong by
//! a byte fails with both numbers in its message.

use serde_json::{json, Value};

use crate::emulator::{call, emulator, message, ok};
use crate::table_items::create_active_table;

/// The table every probe writes to, keyed by a one-character partition key so the part of
/// the item no clause addresses is as small as it can be.
const SIZED: &str = "TargetPathCharge";

/// The alphabet the probes draw their partition keys from, each key ONE character long so
/// every probe's item carries the same key bytes.
///
/// A probe gets a key of its own: an item this size is hundreds of the write units one
/// partition may take in a second, and each boundary is read off a couple of dozen probes.
const PROBE_KEYS: &str = "abcdefghijklmnopqrstuvwxyz0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ";

/// The bracket every boundary below falls in — the documented 400 KB item ceiling less the
/// few dozen bytes an update's own accounting charges.
const BRACKET: (usize, usize) = (409_400, 409_650);

/// The probes of one boundary measurement.
struct Prober<'r> {
    router: &'r smithy_server_runtime::MultiServiceRouter,
    taken: usize,
}

impl Prober<'_> {
    /// A key no earlier probe wrote to.
    fn key(&mut self) -> String {
        let at = self.taken;
        self.taken += 1;
        PROBE_KEYS
            .chars()
            .nth(at)
            .expect("the boundaries here are read off fewer probes than this alphabet has keys")
            .to_string()
    }

    /// One probe: `seed` applied to a fresh key, then `expression` with an operand of
    /// `length` bytes.
    async fn probe(
        &mut self,
        seed: Option<&Value>,
        expression: &str,
        length: usize,
    ) -> (u16, Value) {
        let key = self.key();
        if let Some(seed) = seed {
            let mut seeding = seed.clone();
            seeding["TableName"] = json!(SIZED);
            seeding["Key"] = json!({"pk": {"S": key.clone()}});
            ok(self.router, "UpdateItem", seeding).await;
        }
        call(
            self.router,
            "UpdateItem",
            json!({"TableName": SIZED, "Key": {"pk": {"S": key}},
                   "UpdateExpression": expression,
                   "ExpressionAttributeValues": {":v": {"S": "x".repeat(length)}}}),
        )
        .await
    }

    /// The largest operand `expression` accepts over the state `seed` leaves, bisected
    /// inside [`BRACKET`].
    async fn largest_accepted(&mut self, seed: Option<&Value>, expression: &str) -> usize {
        let (mut low, mut high) = BRACKET;
        while low < high {
            let at = low + (high - low).div_ceil(2);
            let (status, _) = self.probe(seed, expression, at).await;
            if status == 200 {
                low = at;
            } else {
                high = at - 1;
            }
        }
        low
    }
}

/// An update that seeds the attribute `name` with `value` before the probe runs.
fn seed(name: &str, value: Value) -> Value {
    json!({"UpdateExpression": format!("SET {name} = :seed"),
           "ExpressionAttributeValues": {":seed": value}})
}

/// A list of `elements` one-character strings, the container a row's indexed assignment
/// writes into.
fn list_of(elements: usize) -> Value {
    json!({"L": (0..elements).map(|_| json!({"S": "a"})).collect::<Vec<Value>>()})
}

/// RULE: an assignment whose target reaches INSIDE an attribute accepts a shorter operand
/// than a plain one by the bytes the container it writes into costs plus the bytes that
/// ADDRESS the element — the map entry's name, charged in the item, and the list index,
/// charged in the request — so a one-element list and a one-entry map keyed by one character
/// move the boundary by the same amount.
#[tokio::test]
async fn an_assignment_into_a_document_is_charged_the_address_of_the_element_it_writes() {
    let router = emulator();
    create_active_table(&router, SIZED, &[("pk", "HASH", "S")]).await;
    let mut prober = Prober {
        router: &router,
        taken: 0,
    };

    // The baseline: one assignment of a whole attribute, nothing beside it.
    let plain = prober.largest_accepted(None, "SET v = :v").await;
    assert!(
        (BRACKET.0..BRACKET.1).contains(&plain),
        "case \"a plain assignment\": expected a boundary inside the bracket, got {plain}"
    );

    // How far under the baseline each target sits: three bytes of document overhead, one
    // byte for the element, and the one byte that addresses it.
    const INSIDE_A_DOCUMENT: usize = 5;

    let one_element = seed("v", list_of(1));
    let one_entry = seed("m", json!({"M": {"x": {"S": "a"}}}));
    let rows: [(&str, &Value, &str); 2] = [
        (
            "an element of a one-element list",
            &one_element,
            "SET v[0] = :v",
        ),
        (
            "an entry of a one-entry map keyed by one character",
            &one_entry,
            "SET m.x = :v",
        ),
    ];
    for (case, seeded, expression) in rows {
        let measured = prober.largest_accepted(Some(seeded), expression).await;
        assert_eq!(
            plain - measured,
            INSIDE_A_DOCUMENT,
            "case {case:?}: expected a boundary {INSIDE_A_DOCUMENT} bytes under the plain \
             assignment's {plain}, got {measured}"
        );
    }

    // The boundary is a BOUND: the operand at it is stored, and one byte more is refused
    // with the sentence the update path states for the item-size quota.
    let (status, body) = prober.probe(Some(&one_element), "SET v[0] = :v", plain - INSIDE_A_DOCUMENT).await;
    assert_eq!(
        status, 200,
        "case \"the measured boundary\": it must be accepted, got {status} with {body}"
    );
    let (status, body) = prober
        .probe(
            Some(&one_element),
            "SET v[0] = :v",
            plain - INSIDE_A_DOCUMENT + 1,
        )
        .await;
    assert_eq!(
        (status, message(&body).as_str()),
        (
            400,
            "Item size to update has exceeded the maximum allowed size"
        ),
        "case \"one byte past the measured boundary\": expected the update-path ceiling \
         sentence, got {status} with {body}"
    );
}

/// RULE, on the part of it only an index carries: the index is charged the bytes it is
/// SPELLED in, so two assignments into the SAME list — one at a single-digit position and
/// one at a two-digit position, both leaving an item of exactly the same bytes — differ by
/// the one digit between them.
#[tokio::test]
async fn an_index_is_charged_the_digits_it_is_spelled_in() {
    let router = emulator();
    create_active_table(&router, SIZED, &[("pk", "HASH", "S")]).await;
    let mut prober = Prober {
        router: &router,
        taken: 0,
    };

    // Eleven elements, so both positions below are inside the list and the item the write
    // leaves holds the same elements either way.
    let eleven = seed("v", list_of(11));
    let single_digit = prober
        .largest_accepted(Some(&eleven), "SET v[9] = :v")
        .await;
    let two_digits = prober
        .largest_accepted(Some(&eleven), "SET v[10] = :v")
        .await;
    assert_eq!(
        single_digit - two_digits,
        1,
        "case \"a two-digit index\": the digit it is spelled with is what it costs beside \
         the single-digit position's {single_digit}, got {two_digits}"
    );
}
