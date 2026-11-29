// SPDX-License-Identifier: CC0-1.0

//! The segment document a READER is answered with: how a stored document is
//! read and rendered again, and what that rendering keeps.
//!
//! A `Segment` is "a segment from a trace that has been ingested by the X-Ray
//! service", and its document "can be compiled from documents uploaded with
//! `PutTraceSegments`"
//! (`smithy_query(query="shape",shape="com.amazonaws.xray#Segment")`). So what a
//! reader answers with is not the bytes a producer happened to frame its upload
//! as: it is this service's own rendering of the entity it took in.
//! `PutTraceSegments` keeps the uploaded text on the record
//! (`crate::state::parse_segment_document`) and every reader that reports a
//! segment (`BatchGetTraces$Segment$Document`,
//! `ListRetrievedTraces$Span$Document`) renders it through this module.
//!
//! What the rendering KEEPS is everything the upload said: every member of every
//! entity, with the value it carried. Nothing is re-authored — no member is added
//! or dropped, no value is replaced by one the service computed, and in
//! particular no instant the caller recorded is replaced by the service's own
//! clock — so a client that reads a segment back finds the values it sent, and
//! every latency and ordering computation over a replayed or backdated segment
//! still holds.
//!
//! What it does NOT keep is how the upload was FRAMED, because the framing is
//! the reader's own:
//!
//! * the insignificant whitespace between an upload's tokens is gone: a
//!   reader's document carries none;
//! * an entity names the members a reader leads with in the order
//!   [`ENTITY_MEMBER_ORDER`] gives, and an `http` block likewise
//!   ([`HTTP_MEMBER_ORDER`], [`HTTP_REQUEST_MEMBER_ORDER`]); a member no such
//!   order names keeps the place the upload gave it, which is why this crate
//!   declares `serde_json`'s `preserve_order` feature in its own manifest — with
//!   the feature off a JSON object is held as a SORTED map, and those members
//!   would come back in an order neither this service nor any client chose; and
//! * an instant is spelled as the DOUBLE it is rather than as the upload spelled
//!   it ([`service_common::validation_message::float_value_text`], the one
//!   spelling this tree gives a floating-point value a service writes out), so a
//!   whole second uploaded as `1700000123` is reported as `1.700000123E9` and one
//!   uploaded as `1.0E3` as `1000.0`. A number that is no instant is reported as
//!   the kind it is: an integer as an integer, so an HTTP status stays `200`.
//!
//! The model constrains `SegmentDocument` only by `@length`, so the orders and
//! the spelling above come from the recorded answers of these reads. What those
//! answers SHOW is a top-level segment: its leading members in
//! [`ENTITY_MEMBER_ORDER`]'s order, its `http` block and its `http.request`
//! block in theirs, no whitespace, and an instant uploaded as whole seconds
//! answered exponentially. What is INFERRED from that, because one answer cannot
//! show it, is that the same holds for an entity nested inside a document, that
//! a member no order names keeps the place the upload gave it, and that a number
//! outside an instant keeps its kind — so a later recording that contradicts one
//! of those changes the constants here and nothing else.
//!
//! Rendering walks a document's own nesting, which is bounded twice over: a
//! document nested deeper than [`super::MAX_SUBSEGMENT_DEPTH`] is refused where
//! it is accepted, and `serde_json` refuses nesting past its own recursion limit
//! before a value is built at all — and past [`MAX_RENDER_DEPTH`] this walk stops
//! recursing and writes what is left compactly, so neither the walk nor the
//! answer depends on a depth a caller is free to choose.

/// The members a reader LEADS an entity's document with, in this order.
///
/// What the recorded answers of these reads show for a top-level segment: an
/// entity is reported with its `id`, its `name`, the instant it started, the
/// trace it belongs to and the instant it ended, then the `http` block and then
/// the annotations. Every other member of the segment document schema keeps the
/// place the uploaded document gave it, which the recording cannot show (it
/// carried no other member) and is this module's inference from it.
pub const ENTITY_MEMBER_ORDER: [&str; 7] = [
    "id",
    "name",
    "start_time",
    "trace_id",
    "end_time",
    "http",
    "annotations",
];

/// The members a reader leads an entity's `http` block with: the request it
/// describes before the response to it.
pub const HTTP_MEMBER_ORDER: [&str; 2] = ["request", "response"];

/// The members a reader leads an `http.request` block with: the URL that was
/// addressed before the method it was addressed with.
pub const HTTP_REQUEST_MEMBER_ORDER: [&str; 2] = ["url", "method"];

/// The members of an entity that carry an INSTANT, which is reported as the
/// double it is whatever the upload spelled it as.
///
/// "`start_time` - Time the segment or subsegment was created, in floating point
/// seconds in epoch time" and "`end_time` - Time the segment or subsegment was
/// closed", both of the `PutTraceSegments` documentation's required fields.
pub const ENTITY_INSTANT_MEMBERS: [&str; 2] = ["start_time", "end_time"];

/// How deep a rendering recurses before it writes what is left compactly.
///
/// Deeper than any value this walk can be handed, so no document a reader
/// answers for is half rendered: every value it walks was built by `serde_json`,
/// which refuses nesting past its own recursion limit before a value exists at
/// all, and assembly inserts at most one such value inside another before the
/// result is read again ([`super::assembly`]) — this is well past twice that
/// limit. The bound stays explicit all the same, so the walk cannot recurse on a
/// depth a caller chooses; past it a value is written compactly, which is the
/// framing every rendering here uses anyway.
pub const MAX_RENDER_DEPTH: usize = 512;

/// One stored document, read as the value a reader renders from, or `None` for
/// text that is not JSON.
///
/// Every stored document parsed at ingest, so a stored one is always read back;
/// a reader still has the `None` branch so no answer depends on that holding.
pub fn read_document(document: &str) -> Option<serde_json::Value> {
    serde_json::from_str(document).ok()
}

/// `value` as the document text a reader is answered with — the entity it
/// carries, rendered as the module docs describe.
pub fn rendered_document(value: &serde_json::Value) -> String {
    render(value, Member::Entity, MAX_RENDER_DEPTH)
}

/// What a value being rendered IS, which is what decides how it is written: the
/// order its members are named in, and whether a number is an instant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Member {
    /// A segment or subsegment.
    Entity,
    /// An entity's `http` block.
    Http,
    /// An `http.request` block.
    HttpRequest,
    /// An entity's `subsegments` list, whose elements are entities.
    Subsegments,
    /// An instant, in floating point seconds in epoch time.
    Instant,
    /// Anything else, which carries no order and no spelling of this service's.
    Plain,
}

impl Member {
    /// The order the members of a value of this kind are led with.
    fn order(self) -> &'static [&'static str] {
        match self {
            Self::Entity => &ENTITY_MEMBER_ORDER,
            Self::Http => &HTTP_MEMBER_ORDER,
            Self::HttpRequest => &HTTP_REQUEST_MEMBER_ORDER,
            _ => &[],
        }
    }

    /// What the member `name` of a value of this kind is.
    fn member(self, name: &str) -> Self {
        match self {
            Self::Entity if ENTITY_INSTANT_MEMBERS.contains(&name) => Self::Instant,
            Self::Entity if name == "http" => Self::Http,
            Self::Entity if name == "subsegments" => Self::Subsegments,
            Self::Http if name == "request" => Self::HttpRequest,
            _ => Self::Plain,
        }
    }

    /// What an ELEMENT of a value of this kind is.
    fn element(self) -> Self {
        match self {
            Self::Subsegments => Self::Entity,
            _ => Self::Plain,
        }
    }
}

/// `value` as a reader reports it, knowing what it is and how much nesting is
/// left to walk.
fn render(value: &serde_json::Value, kind: Member, depth: usize) -> String {
    match value {
        serde_json::Value::Number(number) => number_text(number, kind == Member::Instant),
        serde_json::Value::Object(members) if depth > 0 => {
            let written: Vec<String> = ordered(members, kind)
                .into_iter()
                .map(|(name, member)| {
                    format!(
                        "{}:{}",
                        serde_json::Value::String(name.to_string()),
                        render(member, kind.member(name), depth - 1)
                    )
                })
                .collect();
            format!("{{{}}}", written.join(","))
        }
        serde_json::Value::Array(items) if depth > 0 => {
            let element = kind.element();
            let written: Vec<String> = items
                .iter()
                .map(|item| render(item, element, depth - 1))
                .collect();
            format!("[{}]", written.join(","))
        }
        // A string, a boolean, a null — and anything left past the depth this
        // walk recurses to, which `serde_json` writes compactly, the one framing
        // every rendering above also uses.
        other => other.to_string(),
    }
}

/// The members of `object`, in the order a reader names them: the ones the kind
/// leads with, in that order, and then every other member where the document
/// named it.
fn ordered(
    object: &serde_json::Map<String, serde_json::Value>,
    kind: Member,
) -> Vec<(&str, &serde_json::Value)> {
    let order = kind.order();
    let mut members: Vec<(&str, &serde_json::Value)> = order
        .iter()
        .filter_map(|name| object.get_key_value(*name))
        .map(|(name, value)| (name.as_str(), value))
        .collect();
    members.extend(
        object
            .iter()
            .filter(|(name, _)| !order.contains(&name.as_str()))
            .map(|(name, value)| (name.as_str(), value)),
    );
    members
}

/// `number` as a reader spells it: an instant as the double it is, and every
/// other number as the kind it is — an integer as an integer, a fraction as a
/// double.
///
/// The double spelling is the ONE rendering this tree already gives a
/// floating-point value a service writes out
/// ([`service_common::validation_message::float_value_text`]): the shortest
/// digits that round-trip the value, decimal between a thousandth and ten
/// million and exponential outside that band, with a fraction digit either way.
/// What the recorded answers of these reads show for an instant is that
/// spelling — epoch seconds, far above the band, come back as `1.700000123E9`.
fn number_text(number: &serde_json::Number, instant: bool) -> String {
    let double = instant || (number.as_i64().is_none() && number.as_u64().is_none());
    match number.as_f64() {
        Some(value) if double => {
            service_common::validation_message::float_value_text(value)
        }
        // An integer, or a number no double can carry, which a document read
        // from JSON holds only under `serde_json`'s arbitrary-precision feature
        // — off here, so this is its own text either way.
        _ => number.to_string(),
    }
}

#[cfg(test)]
mod tests {
    /// A document rendered again carries every member of every entity, with the
    /// value it carried: the members a reader leads with first, in the order it
    /// leads with them, and every other member where the document named it. Each
    /// row is a different shape of document.
    #[test]
    fn a_rendered_document_carries_every_member_with_the_value_it_carried() {
        let rows: [(&str, &str, &str); 6] = [
            (
                "the member order the segment documentation shows",
                r#"{"trace_id":"1-581cf771-a006649127e371903a2de979","id":"70de5b6f19ff9a0a","start_time":1478293361.271,"end_time":1478293361.449,"name":"svc"}"#,
                r#"{"id":"70de5b6f19ff9a0a","name":"svc","start_time":1.478293361271E9,"trace_id":"1-581cf771-a006649127e371903a2de979","end_time":1.478293361449E9}"#,
            ),
            (
                "the same members, named in another order",
                r#"{"name":"svc","id":"70de5b6f19ff9a0a","trace_id":"1-581cf771-a006649127e371903a2de979","start_time":1478293361.271,"end_time":1478293361.449}"#,
                r#"{"id":"70de5b6f19ff9a0a","name":"svc","start_time":1.478293361271E9,"trace_id":"1-581cf771-a006649127e371903a2de979","end_time":1.478293361449E9}"#,
            ),
            (
                "an http block and an annotation, each a nested object of its own",
                r#"{"id":"1111111111111111","name":"svc","start_time":100.5,"trace_id":"1-581cf771-a006649127e371903a2de979","end_time":100.75,"http":{"response":{"status":200},"request":{"method":"GET","url":"http://localhost/"}},"annotations":{"order_id":"o-1001","retries":2,"paid":true}}"#,
                r#"{"id":"1111111111111111","name":"svc","start_time":100.5,"trace_id":"1-581cf771-a006649127e371903a2de979","end_time":100.75,"http":{"request":{"url":"http://localhost/","method":"GET"},"response":{"status":200}},"annotations":{"order_id":"o-1001","retries":2,"paid":true}}"#,
            ),
            (
                "an in-progress segment, which carries no end_time",
                r#"{"id":"2222222222222222","name":"svc","trace_id":"1-581cf771-a006649127e371903a2de979","start_time":100.5,"in_progress":true}"#,
                r#"{"id":"2222222222222222","name":"svc","start_time":100.5,"trace_id":"1-581cf771-a006649127e371903a2de979","in_progress":true}"#,
            ),
            (
                "a segment carrying subsegments, lists and a null",
                r#"{"id":"3333333333333333","name":"svc","trace_id":"1-581cf771-a006649127e371903a2de979","start_time":100.0,"end_time":101.0,"subsegments":[{"name":"inner","id":"4444444444444444","start_time":100.1,"end_time":100.2,"namespace":"remote"}],"metadata":{"notes":["a","b"],"missing":null}}"#,
                r#"{"id":"3333333333333333","name":"svc","start_time":100.0,"trace_id":"1-581cf771-a006649127e371903a2de979","end_time":101.0,"subsegments":[{"id":"4444444444444444","name":"inner","start_time":100.1,"end_time":100.2,"namespace":"remote"}],"metadata":{"notes":["a","b"],"missing":null}}"#,
            ),
            (
                "a whole second, a negative number and text needing escapes",
                "{\"id\":\"5555555555555555\",\"name\":\"svc \\\"quoted\\\"\\n\",\"trace_id\":\"1-581cf771-a006649127e371903a2de979\",\"start_time\":1793915525,\"end_time\":1793915527.0,\"annotations\":{\"offset\":-1.5,\"zone\":\"eu-west-1é\"}}",
                "{\"id\":\"5555555555555555\",\"name\":\"svc \\\"quoted\\\"\\n\",\"start_time\":1.793915525E9,\"trace_id\":\"1-581cf771-a006649127e371903a2de979\",\"end_time\":1.793915527E9,\"annotations\":{\"offset\":-1.5,\"zone\":\"eu-west-1é\"}}",
            ),
        ];
        for (case, uploaded, expected) in rows {
            let rendered = super::read_document(uploaded)
                .as_ref()
                .map(super::rendered_document)
                .expect("the document is well formed");
            assert_eq!(
                rendered, expected,
                "case {case:?}: expected {expected}, got {rendered}"
            );
            let again = super::read_document(&rendered)
                .as_ref()
                .map(super::rendered_document)
                .unwrap_or_default();
            assert_eq!(
                again, rendered,
                "case {case:?}: rendering an answered document again must not move it, got {again}"
            );
        }
    }

    /// How a reader spells the INSTANTS of a document: the shortest digits that
    /// read back as the same value, decimally in the middle of the range and
    /// exponentially outside it, with a fraction digit either way, whatever the
    /// upload spelled them as. Each row records one magnitude, including both
    /// ends of the decimal range and one magnitude past each end.
    #[test]
    fn the_instants_of_a_document_are_spelled_as_the_doubles_they_are() {
        let rows: [(&str, &str, &str); 10] = [
            ("an epoch second, uploaded as an integer", "1793915525", "1.793915525E9"),
            (
                "an epoch second with a fraction",
                "1480615200.01",
                "1.48061520001E9",
            ),
            ("one magnitude above the decimal range", "1.0E7", "1.0E7"),
            (
                "the largest magnitude still spelled decimally",
                "9999999",
                "9999999.0",
            ),
            ("a whole second", "1.0E3", "1000.0"),
            ("a tenth of a second", "0.1", "0.1"),
            (
                "the smallest magnitude still spelled decimally",
                "0.001",
                "0.001",
            ),
            ("one magnitude below the decimal range", "0.0001", "1.0E-4"),
            ("three quarters of a millisecond", "0.00075", "7.5E-4"),
            ("the epoch itself", "0", "0.0"),
        ];
        for (case, uploaded, expected) in rows {
            let document = format!(
                r#"{{"id":"1111111111111111","name":"svc","trace_id":"1-581cf771-a006649127e371903a2de979","start_time":{uploaded},"end_time":{uploaded}}}"#
            );
            let rendered = super::read_document(&document)
                .as_ref()
                .map(super::rendered_document)
                .expect("the document is well formed");
            let wanted = format!(
                r#"{{"id":"1111111111111111","name":"svc","start_time":{expected},"trace_id":"1-581cf771-a006649127e371903a2de979","end_time":{expected}}}"#
            );
            assert_eq!(
                rendered, wanted,
                "case {case:?}: expected {wanted}, got {rendered}"
            );
        }
    }

    /// A document nested as deep as the ingest path accepts is rendered at EVERY
    /// level: the innermost entity's members are led in a reader's own order and
    /// its instants spelled as doubles, exactly as the outermost entity's are.
    #[test]
    fn every_level_of_a_maximally_nested_document_is_rendered() {
        // One more level than a submitted document may nest
        // (`MAX_SUBSEGMENT_DEPTH`), so the case sits past the deepest document
        // this service takes in rather than at it.
        let levels = crate::state::MAX_SUBSEGMENT_DEPTH + 1;
        let trace = "1-581cf771-a006649127e371903a2de979";
        let mut uploaded = String::new();
        let mut expected = String::new();
        for level in (0..levels).rev() {
            let id = format!("{level:016x}");
            let carried = if uploaded.is_empty() {
                String::new()
            } else {
                format!(r#","subsegments":[{uploaded}]"#)
            };
            uploaded = format!(
                r#"{{"trace_id":"{trace}","id":"{id}","name":"n{level}","start_time":1700000123,"end_time":1700000125{carried}}}"#
            );
            let carried = if expected.is_empty() {
                String::new()
            } else {
                format!(r#","subsegments":[{expected}]"#)
            };
            expected = format!(
                r#"{{"id":"{id}","name":"n{level}","start_time":1.700000123E9,"trace_id":"{trace}","end_time":1.700000125E9{carried}}}"#
            );
        }

        let rendered = super::read_document(&uploaded)
            .as_ref()
            .map(super::rendered_document)
            .expect("the document is well formed");
        assert_eq!(
            rendered, expected,
            "a document nested {levels} levels deep must be rendered at every level, got {rendered}"
        );
    }

    /// Text that is no document is read as none, so a reader answers the bytes
    /// it holds rather than text no client can parse.
    #[test]
    fn text_that_is_not_json_is_read_as_no_document() {
        assert!(
            super::read_document("{\"trace_id\": ").is_none(),
            "unparseable text must be read as no document"
        );
    }
}
