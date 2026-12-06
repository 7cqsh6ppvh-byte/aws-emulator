// SPDX-License-Identifier: CC0-1.0

//! How a service states the framework's boundary refusal of a request.
//!
//! The framework hands a service the refusal STRUCTURALLY — `Refusal::Invalid` holding
//! one [`Violation`] per constraint the request broke — and lets the service choose the
//! words, because no model records them. [`aws_validation_refusal`] is the wording AWS
//! itself uses, so a service only has to delegate to it.
//!
//! One thing AWS words differently from the framework is how a `@pattern` requirement
//! is quoted, and that rendering is NOT implemented here: it is
//! [`crate::validation::unanchored`], this crate's staged home for it, which every service
//! carrying its own inlined copy is to migrate onto. This module only decides WHICH
//! violations get restated and in what envelope. The envelope itself, the member paths and
//! every other requirement are the framework's, so nothing about them can drift per crate.
//!
//! A service whose recordings show the other of the two renderings that home offers
//! ([`crate::validation::unanchored_grouping_alternation`], which keeps a top-level
//! alternation grouped) delegates to [`aws_validation_refusal_with`] and passes it: the
//! rendering is the only thing a service chooses here.
//!
//! Not every service answers that envelope at all. One whose model declares no
//! `ValidationException`, and whose recordings show an error OF ITS OWN for a value one of
//! its `@pattern`s does not admit, states that one: [`parameter_pattern_refusal`] over the
//! sentence [`parameter_pattern_mismatch`], naming the parameter and the pattern its value
//! had to match. There too the service chooses only its error code, which of its patterns it
//! states that way, and the rendering of the expression — the sentence stays here.
//!
//! A service that refuses a parameter value that way for EVERY constraint class, and not for
//! `@pattern` alone, states the same sentence over the requirement the value broke:
//! [`parameter_value_mismatch`] (or [`parameters_value_mismatch`], for a requirement that
//! holds over several members together) over one of the requirement clauses
//! [`must_match_pattern`], [`pattern_requirement_unstated`], [`must_be_at_most`],
//! [`must_be_at_least`] and [`must_be_one_of`], with the parameter named as the API spells it
//! ([`api_parameter_path`]) rather than as the framework's walk does. Which clause a class
//! takes, and which refusals are stated this way at all, is the service's; the sentences and
//! the spelling stay here.
//!
//! The rendering rule is framework-level — it belongs in
//! `vendor/smithy-schema-server/src/constraints.rs`'s `Violation::requirement`, which a fix
//! may not change from here; once it learns this, delete this module and every
//! `override_refusal` that delegates to it.
//!
//! One refusal does NOT come from that envelope at all: a member modelled as a MAP is
//! validated against the operation's input as a JSON OBJECT, so a map over its `@length`
//! maximum is a schema finding about the object's property count rather than a clause
//! about a member's length. [`property_count_refusal`] states that one, for a service
//! whose recordings show it, and is asked before the envelope.
//!
//! [`too_many_properties`], [`missing_required_properties`], [`instance_type_mismatch`],
//! [`array_too_short`], [`array_too_long`], [`array_contains_duplicates`],
//! [`pattern_mismatch`],
//! [`string_too_long`], [`string_too_short`], [`numeric_above_maximum`],
//! [`numeric_below_minimum`] and [`enum_value_not_found`] are the SENTENCES that layer states
//! for the constraint classes it reports on a member it read from the request BODY,
//! [`instance_matched_not_exactly_one_schema`] the one it states for a member validated
//! against a CHOICE of schemas that matches other than exactly one of them, and
//! [`format_attribute_not_supported`] the one it states about ITSELF for a `format`
//! attribute it implements no check for. A service whose front door words
//! those findings itself — because it has to tell a body member from one bound to the URI,
//! which the refusal seam cannot — builds them from here, so the sentences do not drift
//! per crate. [`expected_vendor`] is the one sentence here that is not a schema finding:
//! how the resource-tagging layer refuses an ARN of another vendor, which it decides
//! before any lookup.
//!
//! A service that states those findings for the `@pattern` class ALONE — every other
//! constraint class keeping the framework's wording, because no recording of that service
//! shows its words for them — has the whole message in one call:
//! [`pattern_constraint_report`], the bracketed list over [`pattern_mismatch`], which
//! declines any refusal holding another class so no message is half in one voice and half
//! in the other. A service that states them for EVERY class takes [`schema_finding`], the
//! one dispatch from a violation class to the sentence that layer states about it, over
//! [`bracketed_findings`].
//!
//! The other difference this module owns is the VALUE half of a clause: a COLLECTION
//! (list or map) whose `@length` was broken is stated with no value at all —
//! `Value at '<member path>' failed to satisfy constraint: …` — where a scalar states the
//! value it submitted. There is no scalar rendering of a list or a map, so none is
//! invented.
//!
//! A service whose recordings state a `@length` violation's LENGTH in place of its value
//! (`Value with length <n> at '<member path>' …`) reads that number here as well
//! ([`stated_length`]): `@length` counts a string's characters, a collection's elements and
//! a blob's bytes, none of which the violation carries, so it comes off the walk's own
//! renderings and the value re-read from the request.
//!
//! The same half is dropped for a member whose value the refusal WITHHOLDS: a member
//! modelled `@sensitive` is one the service never discloses, so its clause names the
//! member and the requirement and states no value — neither the submitted bytes nor the
//! `null` the framework writes for an absent one. WHICH members those are is a property of
//! each service's model, so the caller decides it and passes the decision to
//! [`aws_validation_refusal_withholding`]; the clause, the envelope and every other
//! requirement stay this module's and the framework's.
//!
//! A service whose recordings drop that half for a whole constraint CLASS instead — every
//! `@pattern` requirement, say, whatever member broke it, because the requirement is the
//! expression and not the one value that missed it — cannot state that as a set of member
//! paths, since the same member states its value for one requirement and withholds it for
//! another. It passes the decision to [`aws_validation_refusal_withholding_violations`],
//! which asks it about the VIOLATION; that is the only difference between the two, and both
//! run the one body below. A service that ALSO quotes a `@pattern` other than
//! [`crate::validation::unanchored`] passes both of those choices at once to
//! [`aws_validation_refusal_withholding_violations_with`], which runs that same body.
//!
//! One rendering here is not a sentence but an ORDER: [`in_sorted_enum_order`] states an
//! enumerated type's value set lexicographically, which is how AWS lists it where a model
//! declares its members in an order of its own. A service hands its violations through it
//! before the envelope is rendered, so the clause itself stays the framework's. A service
//! whose recordings show an order that is neither the model's nor lexicographic — its own
//! published set, which may also list FEWER values than the model declares — states that
//! one instead: [`in_stated_enum_order`] over the rows it publishes
//! ([`StatedEnumValueSets`]), recognised by the value SET so every member targeting one
//! enum is stated alike, with the rows' DATA living in that service's own crate. A
//! hand-authored operation reading its own request reaches the same rows, because the
//! shared request reader hands its refusal back structurally
//! ([`crate::event_stream::read_request`]). A third order is neither the model's,
//! lexicographic nor published but computed from the values themselves:
//! [`in_hashed_enum_order`], for a front door that holds the admissible values in a hash
//! table keyed on each value's text and enumerates the table rather than the declaration.
//! The other
//! order is over the CLAUSES rather than inside one: [`in_pattern_first_order`] states a
//! member's `@pattern` requirement before that member's other requirements, for a front
//! door whose recordings show that order, with the members themselves left where the walk
//! found them. [`in_length_floor_first_order`] is that order with the one exception another
//! front door's recordings show: the `@length` FLOOR a value fell under is stated before the
//! pattern, while every other requirement — a ceiling, a range, a value set — stays after
//! it.
//!
//! The same seam carries one more rendering of the VALUE half: a floating-point value is
//! quoted back the way a service formats one ([`float_value_text`], applied to a violation
//! by [`in_float_value_rendering`]) rather than as Rust's decimal expansion of it, which
//! prints a whole `5.0` as `5` and a small `-1.0E-6` as `-0.000001`. WHICH members are
//! floating point is a property of each service's model, which the runtime schemas carry
//! as the member's shape type, so the service passes that decision in.
//!
//! One constraint class reaches no refusal seam at all: a map's KEY, which the walk treats
//! as a path segment rather than as a constrained leaf, so nothing is reported about it and
//! the HANDLER applies the key shape's own constraints. [`map_key_refusal`] is the message
//! it states — the framework's envelope and clause, over the map member, listing what a key
//! has to satisfy — so a request refused for its key reads like one refused for its value.
//! [`map_key_refusal_quoting`] is the same message for a service whose recordings QUOTE the
//! map that key was held in, and for a key shape that declares no `@pattern`.
//!
//! The last difference this module owns is WHERE a constraint broken by a collection's
//! ELEMENTS is stated. The framework reports such a violation at the offending element —
//! `<collection>.<1-based position>.member`, echoing that element and naming only the
//! constraint it broke — while AWS states it once at the COLLECTION MEMBER, with the
//! element shape's WHOLE declared constraint set nested inside
//! `Member must satisfy constraint: [ … ]` and no value at all.
//! [`aws_validation_refusal_over_elements`] is that rendering, for a service whose
//! recordings show it; the set is read off the MODEL (the schemas the caller hands over),
//! because the refusal carries only the constraints that failed. A service whose OTHER
//! clauses it cannot state — one withholding the value a present member submitted while
//! still reporting an absent member as the `null` it was, which no per-member-path decision
//! expresses — reads that same set through [`element_constraint_set`] and nests it with
//! [`element_set_requirement`], so the wrapper and the set stay here either way. A service
//! whose recordings show a set this module's reading does not produce — one stating that an
//! element of a list that is not `@sparse` also has to be present, or one whose list members
//! are nested inside structures, which are looked up under their own member names — states
//! that set itself and hands it to [`aws_validation_refusal_over_elements_stating`], which
//! keeps every other clause, the value half and the envelope here — or, where that service
//! ALSO quotes the collection and withholds a `@sensitive` member's value, to
//! [`aws_validation_refusal_over_elements_stating_quoting_withholding`], the one entry point
//! taking all three of those choices at once.

use std::collections::{BTreeSet, HashMap, HashSet};

use aws_smithy_schema::{Schema, ShapeId, ShapeType, TraitMap};
use aws_smithy_schema_server::constraints::{
    self, ElementConstraintsTrait, EnumTrait, LengthTrait, PatternTrait, RangeTrait,
};
use aws_smithy_schema_server::{envelope, Violation, ViolationKind};
use smithy_server_runtime::{Refusal, Refused};

use crate::validation::{list_of_element, unanchored, SubmittedEcho};

/// The two suffixes the validating walk renders a COLLECTION's size with when it
/// length-checks one: a list as `<n> items`, a map as `<n> entries`
/// (`aws_smithy_schema_server::constraints`'s collection-length check).
const COLLECTION_SIZE_SUFFIXES: [&str; 2] = [" items", " entries"];

/// The size `stored` states when it is the walk's rendering of a collection ending in
/// `suffix`, and `None` for anything else — so a clause whose echo is a caller's own
/// string is never read as a size.
///
/// The rendering is the ONLY signal available here: [`ViolationKind`] carries the
/// constraint that was broken and not the KIND of shape that broke it
/// (`vendor/smithy-schema-server/src/constraints.rs`), and the module header above states
/// why that crate cannot be changed from here. The accepted collision is a STRING member
/// whose submitted value is literally `<digits> items`/`<digits> entries` and whose
/// `@length` bound that string breaks: such a refusal is stated as a collection's. No
/// emulated member admits that today (the shortest `@length` maximum is far above the
/// seven characters the shortest such string takes), and the alternative — reading the
/// shape kind — needs the frozen crate.
fn collection_size(stored: &str, suffix: &str) -> Option<usize> {
    stored.strip_suffix(suffix)?.parse::<usize>().ok()
}

/// How many entries the framework's rendering of a MAP member states, when `stored` is
/// one. `None` for a list's rendering and for a caller's own string.
///
/// `pub` because a service whose front door words its OWN schema finding (rather than
/// delegating the whole refusal to [`property_count_refusal`]) needs the same reading of
/// the same rendering: two services cannot disagree about how many entries one map held.
#[must_use]
pub fn map_entry_count(stored: &str) -> Option<usize> {
    collection_size(stored, " entries")
}

/// How many items the framework's rendering of a LIST member states, when `stored` is one.
/// `None` for a map's rendering and for a caller's own string.
///
/// The mirror of [`map_entry_count`], and `pub` for the same reason: a service that words a
/// list's own `@length` refusal itself — because the sentence its recordings show names the
/// cap the SERVICE enforces rather than the clause the framework renders — reads the size out
/// of the same rendering, so no two services disagree about how many items one list held.
#[must_use]
pub fn list_item_count(stored: &str) -> Option<usize> {
    collection_size(stored, " items")
}

/// How many bytes the framework's rendering of a BLOB member states, when `stored` is one.
/// `None` for a collection's rendering and for a caller's own string.
///
/// The third rendering the walk writes in place of a value it has no text for, beside the two
/// collection summaries above: a blob has no text rendering at all, so a clause about one
/// states `<n> bytes` and nothing of its content. `pub` for the same reason [`list_item_count`]
/// is — a service that reads a stored echo to tell one of the walk's own renderings from a
/// caller's text has no other means to tell this one, and two services must not disagree about
/// which is which.
///
/// Read as the walk's rendering only when the count it states EXCEEDS the text stating it,
/// which is the discipline [`crate::validation::named_byte_count`] applies to the elision
/// marker and for the same reason: `4096 bytes` summarises a blob, while `5 bytes` is seven
/// characters a caller sent.
#[must_use]
pub fn blob_byte_count(stored: &str) -> Option<usize> {
    let named = collection_size(stored, " bytes")?;
    (named > stored.len()).then_some(named)
}

/// Which COLLECTION a `@length` violation is about, and how much of it the request
/// carried.
///
/// The two shapes a length bound reaches besides a string, told apart because a schema
/// finding states a different sentence for each: a list is an ARRAY ([`array_too_short`],
/// [`array_too_long`]) and a map is the request's own JSON OBJECT, whose ceiling is a
/// property count ([`too_many_properties`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubmittedCollection {
    /// A list, carrying this many elements.
    List(usize),
    /// A map, carrying this many entries.
    Map(usize),
}

/// Which collection `violation` is about and how large it was, or `None` when it is about
/// a string — a caller's own value rather than a collection the walk summarised.
///
/// Read off the summary the validating walk stores in place of a value for a collection it
/// length-checked, through the two shared readings of that summary ([`list_item_count`] and
/// [`map_entry_count`]): the violation carries the constraint that was broken, not the kind
/// of shape that broke it, so that summary is the only signal there is.
///
/// THE HOME for that dispatch, which every service wording a schema finding needs and each
/// had to spell for itself:
/// `services/service-com-amazonaws-pcaconnectorad-pcaconnectorad/src/service/schema_findings.rs`
/// carries its own `Collection` / `collection_size` copy, written before this module had
/// one, and is to be migrated onto this entry point rather than copied again.
#[must_use]
pub fn submitted_collection(violation: &Violation) -> Option<SubmittedCollection> {
    let stored = violation.value.as_deref()?;
    if let Some(found) = list_item_count(stored) {
        return Some(SubmittedCollection::List(found));
    }
    map_entry_count(stored).map(SubmittedCollection::Map)
}

/// The clause a COLLECTION member's `@length` violation states — the framework's own,
/// with the `Value '<…>'` half reduced to `Value` — or `None` when `violation` is not one.
///
/// A list or a map has no scalar rendering, so the clause names the member and the
/// requirement and nothing else; the requirement half, the path and the envelope stay the
/// framework's, so only the value half can differ.
fn collection_length_clause(violation: &Violation) -> Option<String> {
    if !matches!(
        violation.kind,
        ViolationKind::MinLength(_) | ViolationKind::MaxLength(_)
    ) {
        return None;
    }
    let stored = violation.value.as_deref()?;
    COLLECTION_SIZE_SUFFIXES
        .iter()
        .find_map(|suffix| collection_size(stored, suffix))?;
    valueless_clause(violation)
}

/// `violation` with the value half of its clause replaced by the COLLECTION the caller
/// submitted, where the framework's walk stored its own summary of one.
///
/// The other direction from [`collection_length_clause`], for a service whose recordings
/// QUOTE the collection rather than dropping the value half: the walk renders a list as
/// `<n> items` and a map as `<n> entries`, neither of which any caller sent, while the echo
/// ([`crate::validation::SubmittedEcho`], collected by the walk that owns every bound on
/// what one clause may quote) is the collection itself.
///
/// ONLY that one clause is touched: a violation whose stored value is already the caller's
/// own bytes keeps it, and a collection the walk could not render — one past the bounds that
/// walk states, or one whose elements have no text rendering — keeps the summary rather than
/// losing the clause altogether.
///
/// THE HOME for this restoring rule, beside the two readings of the summary it rests on:
/// `services/service-com-amazonaws-eventbridge-awsevents/src/service.rs` carries its own
/// inlined copy, written before this module had one, and is to be MIGRATED onto this entry
/// point rather than copied again.
#[must_use]
pub fn quoting_the_submitted_collection(
    violation: Violation,
    echo: crate::validation::SubmittedEcho,
) -> Violation {
    let summarised = violation.value.as_deref().is_some_and(|stored| {
        matches!(
            violation.kind,
            ViolationKind::MinLength(_) | ViolationKind::MaxLength(_)
        ) && COLLECTION_SIZE_SUFFIXES
            .iter()
            .any(|suffix| collection_size(stored, suffix).is_some())
    });
    match echo {
        crate::validation::SubmittedEcho::Rendered(value) if summarised => Violation {
            value: Some(value),
            // The caller asked for the submitted collection to be QUOTED, so the clause
            // states it: a value restored on purpose is not one the walk withheld.
            sensitive: false,
            ..violation
        },
        _ => violation,
    }
}

/// `violation` with the value half of its clause restored to the EMPTY collection the
/// request submitted, where the framework's walk stored its own summary of one.
///
/// The same restoring rule as [`quoting_the_submitted_collection`], for the layer that has
/// the violations but NOT the request they were found in
/// (`Service::override_refusal`): the walk renders a list as `<n> items` and a map as
/// `<n> entries`, and where that `<n>` is ZERO the collection is determined completely by
/// the summary — an empty list renders `[]` and an empty map `{}`
/// ([`crate::validation::rendered_list`], [`crate::validation::rendered_map`]) — so the
/// collection AWS quotes can be stated without reading the request back.
///
/// ONLY that one clause is touched: a summary stating any other size needs the request's
/// own elements and keeps the framework's text, and so does a violation whose stored value
/// is already the caller's own bytes.
#[must_use]
pub fn quoting_an_empty_submitted_collection(violation: Violation) -> Violation {
    if !matches!(
        violation.kind,
        ViolationKind::MinLength(_) | ViolationKind::MaxLength(_)
    ) {
        return violation;
    }
    let Some(stored) = violation.value.as_deref() else {
        return violation;
    };
    let rendered = if list_item_count(stored) == Some(0) {
        crate::validation::rendered_list(&[])
    } else if map_entry_count(stored) == Some(0) {
        crate::validation::rendered_map(&[])
    } else {
        return violation;
    };
    Violation {
        value: Some(rendered),
        ..violation
    }
}

/// `violation` with the clause's value half restored to the WHOLE value the caller
/// submitted, where the framework stored its own elision of it.
///
/// The framework's constraint walk elides the rejected value into the clause at a ceiling of
/// its own — a byte-bounded prefix plus `... [<n> bytes]`
/// (`vendor/smithy-schema-server/src/constraints.rs`) — which is wire text AWS never emits:
/// an AWS constraint clause quotes the value the request carried, however long that value
/// was. The echo ([`crate::validation::SubmittedEcho`], collected by the walk that owns every
/// bound on what one clause may quote) is that value, so the clause is restored from it.
///
/// ONLY that one clause is touched: the stored echo has to BE the framework's rendering of
/// the submitted value — identical, or its prefix plus the marker naming its byte count — so
/// a clause the framework wrote from something else (a collection's size summary, which
/// [`quoting_the_submitted_collection`] answers) keeps the framework's own text, and so does
/// a value the echo bounds declined to render. A violation whose value the boundary walk
/// WITHHELD is returned untouched, whatever the echo holds: what that clause states is the
/// constraint and no value, and no caller of this entry point can opt out of it.
#[must_use]
pub fn quoting_the_whole_submitted_value(
    violation: Violation,
    echo: &crate::validation::SubmittedEcho,
) -> Violation {
    let crate::validation::SubmittedEcho::Rendered(submitted) = echo else {
        return violation;
    };
    // A value the validating walk WITHHELD (a `@sensitive` member's, dropped as the
    // violation was recorded) leaves the clause with no value half to restore FROM, so it
    // is restored to exactly what that walk would have stored had it not withheld it: the
    // submitted value under the framework's own echo ceiling. Only the redaction is
    // undone, never the framework's elision — a service whose clause quotes the whole
    // value states its own ceiling for that.
    if violation.sensitive {
        return Violation {
            value: Some(
                crate::validation::quoted_echo_up_to(
                    submitted,
                    crate::validation::FRAMEWORK_ECHO_CEILING,
                )
                .into_owned(),
            ),
            sensitive: false,
            ..violation
        };
    }
    let elided = violation.value.as_deref().is_some_and(|stored| {
        stored != submitted && crate::validation::is_elision_of(stored, submitted)
    });
    if elided {
        return Violation {
            value: Some(submitted.clone()),
            // The caller asked for the submitted value to be QUOTED whole, so the clause
            // states it: a value restored on purpose is not one the walk withheld.
            sensitive: false,
            ..violation
        };
    }
    violation
}

/// The clause `violation` states with its VALUE half dropped — `Value at '<member path>'
/// failed to satisfy constraint: <requirement>` — whichever half the framework wrote: the
/// submitted value a present member echoes, or the `null` an ABSENT member is stated with.
///
/// Built by removing that half from the framework's own clause rather than by spelling a
/// clause here, so the requirement, the member path and the punctuation around them stay
/// single-homed in the framework and cannot drift. `None` when the framework's clause does
/// not start with the value half this would remove.
///
/// `pub` for the same reason [`envelope_over`] is: a service that assembles the clauses of
/// its own report — because it GROUPS some of them, which no entry point here can do for it
/// — still drops the value half of a clause that states none, and a second spelling of that
/// drop per crate is how one service comes to word it differently from another.
#[must_use]
pub fn valueless_clause(violation: &Violation) -> Option<String> {
    let value_half = match violation.value.as_deref() {
        Some(stored) => format!("Value '{stored}' "),
        // How the framework writes a member that was not there at all.
        None => "Value null ".to_string(),
    };
    let requirement_half = violation.message().strip_prefix(&value_half)?.to_string();
    Some(format!("Value {requirement_half}"))
}

/// The length the violated `@length` check COUNTED, for a clause that states it, and `None`
/// for every other constraint class and for a value nothing at hand measures.
///
/// A service whose refusals name that number states it in front of the member (`Value with
/// length <n> at '<member path>' …`), and the number is not on the violation, which carries
/// the BOUND that was broken and not the size that broke it. `@length` counts a string's
/// characters, a collection's elements and a blob's bytes, so it is read off the value, from
/// the two places a value reaches a clause:
///
/// * the validating walk's own rendering of a value it has no text for, which states the
///   size it counted — a list as `<n> items`, a map as `<n> entries`
///   ([`list_item_count`], [`map_entry_count`]), a blob as the bytes it held
///   ([`blob_byte_count`]);
/// * the value the caller submitted, re-read from the request
///   ([`SubmittedEcho::Rendered`]) and measured in CHARACTERS, which is what `@length`
///   counts on a string.
///
/// `None` rather than a number nothing measured, which is the fail-safe direction — a clause
/// then names the member and the requirement alone: a seam that holds no request, a value
/// elided past the bounds the collecting walk states
/// ([`crate::validation::named_byte_count`] reads that marker), and a COLLECTION reached
/// with no size beside it (a `@sensitive` collection member, whose summary the walk
/// withholds), whose rendering is its elements rather than how many there were.
///
/// `pub` because this is one reading of the walk's own renderings, shared for the reason
/// [`list_item_count`] is: two services must not state two different lengths for one value.
#[must_use]
pub fn stated_length(violation: &Violation, echo: &SubmittedEcho) -> Option<usize> {
    if !matches!(
        violation.kind,
        ViolationKind::MinLength(_) | ViolationKind::MaxLength(_)
    ) {
        return None;
    }
    if let Some(summarised) = violation.value.as_deref().and_then(summarised_size) {
        return Some(summarised);
    }
    match echo {
        SubmittedEcho::Rendered(submitted) => measured_value(submitted),
        // The walk's own rendering of the value is all there is: measurable only while it IS
        // the value, never once it has been elided into a prefix plus the marker naming the
        // whole value's byte count.
        _ => violation
            .value
            .as_deref()
            .filter(|stored| crate::validation::named_byte_count(stored).is_none())
            .and_then(measured_value),
    }
}

/// The size the walk's own summary of a value it has no text for states — a list's items, a
/// map's entries, a blob's bytes — and `None` for a caller's own text.
fn summarised_size(stored: &str) -> Option<usize> {
    list_item_count(stored)
        .or_else(|| map_entry_count(stored))
        .or_else(|| blob_byte_count(stored))
}

/// `rendering` measured the way `@length` counts the value it renders: the characters of
/// the value's own text.
///
/// `None` for a rendering that is not that text and whose characters would therefore state a
/// length no check counted: the rendering of a COLLECTION, which states the elements it held
/// rather than how many of them there were, and the buffer a BLOB was read into
/// ([`crate::validation::rendered_blob`]), whose own byte count is the length instead.
fn measured_value(rendering: &str) -> Option<usize> {
    if let Some(bytes) = crate::validation::rendered_blob_bytes(rendering) {
        return Some(bytes);
    }
    (!renders_a_collection(rendering)).then(|| rendering.chars().count())
}

/// Whether `rendering` is how a LIST or a MAP renders inside a clause
/// ([`crate::validation::rendered_list`], [`crate::validation::rendered_map`]): bracketed
/// elements, or a braced set of entries.
fn renders_a_collection(rendering: &str) -> bool {
    let bounded = |open: char, close: char| {
        let mut characters = rendering.chars();
        characters.next() == Some(open) && characters.next_back() == Some(close)
    };
    bounded('[', ']') || bounded('{', '}')
}

/// The sentence a JSON-schema layer states for an object carrying more properties than
/// the schema admits — the count the request submitted and the maximum the model
/// declares, and nothing else.
#[must_use]
pub fn too_many_properties(found: usize, max: i64) -> String {
    format!("object has too many properties (found {found} but schema requires at most {max})")
}

/// The finding that layer states for a string outside the regular expression its schema
/// declares: the expression as the MODEL writes it (anchors included — this is the schema's
/// own expression, not the per-member clause's rendering that [`unanchored`] owns) and the
/// string the caller submitted.
///
/// `services/service-com-amazonaws-account-account/src/service.rs` and
/// `services/service-com-amazonaws-oam-oamservice/src/service.rs` still carry their own
/// inlined copies of this sentence, written before this module had it; they are to be
/// migrated onto this one rather than copied again.
#[must_use]
pub fn pattern_mismatch(pattern: &str, value: &str) -> String {
    format!("ECMA 262 regex \"{pattern}\" does not match input string \"{value}\"")
}

/// The finding that layer states for a string longer than the schema's maximum: the string
/// the caller submitted, its length, and that maximum.
///
/// `length` is the length the CONSTRAINT counted (`@length` counts characters), passed in
/// rather than measured here, so the number the finding states is the one that was checked.
/// The same two services as [`pattern_mismatch`] carry their own copies of this sentence.
#[must_use]
pub fn string_too_long(value: &str, length: usize, max: i64) -> String {
    format!("string \"{value}\" is too long (length: {length}, maximum allowed: {max})")
}

/// The finding that layer states for a string shorter than the schema's minimum: the
/// string the caller submitted, its length, and that minimum.
///
/// The mirror of [`string_too_long`], down to where the number comes from: `length` is
/// the length the CONSTRAINT counted, passed in rather than measured here.
#[must_use]
pub fn string_too_short(value: &str, length: usize, min: i64) -> String {
    format!("string \"{value}\" is too short (length: {length}, required minimum: {min})")
}

/// The finding that layer states for an OBJECT that does not carry every property its
/// schema requires: the properties the request left out, each double-quoted and separated
/// by a bare comma inside one pair of brackets.
///
/// Each property is named as the SCHEMA declares it — the name the property has on the
/// wire, not the member path a per-member clause states — so the caller reads back the
/// spelling it would have had to send. The caller hands the names over in the order the
/// finding is to list them.
#[must_use]
pub fn missing_required_properties<S: AsRef<str>>(properties: &[S]) -> String {
    let quoted: Vec<String> = properties
        .iter()
        .map(|property| format!("\"{}\"", property.as_ref()))
        .collect();
    format!(
        "object has missing required properties ([{}])",
        quoted.join(",")
    )
}

/// The finding that layer states for an instance that is not of a type its schema admits:
/// the type the instance HAS, then every type the schema allows, each double-quoted and
/// separated by a bare comma inside one pair of brackets.
///
/// `found` and `allowed` are spelled in JSON's own type vocabulary — `null`, `boolean`,
/// `integer`, `number`, `string`, `array`, `object` — which is what a schema declares a type
/// in and therefore what the finding reports. A service that validates a DOCUMENT it was
/// handed (rather than a modelled member) states the same sentence about that document's
/// own schema.
#[must_use]
pub fn instance_type_mismatch<S: AsRef<str>>(found: &str, allowed: &[S]) -> String {
    let quoted: Vec<String> = allowed
        .iter()
        .map(|admitted| format!("\"{}\"", admitted.as_ref()))
        .collect();
    format!(
        "instance type ({found}) does not match any allowed primitive type (allowed: [{}])",
        quoted.join(",")
    )
}

/// The finding that layer states for an ARRAY carrying fewer elements than its schema
/// admits: the minimum the schema declares and the count the instance carries.
///
/// The mirror of [`string_too_short`] for the other shape a length minimum bounds: an array
/// has no scalar rendering to quote, so the finding states the two counts and no value.
#[must_use]
pub fn array_too_short(found: usize, min: i64) -> String {
    format!(
        "array is too short: must have at least {min} elements but instance has {found} elements"
    )
}

/// The finding that layer states for an ARRAY carrying more elements than its schema
/// admits: the maximum the schema declares and the count the instance carries.
///
/// The mirror of [`array_too_short`], down to the value half it has none of:
/// `services/service-com-amazonaws-deadline-deadline/src/state.rs` carries its own inlined
/// copy of this sentence, written before this module had it, and is to be migrated onto
/// this one rather than copied again.
#[must_use]
pub fn array_too_long(found: usize, max: i64) -> String {
    format!(
        "array is too long: must have at most {max} elements but instance has {found} elements"
    )
}

/// The finding that layer states for an ARRAY whose elements its schema requires to be
/// distinct and which carries the same element twice.
///
/// The requirement is about the array as a whole rather than about one element, so the
/// finding states it and nothing else: neither the repeated element nor its position.
#[must_use]
pub fn array_contains_duplicates() -> String {
    "array must not contain duplicate elements".to_string()
}

/// The finding that layer states for an instance validated against a CHOICE of schemas —
/// the alternatives of a union, or the forms one document member admits — that does not
/// match exactly one of them: how many alternatives the instance DID match, and how many
/// the schema offers.
///
/// A choice states its OWN outcome and never the sub-constraint one alternative failed, so
/// the finding carries neither the value the instance held nor the members an alternative
/// admits. `alternatives` is the count the service's PUBLISHED schema declares for that
/// choice, which the member list of the model need not agree with (a schema may publish one
/// alternative per FORM a member admits), so it is passed in rather than counted here.
///
/// `services/service-com-amazonaws-ecr-amazonec2containerregistry-v20150921/src/state.rs`
/// carries its own inlined copy of this sentence, for the policy document it validates,
/// written before this module had it; it is to be migrated onto this one rather than copied
/// again.
#[must_use]
pub fn instance_matched_not_exactly_one_schema(matched: usize, alternatives: usize) -> String {
    format!(
        "instance failed to match exactly one schema (matched {matched} out of {alternatives})"
    )
}

/// The finding that layer states about ITSELF for a schema declaring a `format` attribute
/// the validator implements no check for: the attribute, double-quoted.
///
/// It reports on the validator rather than on a value, so it refuses nothing on its own and
/// names no member. `attribute` is the attribute as the schema spells it (`"double"`,
/// `"int32"`, `"password"`), which follows the TYPE a member is modelled with.
///
/// `services/service-com-amazonaws-deadline-deadline/src/state.rs` carries its own inlined
/// copy of this sentence, written before this module had it, and is to be migrated onto this
/// one rather than copied again.
#[must_use]
pub fn format_attribute_not_supported(attribute: &str) -> String {
    format!("format attribute \"{attribute}\" not supported")
}

/// The finding that layer states for a number above the maximum its schema admits: that
/// maximum, then the number the caller submitted.
///
/// Both are passed as the TEXT they are stated with — the bound as the schema writes it and
/// the value as the request carried it — so neither is re-rendered here and an integral
/// bound never grows a fractional part it was not declared with.
#[must_use]
pub fn numeric_above_maximum(value: &str, max: &str) -> String {
    format!(
        "numeric instance is greater than the required maximum (maximum: {max}, found: {value})"
    )
}

/// The finding that layer states for a number below the minimum its schema admits: the
/// mirror of [`numeric_above_maximum`], down to where its two numbers come from.
#[must_use]
pub fn numeric_below_minimum(value: &str, min: &str) -> String {
    format!("numeric instance is lower than the required minimum (minimum: {min}, found: {value})")
}

/// The finding that layer states for a value outside the set its schema enumerates: the
/// value the caller submitted, then every value the schema admits, each quoted and
/// separated by a bare comma.
///
/// `permitted` is stated in the order it is handed over — the order the MODEL declares the
/// enumerated type's members in, which is the order the validating walk carries — so the
/// finding lists the type as its definition reads. An emulated service that validates a
/// DOCUMENT it was handed (rather than a modelled member) states the same sentence about
/// the values that document's format defines;
/// `services/service-com-amazonaws-ecr-amazonec2containerregistry-v20150921/src/state.rs`
/// carries its own copy for that layer, written before this module had the sentence, and
/// is to be migrated onto this one rather than copied again.
#[must_use]
pub fn enum_value_not_found<S: AsRef<str>>(value: &str, permitted: &[S]) -> String {
    let quoted: Vec<String> = permitted
        .iter()
        .map(|admitted| format!("\"{}\"", admitted.as_ref()))
        .collect();
    format!(
        "instance value (\"{value}\") not found in enum (possible values: [{}])",
        quoted.join(",")
    )
}

/// `violation` with an enumerated type's value set stated in LEXICOGRAPHIC order, and any
/// other violation returned unchanged.
///
/// A refusal of a value outside an enumerated type names the values that type admits, and
/// AWS states that set sorted where a model declares its members in an order of its own
/// (release order, or simply the order the model was written in). The CLAUSE stays the
/// framework's: this only re-orders what goes into it, so the member path, the echoed value
/// and the requirement's wording keep coming from the one place that writes them.
///
/// The order is over the declared values themselves, a total order on strings, so one enum
/// is stated the same way whatever order a model revision lists it in — and a service wires
/// this in for EVERY enum of its model rather than for a table of them.
#[must_use]
pub fn in_sorted_enum_order(violation: &Violation) -> Violation {
    let ViolationKind::EnumValue(declared) = &violation.kind else {
        return violation.clone();
    };
    let mut sorted = declared.clone();
    sorted.sort_unstable();
    Violation {
        path: violation.path.clone(),
        kind: ViolationKind::EnumValue(sorted),
        value: violation.value.clone(),
        sensitive: violation.sensitive,
    }
}

/// `violation` with an enumerated type's value set stated in the order the set's own HASH
/// TABLE is walked, and any other violation returned unchanged.
///
/// The third of the three orders a refusal of a value outside an enumerated type is seen
/// listing that type's values in, beside [`in_sorted_enum_order`] (lexicographic) and
/// [`in_stated_enum_order`] (a set the service publishes): a front door that holds the
/// admissible values in a hash table keyed on each value's own text, and enumerates the
/// table rather than the type's declaration, lists them
///
/// * in ascending bucket index, the bucket being the low bits
///   ([`ENUM_VALUE_SET_BUCKETS`]) of the value's string hash — the 31-polynomial over its
///   UTF-16 code units ([`enum_value_bucket`]);
/// * a bucket holding more than one value (two values whose hashes agree in those low
///   bits) read from the head each value was pushed onto, so the LATER of the two is
///   stated first. That direction is shown by a recorded refusal of a set that HAS a
///   collision — `com.amazonaws.acm-pca#ValidityPeriodType`, declared `END_DATE`,
///   `ABSOLUTE`, `DAYS`, `MONTHS`, `YEARS`, is stated `END_DATE, MONTHS, YEARS, DAYS,
///   ABSOLUTE`: `ABSOLUTE` and `DAYS` share a bucket and the later-declared `DAYS` comes
///   first.
///
/// The width and the chain direction are what the recorded listings show, and those sets
/// are small — the two cited above hold six and five values. A type with MORE values than
/// the table has buckets would make the width observable in a way no recording here pins,
/// so a listing of one that does not match is a reason to revisit [`ENUM_VALUE_SET_BUCKETS`]
/// rather than to add a row somewhere.
///
/// The order is computed from the declared values themselves, so it belongs to the
/// enumerated TYPE and not to a member, an operation or a depth: one type is stated alike
/// wherever it is carried, and a type the model gains needs no row anywhere. It is the
/// type's up to the chain order of values that COLLIDE, which follows the order they were
/// declared in, so a model revision that reorders a type's declaration moves the stated
/// set only where two of its values share a bucket. The CLAUSE stays the framework's: this
/// only re-orders what goes into it, so the member path, the echoed value and the
/// requirement's wording keep coming from the one place that writes them. A service wires
/// this in for EVERY enum of its model rather than for a table of them.
///
/// THE HOME for this order: `service-com-amazonaws-acmpca-acmprivateca`,
/// `service-com-amazonaws-databrew-awsgluedatabrew` and
/// `service-com-amazonaws-partnercentralaccount-partnercentralaccount` each carry the same
/// derivation privately, written before this module had one, and are to be migrated onto
/// this function rather than copied again.
#[must_use]
pub fn in_hashed_enum_order(violation: &Violation) -> Violation {
    let ViolationKind::EnumValue(declared) = &violation.kind else {
        return violation.clone();
    };
    Violation {
        path: violation.path.clone(),
        kind: ViolationKind::EnumValue(
            hashed_enum_order(declared)
                .into_iter()
                .map(str::to_string)
                .collect(),
        ),
        value: violation.value.clone(),
        sensitive: violation.sensitive,
    }
}

/// How wide the table [`in_hashed_enum_order`] walks is, and so the modulus a value's
/// bucket is taken at.
pub const ENUM_VALUE_SET_BUCKETS: u32 = 32;

/// `declared` — an enumerated type's admissible values, in the order they reached the
/// clause — in the order [`in_hashed_enum_order`] states them, for a caller holding the
/// values rather than a [`Violation`].
#[must_use]
pub fn hashed_enum_order<S: AsRef<str>>(declared: &[S]) -> Vec<&str> {
    // The given order reversed FIRST, so the stable sort below leaves two values that
    // share a bucket in that reverse order: the chain is read from the head each value was
    // pushed onto.
    let mut stated: Vec<&str> = declared.iter().rev().map(AsRef::as_ref).collect();
    stated.sort_by_key(|value| enum_value_bucket(value));
    stated
}

/// Which bucket of the table `value` sits in: its string hash ([`string_hash`]) reduced to
/// the table's width.
///
/// The hash is a fold over values a MODEL declares; it reads nothing a caller sent and is
/// not a digest, so it decides a listing order and nothing else.
#[must_use]
pub fn enum_value_bucket(value: &str) -> u32 {
    string_hash(value) % ENUM_VALUE_SET_BUCKETS
}

/// The 31-based hash of one string: the hash so far multiplied by 31 plus the next UTF-16
/// code unit, wrapping at 32 bits.
///
/// The hash the layer in front of these services keys a string by, and the ONE derivation
/// of it here — the bucket an enumerated value is listed from ([`enum_value_bucket`]) and
/// the bucket a map's entry is stated from
/// ([`crate::submitted_collections::map_entry_bucket`]) are the same fold at two widths, so
/// the two orders cannot drift apart. It is not a digest and nothing is decided by it but a
/// listing ORDER.
#[must_use]
pub fn string_hash(value: &str) -> u32 {
    value.encode_utf16().fold(0u32, |hash, unit| {
        hash.wrapping_mul(31).wrapping_add(u32::from(unit))
    })
}

/// The violations of ONE refusal in the order a front door states them that reports a
/// member's `@pattern` requirement before that member's other requirements: the members
/// in the order the validating walk found them, and within one member the EXPRESSION it
/// must match first, because the expression is the shape of the value and every other
/// requirement is a bound on it.
///
/// Only the ORDER changes: each clause, its member path and its requirement stay the
/// framework's, so a service that takes this cannot word a constraint differently from one
/// that does not. A service hands its violations through this before the envelope is
/// rendered.
///
/// Each violation's key is computed ONCE, in a single pass that remembers where each member
/// was first reported, rather than inside the comparator: a comparator that rescanned the
/// slice would read each path once per pair it is asked about. The sort is STABLE, so two
/// violations this key cannot separate keep the order the walk collected them in, and the
/// walk hands over at most its own ceiling of violations
/// ([`crate::validation::MAX_VIOLATIONS`]), so the work is bounded by this crate rather
/// than by one request.
///
/// THE HOME for this order: `services/service-com-amazonaws-acmpca-acmprivateca`'s
/// `stated_order` carries the same single-pass loop, written before this module had one,
/// and is to be migrated onto this function rather than copied again.
#[must_use]
pub fn in_pattern_first_order(violations: &[Violation]) -> Vec<&Violation> {
    let mut first_reported_at: HashMap<&str, usize> = HashMap::with_capacity(violations.len());
    let mut keyed: Vec<((usize, bool), &Violation)> = violations
        .iter()
        .enumerate()
        .map(|(position, violation)| {
            let member = *first_reported_at
                .entry(violation.path.as_str())
                .or_insert(position);
            (
                (member, !matches!(violation.kind, ViolationKind::Pattern(_))),
                violation,
            )
        })
        .collect();
    keyed.sort_by_key(|(key, _)| *key);
    keyed.into_iter().map(|(_, violation)| violation).collect()
}

/// The violations of ONE refusal in the order a front door states them that reports a
/// member's `@length` FLOOR before the `@pattern` it also broke, and every other
/// requirement after the pattern: within one member the clauses run floor, expression,
/// then any ceiling, range or value set, with the members themselves left where the walk
/// found them.
///
/// [`in_pattern_first_order`] without its one exception: a front door whose refusals state
/// a value that is too SHORT with the minimum first, and a value outside both the
/// expression and some OTHER requirement — a length ceiling, say — with the expression
/// first. The floor is the one requirement a value can fail by carrying too little for the
/// expression to be read as a measure of it, so it is reported ahead of the expression and
/// every other requirement behind it.
///
/// Each violation's key is computed ONCE, in a single pass that remembers where each member
/// was first reported, rather than inside the comparator, and the sort is STABLE, so two
/// violations this key cannot separate keep the order the walk collected them in. Only the
/// ORDER changes: each clause, its member path and its requirement stay the framework's.
#[must_use]
pub fn in_length_floor_first_order(violations: &[Violation]) -> Vec<&Violation> {
    /// Where one requirement of a member sits among that member's clauses: the length
    /// floor, then the expression, then everything else.
    fn rank(kind: &ViolationKind) -> u8 {
        match kind {
            ViolationKind::MinLength(_) => 0,
            ViolationKind::Pattern(_) => 1,
            _ => 2,
        }
    }

    let mut first_reported_at: HashMap<&str, usize> = HashMap::with_capacity(violations.len());
    let mut keyed: Vec<((usize, u8), &Violation)> = violations
        .iter()
        .enumerate()
        .map(|(position, violation)| {
            let member = *first_reported_at
                .entry(violation.path.as_str())
                .or_insert(position);
            ((member, rank(&violation.kind)), violation)
        })
        .collect();
    keyed.sort_by_key(|(key, _)| *key);
    keyed.into_iter().map(|(_, violation)| violation).collect()
}

/// The violations of ONE refusal in the order a front door states them that reports its
/// clauses by MEMBER PATH: the paths compared as text, so a request breaking two members'
/// constraints is refused with the same message whichever order it listed those members in.
///
/// The framework's walk reports violations in the order it REACHED them — the input shape's
/// member order for a value it read, the deserializer's for a member that was absent — which
/// is a fact about the model rather than about the request. A front door that holds its
/// findings by the member they name states them in this order instead.
///
/// STABLE, and over the path alone, so two requirements of ONE member keep the order the walk
/// collected them in and only the members move. Only the ORDER changes: each clause, its
/// member path and its requirement stay the framework's, so a service that takes this cannot
/// word a constraint differently from one that does not. A service hands its violations
/// through this before the envelope is rendered.
///
/// THE HOME for this order:
/// `services/service-com-amazonaws-personalizeevents-amazonpersonalizeevents`'s
/// `in_member_path_order`, and `directoryservicedata-directoryservicedata` and
/// `osis-amazonopensearchingestionservice` inline, each carry the same sort, written before
/// this module had one, and are to be migrated onto this function rather than copied again.
#[must_use]
pub fn in_member_path_order(violations: &[Violation]) -> Vec<&Violation> {
    let mut ordered: Vec<&Violation> = violations.iter().collect();
    ordered.sort_by(|one, other| one.path.cmp(&other.path));
    ordered
}

/// The violations of ONE refusal in the order a front door that holds its findings in a HASH
/// TABLE keyed on the MEMBER PATH states them: by ascending bucket, and within one bucket in
/// the order they were added.
///
/// The third order a refusal's clauses are seen in, beside the walk's own (the input shape's
/// member order, which [`in_member_path_order`] and this one both replace) and
/// lexicographic: a layer that collects what it found per member, rather than in a list,
/// enumerates that table instead. The recorded listing of the six members AWS Backup's
/// scan-job start requires opens `Value at 'malwareScanner' …; Value at 'recoveryPointArn' …`,
/// which is neither the model's order (`BackupVaultName` first) nor lexicographic.
///
/// The table is the one a map's entries are stated from
/// ([`crate::submitted_collections::map_entry_table_buckets`],
/// [`crate::submitted_collections::map_entry_bucket`]): 16 buckets doubling past three
/// quarters full, and the bucket taken from the shared [`string_hash`] folded by its own high
/// half. A value SET of an enumerated type sits in a different collection and is ordered by
/// [`in_hashed_enum_order`] instead, whose recordings show a 32-bucket unfolded table read
/// backwards; neither order is derived from the other.
///
/// STABLE, and over the path alone, so two requirements of ONE member keep the order the walk
/// collected them in and only the members move. Only the ORDER changes: each clause, its
/// member path and its requirement stay the framework's.
#[must_use]
pub fn in_hashed_member_path_order(violations: &[Violation]) -> Vec<&Violation> {
    let buckets = crate::submitted_collections::map_entry_table_buckets(violations.len());
    let mut ordered: Vec<&Violation> = violations.iter().collect();
    ordered.sort_by_key(|violation| {
        crate::submitted_collections::map_entry_bucket(&violation.path, buckets)
    });
    ordered
}

/// A service's own statement of the value sets it lists in an order of its own: one row
/// per enumerated type, holding the values as the MODEL declares them and the values as
/// the SERVICE states them, in the order it states them.
///
/// A row's two halves are matched as SETS, not pairwise, so the model half may be written
/// in any order — and the service half may hold FEWER values than the model declares,
/// which is what a service whose published set lags its schema lists. Which values a
/// member ADMITS is never decided here: that is the enum the member targets, so a value
/// missing from the service half is still accepted.
///
/// The values a row holds are the service's own data, so the rows live in the service
/// crate; everything done WITH them is below.
pub type StatedEnumValueSets<'s> = [(&'s [&'s str], &'s [&'s str])];

/// The values `stated` says a service lists for the enumerated type whose declared value
/// set is `declared`, and `None` for a set it pins no order of.
///
/// `declared` is matched as a SET: a refusal reports the values a member admits rather
/// than the shape they came from, so every member targeting one enum — in any operation,
/// in whatever binding carried the value, at any depth — is stated alike, and the order
/// the schema happened to present them in does not decide whether the row is found.
#[must_use]
pub fn stated_enum_value_set<'s>(
    declared: &[String],
    stated: &StatedEnumValueSets<'s>,
) -> Option<&'s [&'s str]> {
    let presented: BTreeSet<&str> = declared.iter().map(String::as_str).collect();
    stated
        .iter()
        .find(|(modelled, _)| {
            modelled.len() == presented.len()
                && modelled.iter().all(|value| presented.contains(value))
        })
        .map(|(_, service)| *service)
}

/// `violation` with an enumerated type's value set stated as the SERVICE lists that set
/// ([`stated_enum_value_set`]), and any other violation — and any set `stated` pins no
/// order of — returned unchanged.
///
/// The counterpart of [`in_sorted_enum_order`] for a service whose order is its own rather
/// than lexicographic. The CLAUSE stays the framework's: only what goes into it moves, so
/// the member path, the echoed value and the requirement's wording keep coming from the one
/// place that writes them. A service hands its violations through this before the envelope
/// is rendered, and reads back from the result whether anything moved at all.
#[must_use]
pub fn in_stated_enum_order(violation: &Violation, stated: &StatedEnumValueSets<'_>) -> Violation {
    let ViolationKind::EnumValue(declared) = &violation.kind else {
        return violation.clone();
    };
    let Some(service) = stated_enum_value_set(declared, stated) else {
        return violation.clone();
    };
    Violation {
        path: violation.path.clone(),
        kind: ViolationKind::EnumValue(
            service.iter().map(|value| (*value).to_string()).collect(),
        ),
        value: violation.value.clone(),
        sensitive: violation.sensitive,
    }
}

/// The magnitudes a floating-point value is quoted back in PLAIN decimal form: at least
/// a thousandth, and below ten million. A value outside that band is quoted in scientific
/// notation ([`float_value_text`]).
const PLAIN_DECIMAL_BAND: std::ops::Range<f64> = 1e-3..1e7;

/// The text a constraint-violation clause quotes a FLOATING-POINT value back with.
///
/// A service writes a floating-point value the way it formats one, which is NOT Rust's
/// `to_string`: the value always carries a fractional part or an exponent (a whole `5`
/// reads `5.0`, never `5`), and a magnitude outside [`PLAIN_DECIMAL_BAND`] is written in
/// scientific notation — one digit before the point, at least one after it, then `E` and
/// the signed exponent (`-0.000001` reads `-1.0E-6`, `12345678` reads `1.2345678E7`) —
/// rather than expanded into the decimal digits of the same value. The digits themselves
/// are the shortest that round-trip the value, so nothing is added to or dropped from
/// what was submitted. A value with no decimal form at all (an infinity, a NaN) keeps
/// Rust's own rendering rather than being given a fake one.
///
/// It shares its "a whole value grows a fractional part" step with
/// [`crate::query_decimal_floats::decimal_double_text`], but is NOT that rendering and
/// must not be folded into it: that one is the XML WIRE form of a member's value, which
/// AWS writes as a plain decimal at every magnitude, while a validation clause quotes the
/// value the way the service's own formatter prints it — scientific notation included.
#[must_use]
pub fn float_value_text(value: f64) -> String {
    if !value.is_finite() {
        return value.to_string();
    }
    if value == 0.0 || PLAIN_DECIMAL_BAND.contains(&value.abs()) {
        let plain = value.to_string();
        return if plain.contains('.') {
            plain
        } else {
            format!("{plain}.0")
        };
    }
    // `{:e}` is the shortest text that round-trips the value in exponent form
    // (`-1e-6`); the mantissa then grows the fractional digit this form always carries.
    let exponent_form = format!("{value:e}");
    let (mantissa, exponent) = exponent_form
        .split_once('e')
        .unwrap_or((exponent_form.as_str(), "0"));
    let mantissa = if mantissa.contains('.') {
        mantissa.to_string()
    } else {
        format!("{mantissa}.0")
    };
    format!("{mantissa}E{exponent}")
}

/// The validation paths of the members `shapes` types as `float` or `double`, built off the
/// MODEL rather than named by hand.
///
/// `shapes` are the shapes a violation path of the calling service can name a member of,
/// each with the path prefix the validating walk reports that shape's members under
/// (the empty string for an operation input's own members). Codegen emits a member schema
/// WITHOUT its target's own members (`Schema::new_member` takes a shape type and a name),
/// so a NESTED shape is passed as its own schema under the member path that binds it.
///
/// A service hands the result to [`in_float_value_rendering`], so the two halves of that
/// rule — which members are floating point, and how a floating-point value is written —
/// have ONE owner each. THE HOME for this collection: `codebuild-codebuild-20161006`
/// carries its own inlined copy of the same loop (`floating_point_member_paths`), written
/// before this module had one, and is to be migrated onto this function rather than copied
/// again — its migration is that service's own change, because its recordings also decide
/// which VALUE rendering it quotes back.
#[must_use]
pub fn floating_point_member_paths(shapes: &[(&str, &'static Schema)]) -> BTreeSet<String> {
    let mut paths = BTreeSet::new();
    for (prefix, shape) in shapes {
        for member in shape.members() {
            let Some(name) = member.member_name() else {
                continue;
            };
            if !matches!(member.shape_type(), ShapeType::Float | ShapeType::Double) {
                continue;
            }
            // The casing of a validation path segment belongs to the path, not to the
            // model, so it is spelled by the framework module that owns that spelling.
            let segment = constraints::path::member(name);
            paths.insert(if prefix.is_empty() {
                segment
            } else {
                format!("{prefix}.{segment}")
            });
        }
    }
    paths
}

/// `violation` with the value half quoted back the way the service writes a FLOATING-POINT
/// value ([`float_value_text`]), for a violation whose member `is_floating_point` answers
/// `true` for; every other violation is returned unchanged.
///
/// The framework renders every numeric leaf with Rust's `to_string`, which has no way to
/// know whether the member it is writing is an integral one — so WHICH members are
/// floating point is a property of each service's model and is passed in, by the member
/// path the clause names ([`floating_point_member_paths`] reads that set off the model).
/// The clause, the member path and the requirement stay the framework's: only the
/// submitted value's rendering changes, and only for a value that parses as a number.
#[must_use]
pub fn in_float_value_rendering(
    violation: &Violation,
    is_floating_point: impl Fn(&str) -> bool,
) -> Violation {
    let stated = violation.clone();
    let Some(shown) = violation.value.as_deref() else {
        return stated;
    };
    if !is_floating_point(&violation.path) {
        return stated;
    }
    let Ok(value) = shown.parse::<f64>() else {
        return stated;
    };
    Violation {
        value: Some(float_value_text(value)),
        ..stated
    }
}

/// The findings of one refusal as that layer LISTS them: `[<finding>, <finding>]`.
///
/// A JSON-schema layer reports what it found as a list, so one finding and five render
/// the same way. What a service puts in FRONT of the list is its own (the recordings do
/// not even agree on the punctuation before it), but the list itself is one rendering and
/// lives here.
#[must_use]
pub fn bracketed_findings(findings: &[String]) -> String {
    format!("[{}]", findings.join(", "))
}

/// The ONE finding a JSON-schema layer states about a value that broke a rule its schema
/// declares, or `None` for a violation that layer states no finding about.
///
/// The dispatch from a violation CLASS to its sentence, in one place: every service whose
/// front door reports these findings was spelling the same `match` over
/// [`ViolationKind`], and a second copy of it is how one service comes to word a class
/// differently from another handed the same violation. The sentences themselves are the
/// ones beside it in this module, so what is single-homed here is which sentence a class
/// takes and what goes into it.
///
/// `echo` is the value the caller submitted, as the collecting walk rendered it
/// ([`crate::validation::SubmittedEcho`]) rather than as the framework elided it, because
/// a finding that quotes a value quotes the bytes the request carried.
///
/// `None`, so the caller can leave the whole refusal to the framework's envelope rather
/// than report it half in this layer's voice, for:
///
/// * a violation whose value the boundary WITHHELD (a member the model marks
///   `@sensitive`), and one whose value that walk could not render: a finding states the
///   value, and this layer neither discloses a withheld one nor invents one;
/// * an object below a property MINIMUM, which no sentence here states;
/// * a required property the request left out, which a JSON Schema states about the
///   OBJECT rather than about one member ([`missing_required_properties`], over the
///   property names as the schema spells them, which only the caller knows);
/// * a class added upstream to the `#[non_exhaustive]` [`ViolationKind`].
///
/// `services/service-com-amazonaws-pcaconnectorad-pcaconnectorad/src/service/schema_findings.rs`
/// carries its own copy of this dispatch, written before this module had one, and declines
/// two classes beside those — a list above its maximum and a repeated element — because no
/// recording of that service shows its words for them; it is to be migrated onto this entry
/// point when one does, rather than copied again.
#[must_use]
pub fn schema_finding(
    violation: &Violation,
    echo: &crate::validation::SubmittedEcho,
) -> Option<String> {
    if violation.sensitive {
        return None;
    }
    let submitted = match echo {
        crate::validation::SubmittedEcho::Rendered(value) => Some(value.as_str()),
        crate::validation::SubmittedEcho::Absent | crate::validation::SubmittedEcho::Unrendered => {
            None
        }
    };
    match &violation.kind {
        // The values the model declares for the enumerated type, in its declared order —
        // the order the validating walk carries them in — and the submitted value.
        ViolationKind::EnumValue(permitted) => {
            Some(enum_value_not_found(submitted?, permitted))
        }
        // The expression as the MODEL declares it, anchors included: this is the schema's
        // own expression, not the per-member clause's rendering of it.
        ViolationKind::Pattern(pattern) => Some(pattern_mismatch(pattern, submitted?)),
        // `@length` bounds a string's characters, a list's elements and a map's entries, and
        // this layer states a different finding for each: a string quotes itself and its
        // length, an ARRAY states the two counts (it has no scalar rendering to quote), and a
        // MAP is the request's own JSON OBJECT, so its ceiling is a property count.
        ViolationKind::MinLength(min) => match submitted_collection(violation) {
            Some(SubmittedCollection::List(found)) => Some(array_too_short(found, *min)),
            Some(SubmittedCollection::Map(_)) => None,
            None => {
                let value = submitted?;
                Some(string_too_short(value, value.chars().count(), *min))
            }
        },
        ViolationKind::MaxLength(max) => match submitted_collection(violation) {
            Some(SubmittedCollection::List(found)) => Some(array_too_long(found, *max)),
            Some(SubmittedCollection::Map(found)) => Some(too_many_properties(found, *max)),
            None => {
                let value = submitted?;
                Some(string_too_long(value, value.chars().count(), *max))
            }
        },
        // A number outside its `@range`: the bound as the model writes it and the value as
        // the request carried it, neither re-rendered here.
        ViolationKind::MinValue(min) => Some(numeric_below_minimum(submitted?, min)),
        ViolationKind::MaxValue(max) => Some(numeric_above_maximum(submitted?, max)),
        // A rule about the collection AS A WHOLE, which names neither the value nor the
        // element that repeated.
        ViolationKind::UniqueItems => Some(array_contains_duplicates()),
        _ => None,
    }
}

/// The whole message a service states for a request whose values are outside the
/// `@pattern`s of the members they were sent for: that layer's bracketed list
/// ([`bracketed_findings`]) holding one [`pattern_mismatch`] finding per violated member,
/// in the order the validating walk found them.
///
/// The brackets are the list itself, so one violated member reads
/// `[ECMA 262 regex "…" does not match input string "…"]` and two state both findings
/// inside the one pair.
///
/// Both halves of a finding come from the request being refused: the expression from the
/// `@pattern` of the member the value was sent for, and the value from the request itself
/// (already elided by the framework's own echo ceiling before it reaches here). A member
/// the model marks `@sensitive` reaches here with its value withheld, so its finding
/// states the expression and no input string.
///
/// ALL OR NOTHING. `None` when the refusal carries no violation at all, or when any one of
/// them broke some other constraint than its member's `@pattern`: a message half in this
/// layer's voice and half in the framework's is worse than the framework's consistent
/// default, so such a refusal keeps the framework's whole wording. A service that states
/// this layer's findings for the OTHER constraint classes too builds its message from the
/// sentences beside [`pattern_mismatch`] over [`bracketed_findings`] instead.
#[must_use]
pub fn pattern_constraint_report(violations: &[Violation]) -> Option<String> {
    if violations.is_empty() {
        return None;
    }
    let findings: Vec<String> = violations
        .iter()
        .map(pattern_finding)
        .collect::<Option<Vec<_>>>()?;
    Some(bracketed_findings(&findings))
}

/// One finding of [`pattern_constraint_report`], or `None` when `violation` broke some
/// other constraint than its member's `@pattern`.
fn pattern_finding(violation: &Violation) -> Option<String> {
    let ViolationKind::Pattern(pattern) = &violation.kind else {
        return None;
    };
    Some(pattern_mismatch(
        pattern,
        violation.value.as_deref().unwrap_or_default(),
    ))
}

/// The message a service states for a MAP whose KEY broke one of the constraints the
/// map's KEY SHAPE declares — the one constraint class no walk ahead of a handler
/// reports, because that walk treats a map's key as a path segment rather than as a
/// constrained leaf, so the handler applies the key's constraints and words the refusal
/// with this.
///
/// It is the framework's own envelope and clause, over the map MEMBER: the key's
/// requirements are listed as what a key has to satisfy, each sentence the framework's
/// (so it cannot drift from the one a reported member gets), and the clause states no
/// value — a map has no scalar rendering to quote, which is the same half
/// [`collection_length_clause`] drops for a map's own `@length`.
///
/// `min_length` and `max_length` are the key shape's declared `@length` bounds and
/// `pattern` its declared `@pattern`, quoted as the caller hands it over: a service
/// whose refusals render an expression AWS's way passes it through
/// [`crate::validation::unanchored`] first, one that keeps the framework's rendering
/// passes the model's own.
#[must_use]
pub fn map_key_refusal(
    member_path: &str,
    min_length: i64,
    max_length: i64,
    pattern: &str,
) -> String {
    map_key_refusal_quoting(member_path, None, min_length, max_length, Some(pattern))
}

/// As [`map_key_refusal`], with the two halves of the clause a service's own recordings
/// decide: the MAP the offending key was held in, quoted as the value the clause is about
/// ([`crate::validation::rendered_map`] renders one), and the key shape's `@pattern` listed
/// only where that shape declares one.
///
/// `value` is `None` for the service whose recordings show the valueless clause — a map has
/// no scalar rendering, which is the same half [`collection_length_clause`] drops for a
/// map's own `@length` — and `Some` for the one whose recordings quote the map. `pattern` is
/// `None` for a key shape that declares none, so the bracketed list names what that shape
/// actually requires and nothing more.
#[must_use]
pub fn map_key_refusal_quoting(
    member_path: &str,
    value: Option<&str>,
    min_length: i64,
    max_length: i64,
    pattern: Option<&str>,
) -> String {
    let requirements: Vec<String> = [
        Some(requirement(ViolationKind::MaxLength(max_length))),
        Some(requirement(ViolationKind::MinLength(min_length))),
        pattern.map(|pattern| requirement(ViolationKind::Pattern(pattern.to_string()))),
    ]
    .into_iter()
    .flatten()
    .collect();
    map_key_requirements_refusal(member_path, value, &requirements)
}

/// As [`map_key_refusal_quoting`], with the requirements the key shape declares stated by
/// the CALLER rather than built from `@length` bounds and a `@pattern`.
///
/// The entry point for a key shape whose constraint the bounds-and-pattern parameters cannot
/// express — an enumerated TYPE, whose requirement is its value set
/// ([`requirement`] over [`ViolationKind::EnumValue`]) — and the one body
/// [`map_key_refusal_quoting`] itself runs, so the clause, the bracketed list and the
/// envelope stay single-homed however a service's key shape is constrained. Each
/// requirement is a sentence [`requirement`] wrote, so a requirement a handler lists cannot
/// be worded differently from the one a reported member gets, and the ORDER is the caller's,
/// because the order a set is stated in is part of what that service states.
///
/// `value` is the map as the clause quotes it
/// ([`crate::validation::rendered_map_in_key_order`] renders one) and `None` for the
/// valueless clause — the service whose recordings show no value, and the map whose
/// rendering is past the largest value a clause quotes.
#[must_use]
pub fn map_key_requirements_refusal(
    member_path: &str,
    value: Option<&str>,
    requirements: &[String],
) -> String {
    // The value half is the framework's own spelling of one, so a clause about a key reads
    // like a clause about a member the walk reported.
    let stated_value = match value {
        Some(value) => format!("Value '{value}' at"),
        None => "Value at".to_string(),
    };
    let clause = format!(
        "{stated_value} '{member_path}' failed to satisfy constraint: {}",
        map_key_set_requirement(requirements)
    );
    // The ENVELOPE is the framework's too: one placeholder violation about the same
    // member renders it, and that violation's own clause is then swapped for the one
    // about the key — the same substitution [`stated_refusal`] makes on a clause whose
    // value half it drops. `envelope` answers `None` only for no violation at all.
    let placeholder = Violation {
        path: member_path.to_string(),
        kind: ViolationKind::MissingRequiredMember,
        value: None,
        sensitive: false,
    };
    match envelope(std::slice::from_ref(&placeholder)) {
        Some(rendered) => rendered.replace(&placeholder.message(), &clause),
        None => clause,
    }
}

/// The REQUIREMENT half of a violation's clause — the `Member must …` sentence — taken
/// out of the framework's own clause rather than spelled here, so the requirements a
/// handler lists and the ones a reported member gets are the same sentences.
///
/// `pub` because a service that states its own clauses around a requirement — one whose
/// dialect this module's whole-refusal entry points do not cover — needs the same sentence
/// for the same constraint: the alternative is each such crate re-deriving it from
/// [`Violation::message`], which is how two crates come to word one constraint two ways.
#[must_use]
pub fn requirement(kind: ViolationKind) -> String {
    /// How the framework separates a clause's member half from its requirement.
    const CLAUSE_SEPARATOR: &str = "failed to satisfy constraint: ";

    let clause = Violation {
        path: String::new(),
        kind,
        value: None,
        sensitive: false,
    }
    .message();
    match clause.split_once(CLAUSE_SEPARATOR) {
        Some((_, requirement)) => requirement.to_string(),
        None => clause,
    }
}

/// The sentence the resource-tagging layer in front of a service refuses a caller-supplied
/// `resourceArn` of ANOTHER vendor with: it names the vendor it expected — the serving
/// service's own ARN namespace — and nothing of the ARN it was handed.
///
/// Not a schema finding like the three above: the layer refuses the ARN before it looks any
/// resource up (an ARN of another vendor can name none of this service's resources however
/// the account changes), so it states what it expected rather than what the value failed.
/// `services/service-com-amazonaws-emrserverless-awstoledowebservice/src/service.rs`
/// still carries its own inlined copy of this sentence; it is to be migrated onto this
/// one rather than copied again.
#[must_use]
pub fn expected_vendor(vendor: &str) -> String {
    format!("Invalid input resource arn: expected vendor {vendor}")
}

/// [`too_many_properties`] for one violation, or `None` when the violation is not a MAP
/// member over its `@length` maximum.
fn property_count_clause(violation: &Violation) -> Option<String> {
    let ViolationKind::MaxLength(max) = &violation.kind else {
        return None;
    };
    let found = map_entry_count(violation.value.as_deref()?)?;
    Some(too_many_properties(found, *max))
}

/// State `refusal` the way the JSON-SCHEMA layer in front of an AWS REST service states
/// an object with too many properties, or `None` when no member of the request broke a
/// map's `@length` maximum.
///
/// A member modelled as a MAP is validated against the operation's input as a JSON
/// OBJECT, so a map carrying more entries than the model's maximum is a schema failure
/// about the object's property count — reported as the bracketed LIST of schema
/// findings, `[<finding>, …]` — and not one of the per-member
/// `N validation error(s) detected: …` clauses the framework renders, which are what a
/// scalar member outside its own constraint produces. A service whose recordings show
/// that layer delegates its `Service::override_refusal` here FIRST and falls through to
/// the per-member envelope ([`aws_validation_refusal`]) when this answers `None`.
///
/// A request that breaks a map's maximum AND another member's constraint is stated as the
/// schema findings ALONE: the schema layer answers before the per-member walk is reported,
/// so its findings are the whole message rather than clauses mixed into the other
/// envelope.
///
/// The code travels with the message, as everywhere else in this module: `None` would
/// leave the framework's generic member-length clause, which is the text this exists to
/// replace.
pub fn property_count_refusal(refusal: &Refusal) -> Option<Refused> {
    let Refusal::Invalid(violations) = refusal else {
        return None;
    };
    let clauses: Vec<String> = violations.iter().filter_map(property_count_clause).collect();
    if clauses.is_empty() {
        return None;
    }
    Some(Refused {
        code: VALIDATION_EXCEPTION.to_owned(),
        message: bracketed_findings(&clauses),
    })
}

/// The error code AWS answers a constraint refusal with on the JSON protocols, and the
/// code the framework's own default picks there — supplied so a chosen message always
/// travels with its matching code.
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// State `refusal` the way AWS states it, or `None` to keep the framework's own wording.
///
/// This is the whole `Service::override_refusal` body for a service on a JSON protocol
/// (restJson1 or the awsJson family), where AWS answers a constraint refusal as
/// `400 ValidationException` with the envelope
/// `N validation error(s) detected: Value '<value>' at '<member path>' failed to satisfy
/// constraint: <requirement>` — the envelope the framework already renders, except for two
/// renderings:
///
/// * AWS quotes a `@pattern` requirement without the anchors a whole-value pattern wraps
///   it in ([`crate::validation::unanchored`]). The check itself still uses the model's
///   pattern as written: only the RENDERING drops them.
/// * a COLLECTION (list or map) that broke its `@length` is stated with no value at all,
///   `Value at '<member path>' failed to satisfy constraint: <requirement>`, because a
///   list and a map have no scalar rendering to quote.
///
/// Every other requirement, and the member path, are the framework's, so the two cannot
/// drift.
///
/// `None` for anything that is not a constraint refusal (an unauthenticated caller keeps
/// the framework's 403 code and wording), and `None` when there is nothing to state.
///
/// A service on a query protocol must not wire this in unchanged: the framework answers
/// a boundary refusal there as `MalformedQueryString`, so forcing the JSON code would
/// change what a client branches on.
pub fn aws_validation_refusal(refusal: &Refusal) -> Option<Refused> {
    aws_validation_refusal_with(refusal, unanchored)
}

/// [`aws_validation_refusal`], with the members whose value the refusal WITHHOLDS chosen by
/// the caller: `withholds_value` is asked about a violation's member path, and a clause it
/// answers `true` for states no value at all.
///
/// A service passes the members its own model marks `@sensitive`, which the runtime schemas
/// do not carry. Everything else — which refusals are restated, the code, the envelope, the
/// member paths, the `@pattern` rendering and every other requirement — is the same body
/// [`aws_validation_refusal`] runs, so the two cannot drift.
pub fn aws_validation_refusal_withholding(
    refusal: &Refusal,
    withholds_value: impl Fn(&str) -> bool,
) -> Option<Refused> {
    stated_refusal(refusal, unanchored, |violation| {
        withholds_value(&violation.path)
    })
}

/// [`aws_validation_refusal_withholding`], with the clauses that state NO VALUE decided from
/// the VIOLATION rather than from its member path.
///
/// A service needs this when its recordings show the value withheld for a whole CONSTRAINT
/// CLASS — every `@pattern` requirement, say, whatever member broke it — which no set of
/// member paths can express: the same member states its value for one requirement and
/// withholds it for another, so the decision belongs to the violation and not to the path.
/// `withholds_value` is asked about each violation as it will be STATED (its `@pattern`
/// requirement already requoted), and everything else — which refusals are restated, the
/// code, the envelope, the member paths, the `@pattern` rendering, the clause count's bound
/// and every other requirement — is the same [`stated_refusal`] body every other entry point
/// here runs, so a class-keyed choice cannot drift into a second envelope.
pub fn aws_validation_refusal_withholding_violations(
    refusal: &Refusal,
    withholds_value: impl Fn(&Violation) -> bool,
) -> Option<Refused> {
    stated_refusal(refusal, unanchored, withholds_value)
}

/// [`aws_validation_refusal_withholding_violations`], with the `@pattern` rendering chosen by
/// the caller too — the one entry point taking a VIOLATION-keyed value half and a rendering
/// at once.
///
/// A service needs it when its recordings show BOTH of those: the value withheld for a whole
/// constraint CLASS, which no set of member paths expresses, and a `@pattern` requirement
/// quoted other than [`unanchored`] — the model's own text for an expression that anchors its
/// own BRANCHES ([`crate::validation::unanchored_keeping_inner_anchors`]) is one such
/// rendering. `withholds_value` is asked about each violation as it will be STATED, its
/// `@pattern` requirement already requoted by `quote_pattern`, and everything neither choice
/// covers is the same [`stated_refusal`] body every other entry point here runs, so no
/// combination of the two can drift into a second envelope.
pub fn aws_validation_refusal_withholding_violations_with(
    refusal: &Refusal,
    quote_pattern: impl Fn(&str) -> String,
    withholds_value: impl Fn(&Violation) -> bool,
) -> Option<Refused> {
    stated_refusal(refusal, quote_pattern, withholds_value)
}

/// [`aws_validation_refusal_withholding`], with the `@pattern` rendering chosen by the
/// caller too — the one entry point that takes BOTH of the choices a service makes here.
///
/// A service needs it when its recordings show a `@pattern` requirement quoted other than
/// [`unanchored`] — as the model writes it, anchors included, is one such rendering, which
/// `|pattern: &str| pattern.to_string()` states — AND its model marks members `@sensitive`.
/// Everything neither choice covers is the same [`stated_refusal`] body every other entry
/// point here runs, so no combination of the two can drift into a second envelope.
pub fn aws_validation_refusal_withholding_with(
    refusal: &Refusal,
    quote_pattern: impl Fn(&str) -> String,
    withholds_value: impl Fn(&str) -> bool,
) -> Option<Refused> {
    stated_refusal(refusal, quote_pattern, |violation| {
        withholds_value(&violation.path)
    })
}

/// [`aws_validation_refusal`], with the `@pattern` rendering CHOSEN by the caller.
///
/// Everything a service does not choose — which refusals are restated, which violations are
/// touched, the code, the envelope, the member paths and every other requirement — is this
/// one body and the framework's, so the two renderings cannot drift into two envelopes.
/// `quote_pattern` is one of [`crate::validation`]'s two (`unanchored`, or
/// `unanchored_grouping_alternation` for a service whose recordings show a top-level
/// alternation grouped); the CHECK always used the model's pattern as written, so this only
/// changes how the expression is quoted back.
pub fn aws_validation_refusal_with(
    refusal: &Refusal,
    quote_pattern: impl Fn(&str) -> String,
) -> Option<Refused> {
    // Nothing is withheld unless a service says so: the model trait that decides it is not
    // in the runtime schemas, so a caller that does not pass the decision gets the
    // framework's value half on every clause, exactly as before.
    stated_refusal(refusal, quote_pattern, |_| false)
}

/// The refusal a service states for a value one of its own `@pattern`s does not admit,
/// where its recordings show an error OF ITS OWN instead of the envelope above: the
/// parameter the value sat at, and the pattern that value had to match.
///
/// A service reaches for this rather than [`aws_validation_refusal`] when its recordings
/// show that it does not answer `ValidationException` at all for such a value — a model that
/// declares no `ValidationException` cannot answer one — and it chooses only what is its
/// own: `code`, the error it answers (which travels with the message, as everywhere in this
/// module); `claims`, asked about the pattern a violation carries, which decides which of
/// its patterns are stated this way; and `quote_pattern`, the rendering of the expression the
/// message quotes, which the module header above states is the one rendering a service
/// chooses. The SENTENCE is [`parameter_pattern_mismatch`] and stays here, so two services
/// cannot word it differently.
///
/// `None` unless EVERY violation of the refusal is a pattern the service claims, so a
/// refusal that is even partly about another constraint keeps the framework's own envelope
/// rather than being restated as one parameter's.
pub fn parameter_pattern_refusal(
    refusal: &Refusal,
    code: &str,
    claims: impl Fn(&str) -> bool,
    quote_pattern: impl Fn(&str) -> String,
) -> Option<Refused> {
    let Refusal::Invalid(violations) = refusal else {
        return None;
    };
    let claimed: Vec<(&str, String)> = violations
        .iter()
        .map(|violation| match &violation.kind {
            ViolationKind::Pattern(pattern) if claims(pattern) => {
                Some((violation.path.as_str(), quote_pattern(pattern)))
            }
            _ => None,
        })
        .collect::<Option<Vec<_>>>()?;
    // One parameter is named, the first the walk found: the sentence states the parameter
    // whose value was refused, and a refusal naming several would be a different sentence.
    let (member, pattern) = claimed.first()?;
    Some(Refused {
        code: code.to_owned(),
        message: parameter_pattern_mismatch(member, pattern),
    })
}

/// The sentence [`parameter_pattern_refusal`] states: the parameter whose value was refused,
/// and the pattern that value had to match.
///
/// The value itself is WITHHELD — the requirement is the pattern, not the one value that
/// missed it — so the sentence is the same whatever a caller submitted.
#[must_use]
pub fn parameter_pattern_mismatch(member: &str, pattern: &str) -> String {
    parameter_value_mismatch(member, &must_match_pattern(member, pattern))
}

/// The sentence a service states for a parameter whose value it refused: the parameter, and
/// the requirement that value had to satisfy.
///
/// The one sentence [`parameter_pattern_mismatch`] and every other requirement clause below
/// are stated inside, so a service that refuses a value outside a `@pattern` and one that
/// refuses a value outside a `@range` word the two halves of the sentence identically. The
/// value itself is WITHHELD: the requirement is what the parameter admits, not the one value
/// that missed it.
#[must_use]
pub fn parameter_value_mismatch(member: &str, requirement: &str) -> String {
    parameters_value_mismatch(&[member], requirement)
}

/// [`parameter_value_mismatch`] about a COMBINATION of parameters: the requirement holds
/// over several members together, so the sentence names each of them
/// (`The value supplied for parameter 'data' and 'uri' is not valid. …`) and the requirement
/// states what the combination has to satisfy.
///
/// For the refusal a service states where no ONE member's value is wrong — two mutually
/// exclusive members, a member without the companion it requires — which is a requirement of
/// the request rather than of a value, and so cannot be stated as a constraint clause.
#[must_use]
pub fn parameters_value_mismatch(members: &[&str], requirement: &str) -> String {
    format!(
        "The value supplied for parameter {} is not valid. {requirement}",
        quoted_parameters(members)
    )
}

/// The members a refusal names, each quoted, as a sentence lists them: one on its own, two
/// joined by `and`, more than two as a comma-separated list closed by `and`.
fn quoted_parameters(members: &[&str]) -> String {
    let quoted: Vec<String> = members.iter().map(|member| format!("'{member}'")).collect();
    match quoted.split_last() {
        Some((last, [])) => last.clone(),
        Some((last, leading)) => format!("{} and {last}", leading.join(", ")),
        None => String::new(),
    }
}

/// The requirement clause for a value outside its member's `@pattern`: the expression the
/// value had to match, quoted as the service that states it quotes an expression.
#[must_use]
pub fn must_match_pattern(member: &str, pattern: &str) -> String {
    format!("{member} must match pattern {pattern}")
}

/// The requirement clause for a value outside its member's `@pattern` where the service
/// states the requirement WITHOUT quoting the expression — the pattern is named as the one
/// the member requires and nothing of it is echoed.
#[must_use]
pub fn pattern_requirement_unstated(member: &str) -> String {
    format!("{member} does not match the required pattern")
}

/// The requirement clause for a value above its member's `@range` maximum: the bound the
/// value had to stay at or below.
#[must_use]
pub fn must_be_at_most(member: &str, bound: &str) -> String {
    format!("{member} must be smaller than or equal to {bound}")
}

/// The requirement clause for a value below its member's `@range` minimum: the bound the
/// value had to reach.
#[must_use]
pub fn must_be_at_least(member: &str, bound: &str) -> String {
    format!("{member} must be greater than or equal to {bound}")
}

/// The requirement clause for a value outside an enumerated type's value set: the set the
/// value had to come from, each value quoted, in the order the model declares them.
///
/// A service whose recordings state that set in another order hands the violation through
/// [`in_sorted_enum_order`] first, which is where an order of its own is chosen; this states
/// the set it is given.
#[must_use]
pub fn must_be_one_of(member: &str, values: &[String]) -> String {
    let quoted: Vec<String> = values.iter().map(|value| format!("'{value}'")).collect();
    format!("{member} must be one of [{}]", quoted.join(", "))
}

/// The segment the framework's member paths mark a step from a collection into its element
/// with (`aws_smithy_schema_server::constraints::path::element`), which the API spells as an
/// INDEX on the collection instead.
const COLLECTION_STEP: &str = "member";

/// `path` as the API spells the parameter it names: the step the framework's walk takes from
/// a COLLECTION into one of its elements is not a parameter of the API, so a list element is
/// addressed by its zero-based index on the member that holds it
/// (`distributions.1.member.amiDistributionConfiguration.name` becomes
/// `distributions[0].amiDistributionConfiguration.name`) and a map entry by its key alone
/// (`amiTags.owner.member` becomes `amiTags.owner`).
///
/// The framework reports a violation at the path its validating walk builds, which spells an
/// element the way the walk steps into it — a one-based position (or the entry's key) and the
/// collection step — and no API has such a member: a caller fixing the request addresses the
/// element by its index on the member that holds it. Every other segment is left exactly as
/// the walk spelled it.
///
/// The collection step is recognised by its spelling, which is the only thing a dotted path
/// carries: a STRUCTURE member of that name, nested under another member, is indistinguishable
/// from it and is folded the same way. The framework's own paths have that ambiguity, and the
/// first segment is never read as a step, so a top-level member of that name is untouched.
#[must_use]
pub fn api_parameter_path(path: &str) -> String {
    let mut steps: Vec<String> = Vec::new();
    let mut segments = path.split('.').peekable();
    while let Some(segment) = segments.next() {
        // The walk steps into an element as `<position-or-key>.member`, and only from a
        // collection it already named, so the first segment of a path is never such a step.
        if steps.is_empty() || segments.peek() != Some(&COLLECTION_STEP) {
            steps.push(segment.to_string());
            continue;
        }
        segments.next();
        match segment
            .parse::<usize>()
            .ok()
            .filter(|position| *position >= 1)
        {
            // A list element: its index on the member that holds it, counted from zero.
            Some(position) => {
                if let Some(holder) = steps.last_mut() {
                    holder.push_str(&format!("[{}]", position - 1));
                }
            }
            // A map entry: the key the caller chose, as the request carried it.
            None => steps.push(segment.to_string()),
        }
    }
    steps.join(".")
}

/// The ONE body behind every entry point above: the framework's envelope over the
/// framework's clauses, with the two renderings this module owns applied — the `@pattern`
/// quoting the caller chose, and the value half dropped from a clause that states none (a
/// collection's `@length`, or a violation the caller withholds the value of).
///
/// `withholds_value` is asked about the violation rather than about its path, because the
/// two things a service decides it by — which MEMBERS its model marks `@sensitive` and which
/// constraint CLASSES its recordings state without a value — are both properties of the
/// violation; the path-keyed entry points above pass the path out of it.
///
/// LINEAR in the number of violations: each clause is decided BEFORE the envelope is
/// rendered, so no clause is rewritten inside an already-rendered message (which would
/// rescan and reallocate the whole message once per violation), and the count the envelope
/// states is bounded by [`restated_violations`].
fn stated_refusal(
    refusal: &Refusal,
    quote_pattern: impl Fn(&str) -> String,
    withholds_value: impl Fn(&Violation) -> bool,
) -> Option<Refused> {
    let Refusal::Invalid(violations) = refusal else {
        return None;
    };
    // The envelope and every clause are the framework's; a COLLECTION's length clause
    // then drops its value half, which the framework has no way to leave out (a clause
    // carrying no value reads `Value null at …`, which is how an ABSENT member is stated).
    let clauses: Vec<String> = restated_violations(violations, &quote_pattern)
        .iter()
        .map(|violation| {
            let stated = if withholds_value(violation) {
                valueless_clause(violation)
            } else {
                collection_length_clause(violation)
            };
            stated.unwrap_or_else(|| violation.message())
        })
        .collect();
    Some(Refused {
        code: VALIDATION_EXCEPTION.to_owned(),
        message: envelope_over(&clauses)?,
    })
}

/// The violations one message restates, each with its `@pattern` requoted.
///
/// BOUNDED by the same ceiling the framework's own walk collects under
/// ([`crate::validation::MAX_VIOLATIONS`]), so the clause count — and with it the length of
/// the message and the work of rendering it — is a constant of this crate rather than
/// something one request chooses. The walk never hands over more than that many, so the
/// bound only states locally what is already true of every caller.
fn restated_violations(
    violations: &[Violation],
    quote_pattern: &dyn Fn(&str) -> String,
) -> Vec<Violation> {
    violations
        .iter()
        .take(crate::validation::MAX_VIOLATIONS)
        .map(|violation| requoted(violation, quote_pattern))
        .collect()
}

/// What a clause opens the element shape's constraint set with, when the set is stated at
/// the collection member the elements belong to.
const ELEMENT_SET_OPEN: &str = "Member must satisfy constraint: [";

/// State `refusal` as AWS states it for a service that reports a constraint broken by a
/// collection's ELEMENTS at the COLLECTION MEMBER, or `None` to keep the framework's own
/// wording.
///
/// This is [`aws_validation_refusal_with`] plus one grouping rule:
///
/// * a violation at a list ELEMENT (`<collection>.<position>.member`,
///   [`crate::validation::list_of_element`]) is stated at `<collection>` — no position and
///   no `member` step — with every requirement the ELEMENT shape declares nested inside
///   `Member must satisfy constraint: [ \u2026 ]`, and with no value: a collection has no scalar
///   rendering to quote, which is the same half a collection's own `@length` clause drops.
///   The set is the element shape's whole set, not just the constraint that happened to
///   fail, so one request breaking two of an element's constraints is ONE validation error
///   about one member; two offending elements of one collection are one clause too.
///   WHICH members are lists is read off `input_schemas` and not off the path: the walk
///   spells a map entry's key where a list element's position goes, so a member those
///   shapes declare a MAP keeps the clause its own entry earns however that key is
///   written ([`scalar_element_of`]).
/// * a violation on the collection ITSELF (its `@length`, its `@uniqueItems`), or on a
///   member inside a structure element, keeps its own clause and its own path.
///
/// `input_schemas` are the operation input shapes of the calling service, which the element
/// sets are read off: codegen attaches a collection member's element constraints to that
/// member's schema as an [`ElementConstraintsTrait`], and the refusal carries only the
/// constraints that FAILED, so a set read off the violations would be missing the ones the
/// value satisfied. Only the TOP-LEVEL members of those shapes are looked up, and a member
/// path two of them declare with DIFFERENT element sets keeps the framework's own clause:
/// the refusal does not say which operation it came from, and a guessed set would not be
/// known to be true of the request.
///
/// `quote_pattern` chooses the `@pattern` rendering exactly as it does for
/// [`aws_validation_refusal_with`] — `str::to_string` for a service whose refusals quote
/// the expression the model declares, [`crate::validation::unanchored`] for one whose
/// recordings drop the anchors. The CHECK always used the model's pattern as written.
///
/// THE HOME for this grouping, under the same rule as [`pattern_mismatch`] and
/// [`enum_value_not_found`]: the service crates below each carry their own inlined copy of
/// it, written before this module had one, and are to be MIGRATED onto this entry point
/// rather than copied again (`grep -rln 'Member must satisfy constraint:' services/*/src`
/// lists them): opensearch-amazonopensearchservice,
/// bedrock-amazonbedrockcontrolplaneservice,
/// bedrockagentcorecontrol-amazonbedrockagentcorecontrol,
/// lambdacore-lambdacoreapiservice, rum-rum, identitystore-awsidentitystore,
/// acm-certificatemanager, codeguruprofiler-codeguruprofiler,
/// billingconductor-awsbillingconductor,
/// licensemanagerlinuxsubscriptions-licensemanagerlinuxsubscriptions, ssmsap-ssmsap and
/// workspacesinstances-eucmifrontendapiservice. Each migration is that service's own
/// change, because each has to be re-checked against its own recordings: they do not agree
/// on the value half of the clause or on how the `@pattern` is quoted.
pub fn aws_validation_refusal_over_elements(
    refusal: &Refusal,
    input_schemas: &[&'static Schema],
    quote_pattern: impl Fn(&str) -> String,
) -> Option<Refused> {
    aws_validation_refusal_over_elements_quoting(refusal, input_schemas, quote_pattern, |_| None)
}

/// [`aws_validation_refusal_over_elements_quoting`], with the nested REQUIREMENT a grouped
/// clause states decided by the caller.
///
/// The other half those recordings do not agree on: WHAT an element shape's constraint set
/// reads as. The set this module reads off the handed-over schemas is the constraints the
/// model declares on the element shape, looked up by the member path the clause is stated at
/// — and a service whose recordings show more than that (every element of a list that is not
/// `@sparse` also has to be PRESENT, which several services' refusals state beside the
/// constraint the value broke), or whose list members are nested inside structures the
/// handed-over schemas name under their own member names, states the requirement itself.
/// `element_set` is asked for it by that member path, and `None` falls back to the set this
/// module reads, so a service states only the collections whose set is its own.
///
/// The requirement is nested with [`element_set_requirement`] by whoever builds it;
/// everything else is [`aws_validation_refusal_over_elements_quoting`]'s — the same
/// grouping, the same value half, the same envelope and the same clauses for every violation
/// that is not a collection element's.
pub fn aws_validation_refusal_over_elements_stating(
    refusal: &Refusal,
    quote_pattern: impl Fn(&str) -> String,
    quoted_collection: impl Fn(&str) -> Option<String>,
    element_set: impl Fn(&str) -> Option<String>,
) -> Option<Refused> {
    grouped_refusal(
        refusal,
        &[],
        &quote_pattern,
        &quoted_collection,
        &|_| false,
        &element_set,
        &|_| None,
    )
}

/// [`aws_validation_refusal_over_elements`], with the COLLECTION a grouped clause quotes
/// decided by the caller.
///
/// The one half those recordings do not agree on: a service whose clause states the
/// collection its elements belong to passes the value that member held, which no violation
/// carries and which only the request can answer — `quoted_collection` is asked for it, by
/// the member path the clause is stated at, and `None` keeps the valueless clause
/// [`aws_validation_refusal_over_elements`] states. The collection is rendered the way AWS
/// renders one (`crate::validation::submitted_lists`, which collects exactly that from the
/// request under bounds of its own). Everything else is that function's: the same grouping,
/// the same element sets read off the same schemas, the same envelope.
pub fn aws_validation_refusal_over_elements_quoting(
    refusal: &Refusal,
    input_schemas: &[&'static Schema],
    quote_pattern: impl Fn(&str) -> String,
    quoted_collection: impl Fn(&str) -> Option<String>,
) -> Option<Refused> {
    // Nothing is withheld unless a service says so, exactly as for the ungrouped entry
    // points: the model trait that decides it is not in the runtime schemas.
    grouped_refusal(
        refusal,
        input_schemas,
        &quote_pattern,
        &quoted_collection,
        &|_| false,
        &|_| None,
        &|_| None,
    )
}

/// [`aws_validation_refusal_over_elements_quoting`], with a constraint broken by one of a
/// MAP's VALUES stated at the MAP MEMBER too — the entry point for a service whose
/// recordings show BOTH collection groupings.
///
/// The framework checks a map's value shape on each ENTRY and reports it at that entry
/// (`<map member>.<key>`) with the one constraint that failed, where AWS reports it at the
/// map member, quoting the value that member held and listing the value shape's whole
/// declared set. `map_value_clause` is asked for that clause BY THE VIOLATION'S PATH, and
/// `None` keeps the framework's per-entry clause — so a service states only the maps whose
/// clause is its own. The clause itself is built by the one layer that can: the map a clause
/// quotes is the value that member held, which no violation carries and only the request can
/// answer ([`crate::submitted_collections::stated_map_value_clauses`], which owns the
/// sentence, the set read off the same schemas and every bound on what one clause may
/// quote).
///
/// Two entries of one map, and two constraints of one value, yield the SAME clause — it
/// names the member, the whole map and the whole set — so the dedupe below states it once:
/// one offending map is ONE validation error. Everything else is
/// [`aws_validation_refusal_over_elements_quoting`]'s: the same grouping over a list's
/// elements, the same value half, the same envelope and the same clauses for every other
/// violation.
pub fn aws_validation_refusal_over_collections_quoting(
    refusal: &Refusal,
    input_schemas: &[&'static Schema],
    quote_pattern: impl Fn(&str) -> String,
    quoted_collection: impl Fn(&str) -> Option<String>,
    map_value_clause: impl Fn(&str) -> Option<String>,
) -> Option<Refused> {
    grouped_refusal(
        refusal,
        input_schemas,
        &quote_pattern,
        &quoted_collection,
        &|_| false,
        &|_| None,
        &map_value_clause,
    )
}

/// [`aws_validation_refusal_over_collections_quoting`], with the clauses that state NO VALUE
/// decided from the VIOLATION rather than from its member path — the entry point for a
/// service whose recordings show the map grouping AND a value half withheld for a whole
/// constraint CLASS.
///
/// The two choices are the ones [`aws_validation_refusal_over_collections_quoting`] and
/// [`aws_validation_refusal_withholding_violations`] take one each, composed over the one
/// [`grouped_refusal`] body: a constraint one of a MAP's VALUES broke is stated at the map
/// member through `map_value_clause` (asked by the violation's path, `None` keeping the
/// framework's per-entry clause), and every OTHER clause drops its value half where
/// `withholds_value` answers `true` for the violation as it will be STATED — which no set of
/// member paths can express, since the same member states its value for one requirement and
/// withholds it for another. A grouped clause is never asked the second question, so the two
/// rules compose rather than overlap, and everything neither covers — the envelope, the
/// member paths, the `@pattern` rendering and every other requirement — is that same body's
/// and the framework's.
pub fn aws_validation_refusal_over_collections_withholding_violations(
    refusal: &Refusal,
    quote_pattern: impl Fn(&str) -> String,
    withholds_value: impl Fn(&Violation) -> bool,
    map_value_clause: impl Fn(&str) -> Option<String>,
) -> Option<Refused> {
    grouped_refusal(
        refusal,
        &[],
        &quote_pattern,
        &|_| None,
        &withholds_value,
        &|_| None,
        &map_value_clause,
    )
}

/// [`aws_validation_refusal_over_elements`], with the members whose value the refusal
/// WITHHOLDS chosen by the caller — the one entry point that takes BOTH halves a service
/// decides here: the grouping over a collection's elements, and the value half of every
/// OTHER clause.
///
/// `withholds_value` is asked about a violation's member path and a clause it answers `true`
/// for states no value at all — neither the submitted bytes nor the `null` the framework
/// writes for an absent member — which is [`aws_validation_refusal_withholding`]'s rule, so a
/// service whose refusals quote no value anywhere passes `|_| true`. A grouped clause states
/// no value either way, so the two rules compose rather than overlap. Everything neither
/// choice covers is the same body [`aws_validation_refusal_over_elements_quoting`] runs, so no
/// combination can drift into a second envelope.
pub fn aws_validation_refusal_over_elements_withholding(
    refusal: &Refusal,
    input_schemas: &[&'static Schema],
    quote_pattern: impl Fn(&str) -> String,
    withholds_value: impl Fn(&str) -> bool,
) -> Option<Refused> {
    grouped_refusal(
        refusal,
        input_schemas,
        &quote_pattern,
        &|_| None,
        &|violation: &Violation| withholds_value(&violation.path),
        &|_| None,
        &|_| None,
    )
}

/// [`aws_validation_refusal_over_elements_quoting`], with the members whose value the
/// refusal WITHHOLDS chosen by the caller too — the entry point for a service whose
/// recordings show BOTH the collection a grouped clause quotes and a member stated without
/// the value it submitted.
///
/// The two choices are the ones [`aws_validation_refusal_over_elements_quoting`] and
/// [`aws_validation_refusal_over_elements_withholding`] take one each, composed over the one
/// [`grouped_refusal`] body: a grouped clause quotes the collection `quoted_collection`
/// answers for and states no value where it answers `None`, and every OTHER clause drops its
/// value half where `withholds_value` answers `true` for its member path. A grouped clause is
/// never asked the second question, so the two rules compose rather than overlap, and
/// everything neither covers — the grouping, the element sets read off `input_schemas`, the
/// envelope, the member paths, the `@pattern` rendering and every other requirement — is that
/// same body's and the framework's.
pub fn aws_validation_refusal_over_elements_quoting_withholding(
    refusal: &Refusal,
    input_schemas: &[&'static Schema],
    quote_pattern: impl Fn(&str) -> String,
    quoted_collection: impl Fn(&str) -> Option<String>,
    withholds_value: impl Fn(&str) -> bool,
) -> Option<Refused> {
    grouped_refusal(
        refusal,
        input_schemas,
        &quote_pattern,
        &quoted_collection,
        &|violation: &Violation| withholds_value(&violation.path),
        &|_| None,
        &|_| None,
    )
}

/// [`aws_validation_refusal_over_elements_stating`], with the members whose value the
/// refusal WITHHOLDS chosen by the caller too — the entry point for a service that states
/// BOTH halves at once: the nested requirement of a grouped clause, and the value half of
/// every other clause.
///
/// The two choices are the ones [`aws_validation_refusal_over_elements_stating`] and
/// [`aws_validation_refusal_over_elements_withholding`] take one each, composed over the one
/// [`grouped_refusal`] body. A service needs both when its list members sit INSIDE
/// structures its schemas name under their own member names — so the set has to be stated
/// rather than looked up by the member path the clause is stated at — AND its recordings
/// quote no value in any clause, which `|_| true` states. A grouped clause states no value
/// either way, so the two rules compose rather than overlap, and everything neither covers —
/// the grouping, the envelope, the member paths, the `@pattern` rendering and every other
/// requirement — is that same body's and the framework's.
pub fn aws_validation_refusal_over_elements_stating_withholding(
    refusal: &Refusal,
    quote_pattern: impl Fn(&str) -> String,
    withholds_value: impl Fn(&str) -> bool,
    element_set: impl Fn(&str) -> Option<String>,
) -> Option<Refused> {
    grouped_refusal(
        refusal,
        &[],
        &quote_pattern,
        &|_| None,
        &|violation: &Violation| withholds_value(&violation.path),
        &element_set,
        &|_| None,
    )
}

/// [`aws_validation_refusal_over_elements_stating`], with BOTH the collection a grouped
/// clause quotes and the members whose value the refusal WITHHOLDS decided by the caller —
/// the entry point for a service that takes all three choices this module offers.
///
/// Each is the choice one of the entry points above takes alone, composed over the one
/// [`grouped_refusal`] body: the nested requirement of a grouped clause
/// ([`aws_validation_refusal_over_elements_stating`], for a service whose list members sit
/// INSIDE structures the handed-over schemas name under their own member names, so the set
/// cannot be looked up by the member path the clause is stated at), the collection that
/// clause quotes ([`aws_validation_refusal_over_elements_quoting`], which only the request
/// can answer) and the value half of every OTHER clause
/// ([`aws_validation_refusal_over_elements_withholding`], for a refusal that withholds what
/// a `@sensitive` member submitted). A grouped clause is never asked the last question, so
/// the rules compose rather than overlap, and everything none of them covers — the grouping,
/// the envelope, the member paths, the `@pattern` rendering and every other requirement — is
/// that same body's and the framework's.
pub fn aws_validation_refusal_over_elements_stating_quoting_withholding(
    refusal: &Refusal,
    quote_pattern: impl Fn(&str) -> String,
    quoted_collection: impl Fn(&str) -> Option<String>,
    withholds_value: impl Fn(&str) -> bool,
    element_set: impl Fn(&str) -> Option<String>,
) -> Option<Refused> {
    grouped_refusal(
        refusal,
        &[],
        &quote_pattern,
        &quoted_collection,
        &|violation: &Violation| withholds_value(&violation.path),
        &element_set,
        &|_| None,
    )
}

/// [`aws_validation_refusal_over_elements_stating_quoting_withholding`], with a constraint
/// broken by one of a MAP's VALUES stated at the MAP MEMBER as well — the one entry point
/// taking all four choices this module offers.
///
/// Each is the choice one of the entry points above takes alone, composed over the one
/// [`grouped_refusal`] body: the nested requirement of a grouped clause and the collection it
/// quotes ([`aws_validation_refusal_over_elements_stating_quoting_withholding`]), the value
/// half of every other clause decided from the VIOLATION rather than from its member path
/// ([`aws_validation_refusal_over_collections_withholding_violations`], which is what a
/// service needs when the same member states its value for one requirement and withholds it
/// for another, or when which half a clause states follows the KIND of value — a blob, which
/// has no text rendering at all), and the clause a map's values earn
/// ([`aws_validation_refusal_over_collections_quoting`], built by the one layer holding the
/// request, [`crate::submitted_collections::stated_map_value_clauses`]).
///
/// A grouped clause — a list element's or a map value's — is never asked the withholding
/// question, so the rules compose rather than overlap, and everything none of them covers —
/// the grouping, the envelope, the member paths, the `@pattern` rendering and every other
/// requirement — is that same body's and the framework's.
pub fn aws_validation_refusal_over_collections_stating_quoting_withholding_violations(
    refusal: &Refusal,
    quote_pattern: impl Fn(&str) -> String,
    quoted_collection: impl Fn(&str) -> Option<String>,
    withholds_value: impl Fn(&Violation) -> bool,
    element_set: impl Fn(&str) -> Option<String>,
    map_value_clause: impl Fn(&str) -> Option<String>,
) -> Option<Refused> {
    grouped_refusal(
        refusal,
        &[],
        &quote_pattern,
        &quoted_collection,
        &withholds_value,
        &element_set,
        &map_value_clause,
    )
}

/// The constraints the ELEMENT shape of the collection member `collection` declares, in the
/// order a clause states them — for a service that renders the requirement SENTENCES itself
/// instead of delegating the whole refusal to [`aws_validation_refusal_over_elements`].
///
/// A service needs this when the clauses it states around the nested set are its own: one
/// whose refusals withhold the value a PRESENT member submitted while still stating the
/// `null` an ABSENT one is reported with cannot express that per member path, which is the
/// only decision the grouped entry points above take. It gets the same reading of the same
/// schemas they use, so the set cannot differ between the two.
///
/// `shapes` are shapes of the calling service whose own members are looked up — its
/// operation inputs, and the structures its inputs nest, since a member schema carries its
/// own traits and not the members of the shape it targets. `collection` is the member as a
/// violation path spells it (lowerCamel, [`aws_smithy_schema_server::constraints::path`]),
/// so a nested member is looked up by its own name in the shape that declares it.
///
/// `None` when no handed-over shape declares an element constraint set for that member, and
/// `None` when two of them declare DIFFERENT sets: the refusal does not say which operation
/// it came from, so a guessed set would not be known to be true of the request. A
/// `@pattern` comes back as the MODEL writes it, which leaves the rendering of the
/// expression to the caller exactly as the grouped entry points leave it.
#[must_use]
pub fn element_constraint_set(
    shapes: &[&'static Schema],
    collection: &str,
) -> Option<Vec<ViolationKind>> {
    let mut declared = shapes
        .iter()
        .filter_map(|schema| element_constraints_declared(schema, collection));
    let set = declared.next()?;
    declared.all(|other| other == set).then_some(set)
}

/// The requirement a clause states at a COLLECTION member for a constraint its ELEMENTS
/// broke: the element shape's whole declared set, nested inside
/// `Member must satisfy constraint: [ … ]`.
///
/// The wrapper lives here and nowhere else, so a service that states the clause itself
/// ([`element_constraint_set`]) and one that delegates the whole refusal
/// ([`aws_validation_refusal_over_elements`]) cannot word it differently. `requirements` are
/// the element shape's requirement sentences, in the order the clause states them.
#[must_use]
pub fn element_set_requirement(requirements: &[String]) -> String {
    format!("{ELEMENT_SET_OPEN}{}]", requirements.join(", "))
}

/// What a clause opens the VALUE shape's constraint set with, when the set is stated at the
/// MAP member whose values it is about — the map counterpart of [`ELEMENT_SET_OPEN`], and
/// the sibling of the `Map keys must satisfy constraint: …` [`map_key_refusal`] states.
const MAP_VALUE_SET_OPEN: &str = "Map value must satisfy constraint: [";

/// The requirement a clause states at a MAP member for a constraint its VALUES broke: the
/// value shape's whole declared set, nested inside
/// `Map value must satisfy constraint: [ … ]`.
///
/// The wrapper lives here for the same reason [`element_set_requirement`]'s does: the
/// grouping needs the REQUEST (the map a clause quotes is the value that member held, which
/// no violation carries), so it is made per service, while the sentence around it is one
/// text and cannot be allowed to drift per crate. `requirements` are the value shape's
/// requirement sentences — [`requirement`] over the constraints
/// [`element_constraint_set`] reads off the model — in the order the clause states them.
///
/// THE HOME for this sentence, under the same rule as [`element_set_requirement`]:
/// `sagemaker-sagemaker` and `pipes-pipes` each carry their own inlined copy, written before
/// this module had one, and are to be MIGRATED onto this one rather than copied again.
#[must_use]
pub fn map_value_set_requirement(requirements: &[String]) -> String {
    format!("{MAP_VALUE_SET_OPEN}{}]", requirements.join(", "))
}

/// What a clause opens the KEY shape's constraint set with, when the set is stated at the
/// MAP member whose keys it is about — the key counterpart of [`MAP_VALUE_SET_OPEN`].
const MAP_KEY_SET_OPEN: &str = "Map keys must satisfy constraint: [";

/// The requirement a clause states at a MAP member for a constraint its KEYS broke: the key
/// shape's whole declared set, nested inside `Map keys must satisfy constraint: [ … ]`.
///
/// THE HOME for this sentence, for the reason [`map_value_set_requirement`] is the home for
/// the value one: [`map_key_requirements_refusal`] states a whole refusal around it, while a
/// service that states its own clauses — one whose dialect this module's whole-refusal entry
/// points do not cover — needs the requirement half on its own, and the two cannot be allowed
/// to word one constraint set two ways. `requirements` are the key shape's requirement
/// sentences ([`requirement`] over the constraints it declares), in the order the clause
/// states them.
#[must_use]
pub fn map_key_set_requirement(requirements: &[String]) -> String {
    format!("{MAP_KEY_SET_OPEN}{}]", requirements.join(", "))
}

/// The LIST member a violation's path names a scalar ELEMENT of, as a grouped clause is
/// stated at — `None` for a path that names no element, and for one whose member the
/// handed-over shapes declare a MAP.
///
/// The spelling alone cannot decide it: the walk gives a list element its 1-based position
/// and a map entry the KEY the caller chose, then the same collection step after either
/// (`aws_smithy_schema_server::constraints::path`), so a key written in digits is spelled
/// exactly like a position. WHICH of the two a member is, is a property of the MODEL, and
/// that is what is read here ([`declares_map_member`]) — otherwise one constraint on one
/// member would be answered with two differently shaped refusals, the one a caller gets
/// decided by the text of their own key rather than by what the member is.
///
/// A member none of the handed-over shapes declares keeps the positional reading
/// [`crate::validation::list_of_element`] gives it: a path this model says nothing about is
/// no more a map's than a list's, and the set a grouped clause nests is read off those same
/// shapes, so there is nothing to state at it either way.
fn scalar_element_of<'p>(path: &'p str, input_schemas: &[&'static Schema]) -> Option<&'p str> {
    let collection = list_of_element(path)?;
    (!declares_map_member(input_schemas, collection)).then_some(collection)
}

/// Whether any handed-over shape declares `collection` a MAP member.
///
/// Looked up the way every other reading of these shapes looks a member up
/// ([`element_constraints_declared`]): by the member path a violation spells, over the
/// TOP-LEVEL members of the shapes in hand, since a member schema carries its own target
/// shape type and not the members of the shape it targets.
fn declares_map_member(input_schemas: &[&'static Schema], collection: &str) -> bool {
    input_schemas
        .iter()
        .flat_map(|schema| Schema::members(schema))
        .any(|member| {
            member.shape_type() == ShapeType::Map
                && member
                    .member_name()
                    .is_some_and(|name| constraints::path::member(name) == collection)
        })
}

/// The ONE body behind both grouped entry points: the framework's envelope over the
/// framework's clauses, with a violation at a list ELEMENT stated at the collection member
/// carrying the element shape's whole set, and the value half dropped from a clause that
/// states none (a collection's `@length`, or a member the caller withholds the value of).
///
/// LINEAR in the number of violations, which the walk itself bounds
/// ([`restated_violations`]): each clause is decided once, and an identical clause is
/// recognised through a set rather than by rescanning the clauses already collected.
fn grouped_refusal(
    refusal: &Refusal,
    input_schemas: &[&'static Schema],
    quote_pattern: &dyn Fn(&str) -> String,
    quoted_collection: &dyn Fn(&str) -> Option<String>,
    withholds_value: &dyn Fn(&Violation) -> bool,
    element_set: &dyn Fn(&str) -> Option<String>,
    map_value_clause: &dyn Fn(&str) -> Option<String>,
) -> Option<Refused> {
    let Refusal::Invalid(violations) = refusal else {
        return None;
    };
    let mut clauses: Vec<String> = Vec::new();
    // Dedupe through a set rather than by scanning what is already collected, so the cost
    // stays linear in the clause count.
    let mut stated: HashSet<String> = HashSet::new();
    for violation in &restated_violations(violations, quote_pattern) {
        let clause = scalar_element_of(&violation.path, input_schemas)
            .and_then(|collection| {
                // The requirement the CALLER states for that collection comes first, and
                // the set this module reads off the schemas stands for every collection it
                // does not state (see
                // [`aws_validation_refusal_over_elements_stating`]).
                let quoted = quoted_collection(collection);
                match element_set(collection) {
                    Some(requirement) => Some(stated_element_clause(
                        collection,
                        quoted.as_deref(),
                        &requirement,
                    )),
                    None => element_set_clause(
                        collection,
                        input_schemas,
                        quote_pattern,
                        quoted.as_deref(),
                    ),
                }
            })
            // A constraint one of a MAP's VALUES broke is the other collection grouping:
            // the clause the caller states at the map member, which needs the request the
            // map was carried in (see
            // [`aws_validation_refusal_over_collections_quoting`]).
            .or_else(|| map_value_clause(&violation.path))
            .or_else(|| {
                withholds_value(violation)
                    .then(|| valueless_clause(violation))
                    .flatten()
            })
            .or_else(|| collection_length_clause(violation))
            .unwrap_or_else(|| violation.message());
        // An identical clause is stated once: the member is named once however many of
        // its elements the walk reported.
        if stated.insert(clause.clone()) {
            clauses.push(clause);
        }
    }
    Some(Refused {
        code: VALIDATION_EXCEPTION.to_owned(),
        message: envelope_over(&clauses)?,
    })
}

/// `violation` with its `@pattern` requirement quoted the way the caller chose, and
/// everything else untouched.
///
/// The ONE place that mapping is made, so the two entry points cannot drift in how an
/// expression is quoted back.
fn requoted(violation: &Violation, quote_pattern: &dyn Fn(&str) -> String) -> Violation {
    match &violation.kind {
        ViolationKind::Pattern(pattern) => Violation {
            path: violation.path.clone(),
            kind: ViolationKind::Pattern(quote_pattern(pattern)),
            value: violation.value.clone(),
            sensitive: violation.sensitive,
        },
        _ => violation.clone(),
    }
}

/// The clause stated at `collection` for a constraint its elements broke, or `None` when
/// the handed-over schemas declare no single element constraint set for that member.
///
/// `quoted` is the collection as the clause quotes it, and `None` states no value at all —
/// see [`aws_validation_refusal_over_elements_quoting`].
fn element_set_clause(
    collection: &str,
    input_schemas: &[&'static Schema],
    quote_pattern: &dyn Fn(&str) -> String,
    quoted: Option<&str>,
) -> Option<String> {
    let mut declared = input_schemas
        .iter()
        .filter_map(|schema| element_requirements(schema, collection, quote_pattern));
    let set = declared.next()?;
    if declared.any(|other| other != set) {
        return None;
    }
    Some(stated_element_clause(
        collection,
        quoted,
        &element_set_requirement(&set),
    ))
}

/// The clause stated at a COLLECTION member for a constraint its ELEMENTS or its VALUES
/// broke: `Value '<the collection>' at '<member>' failed to satisfy constraint:
/// <requirement>`, and with no value at all where the service states none.
///
/// `requirement` is the nested set as [`element_set_requirement`],
/// [`map_value_set_requirement`] or [`map_key_set_requirement`] wrote it.
///
/// `pub` for the same reason [`requirement`] and [`envelope_over`] are: a service whose
/// refusal this module's whole-refusal entry points cannot state — one that words its own
/// clauses in a PRE-DISPATCH layer, because the order it states them in, the members whose
/// value it withholds or the prose it answers some of them with are its own — still has to
/// spell a grouped clause the way every other service spells one, and a clause re-spelled
/// per crate is how one sentence comes to differ between two services.
#[must_use]
pub fn collection_clause(collection: &str, quoted: Option<&str>, requirement: &str) -> String {
    stated_element_clause(collection, quoted, requirement)
}

/// The clause stated at `collection` for `requirement`, the nested requirement its elements
/// have to satisfy: the ONE place a grouped clause is spelled, whether the set came off the
/// schemas or from the caller.
///
/// The value half is the framework's own spelling of one, so a grouped clause reads like a
/// clause about a member the walk reported; `quoted` is the collection as the clause quotes
/// it, and `None` states no value at all.
fn stated_element_clause(collection: &str, quoted: Option<&str>, requirement: &str) -> String {
    let stated_value = match quoted {
        Some(value) => format!("Value '{value}' at"),
        None => "Value at".to_string(),
    };
    format!("{stated_value} '{collection}' failed to satisfy constraint: {requirement}")
}

/// Every requirement the ELEMENT shape of `input_schema`'s `collection` member declares, in
/// the order a clause states them, or `None` when that member is not a collection of
/// constrained scalars.
///
/// Every sentence is the framework's own ([`requirement`]) over the constraints
/// [`element_constraints_declared`] read off the model, so a requirement nested into a
/// collection clause reads exactly like one a reported member gets.
fn element_requirements(
    input_schema: &Schema,
    collection: &str,
    quote_pattern: &dyn Fn(&str) -> String,
) -> Option<Vec<String>> {
    let declared = element_constraints_declared(input_schema, collection)?;
    Some(
        declared
            .into_iter()
            .map(|kind| match kind {
                // The CHECK used the model's pattern as written; only the rendering of the
                // expression is the caller's choice.
                ViolationKind::Pattern(pattern) => {
                    requirement(ViolationKind::Pattern(quote_pattern(&pattern)))
                }
                other => requirement(other),
            })
            .collect(),
    )
}

/// Every constraint the ELEMENT shape of `input_schema`'s `collection` member declares, in
/// the order a clause states them, or `None` when that member is not a collection of
/// constrained scalars.
///
/// The ORDER is the one AWS's element-constraint clauses state: the `@length` maximum, then
/// its minimum, then the numeric bounds the same way, then the `@pattern`, then an
/// enumerated value set. A `@length` with no declared minimum states `0`, the smallest
/// length a Smithy `@length` can bound. A `@pattern` is carried as the MODEL writes it, so
/// whoever states it chooses the rendering of the expression.
fn element_constraints_declared(
    input_schema: &Schema,
    collection: &str,
) -> Option<Vec<ViolationKind>> {
    let member = input_schema.members().iter().find(|member| {
        member
            .member_name()
            .is_some_and(|name| constraints::path::member(name) == collection)
    })?;
    let traits = constraint_trait::<ElementConstraintsTrait>(
        member.traits()?,
        &ElementConstraintsTrait::TRAIT_ID,
    )?
    .inner();

    let mut declared: Vec<ViolationKind> = Vec::new();
    if let Some(length) = constraint_trait::<LengthTrait>(traits, &LengthTrait::TRAIT_ID) {
        if let Some(max) = length.max {
            declared.push(ViolationKind::MaxLength(max));
        }
        declared.push(ViolationKind::MinLength(length.min.unwrap_or(0)));
    }
    if let Some(range) = constraint_trait::<RangeTrait>(traits, &RangeTrait::TRAIT_ID) {
        if let Some(max) = range.max {
            declared.push(ViolationKind::MaxValue(rendered_bound(max)));
        }
        if let Some(min) = range.min {
            declared.push(ViolationKind::MinValue(rendered_bound(min)));
        }
    }
    if let Some(pattern) = constraint_trait::<PatternTrait>(traits, &PatternTrait::TRAIT_ID) {
        declared.push(ViolationKind::Pattern(pattern.regex.to_owned()));
    }
    if let Some(allowed) = constraint_trait::<EnumTrait>(traits, &EnumTrait::TRAIT_ID) {
        let values: Vec<String> = allowed.values.iter().map(|value| (*value).to_owned()).collect();
        declared.push(ViolationKind::EnumValue(values));
    }
    (!declared.is_empty()).then_some(declared)
}

/// One constraint trait off a trait map, downcast to the type carrying its bounds.
fn constraint_trait<'map, T: 'static>(traits: &'map TraitMap, id: &ShapeId) -> Option<&'map T> {
    traits.get(id)?.as_any().downcast_ref::<T>()
}

/// A `@range` bound as a requirement displays it: an integral bound without a trailing
/// `.0`, a fractional one with its decimals — the rendering the framework's own clause
/// carries, so a bound read off the model and one read off a violation agree.
///
/// `{bound:.0}` rather than a cast through `i64`, which SATURATES: a bound past `i64`'s
/// magnitude would otherwise advertise `i64::MAX` instead of what the model declares.
fn rendered_bound(bound: f64) -> String {
    if bound.fract() == 0.0 && bound.is_finite() {
        format!("{bound:.0}")
    } else {
        format!("{bound}")
    }
}

/// The framework's envelope over clauses this module stated rather than over violations.
///
/// The count word and the separator are the framework's: they are read back out of
/// [`envelope`]'s own rendering over as many placeholder violations as there are clauses,
/// so neither is spelled here and a grouped refusal cannot drift from an ungrouped one.
/// `None` for no clause at all, exactly as [`envelope`] answers for no violation.
///
/// `pub` for the same reason [`requirement`] is: a service whose clauses this module's
/// whole-refusal entry points cannot state words them itself and still has to put them in
/// AWS's envelope, and an envelope re-spelled per crate is how `1 validation error
/// detected: ` comes to differ between two services.
#[must_use]
pub fn envelope_over(clauses: &[String]) -> Option<String> {
    let placeholder = Violation {
        path: String::new(),
        kind: ViolationKind::MissingRequiredMember,
        value: None,
        sensitive: false,
    };
    let rendered = envelope(&vec![placeholder.clone(); clauses.len()])?;
    let stated = placeholder.message();
    let (prefix, rest) = rendered.split_once(&stated)?;
    // With every placeholder identical, whatever sits between the first two is the
    // separator; one clause needs none.
    let separator = rest.split_once(&stated).map_or("", |(between, _)| between);
    Some(format!("{prefix}{}", clauses.join(separator)))
}

#[cfg(test)]
mod tests;
