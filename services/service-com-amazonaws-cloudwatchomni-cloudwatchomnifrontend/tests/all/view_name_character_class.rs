// SPDX-License-Identifier: CC0-1.0

//! Which CHARACTERS a view name may carry, position by position.
//!
//! `ViewName`'s `@pattern` is the whole rule a view name is held to, and the expression a
//! constraint violation advertises is that same pattern — so the characters the class
//! states, the characters the front door admits and the characters the advertised expression
//! admits are ONE set, at every position of the name.
//!
//! `view_name_rule` drives that rule over a table of whole names and over the four
//! operations that carry the member, and this suite shares its constants and helpers rather
//! than restating them. What it adds is the one dimension a table of names cannot cover:
//! EVERY character, at each of the three positions the expression treats differently —
//!
//! * the character right after the `view.` prefix, which the expression's `[a-z0-9]` term
//!   decides;
//! * a character among the trailing characters, decided by the trailing class
//!   `[a-z0-9._-]`;
//! * the character in final position, which the trailing class decides as well — the class
//!   is positional only in its first term, so a separator is admitted at the end exactly as
//!   it is in the middle.
//!
//! Every row is decided three ways and the three have to agree: by the class the member
//! states, by the front door, and by the expression read out of a real refusal and compiled
//! as the regex a client would compile. A character the class holds and the door refuses, a
//! character the class excludes and the door takes, or a class narrower in the message than
//! at the door — the last of which makes a client-side pre-check reject names the service
//! serves — fails the row naming that character and its position.
//!
//! A name the front door admits is read back through `GetView`, which carries the same
//! member, so an admitted name is one a client can use rather than one that merely passes
//! the boundary.

use service_com_amazonaws_cloudwatchomni_cloudwatchomnifrontend as omni;

use omni::ops::types::{
    CreateViewOutput, GetViewInput, GetViewOutput, CREATE_VIEW_INPUT_SCHEMA, GET_VIEW_INPUT_SCHEMA,
};

use super::validation_message_wording::error_envelope;
use super::view_lifecycle::{create_input, Omni};
use super::view_name_rule::{
    decoded, pattern_message, refusal_message, DEFINITION, PATTERN_REQUIREMENT,
    VALIDATION_EXCEPTION, VALIDATION_STATUS,
};

/// Where in the name the swept character sits. The expression states two classes — one for
/// the character right after the prefix, one for every character after that — so these are
/// the positions that can differ.
#[derive(Debug, Clone, Copy)]
enum Position {
    /// Directly after the `view.` prefix.
    AfterPrefix,
    /// Among the trailing characters, with admitted characters on both sides of it.
    AmongTrailing,
    /// The last character of the name.
    Final,
}

impl Position {
    /// A name whose ONLY questionable character is `candidate`, at this position. Every
    /// other character is drawn from the class, and the name's length sits inside the
    /// published `@length` bounds (6..256), so the pattern is the only constraint a refusal
    /// can rest on. The three forms differ before the swept character, so no two rows of the
    /// sweep ask for the same name.
    fn name(self, candidate: char) -> String {
        match self {
            // `view.` plus the one character: the shortest name the length bound admits.
            Position::AfterPrefix => format!("view.{candidate}"),
            Position::AmongTrailing => format!("view.m{candidate}0z"),
            Position::Final => format!("view.l0z{candidate}"),
        }
    }

    /// Whether `ViewName`'s expression admits `candidate` at this position: the `[a-z0-9]`
    /// term right after the prefix, the `[a-z0-9._-]` trailing class everywhere after it
    /// (from `smithy_query(query="shape",shape="ViewName")`).
    fn admits(self, candidate: char) -> bool {
        let alphanumeric = candidate.is_ascii_lowercase() || candidate.is_ascii_digit();
        match self {
            Position::AfterPrefix => alphanumeric,
            Position::AmongTrailing | Position::Final => {
                alphanumeric || matches!(candidate, '.' | '_' | '-')
            }
        }
    }
}

/// Every position the sweep runs at.
const POSITIONS: [Position; 3] = [
    Position::AfterPrefix,
    Position::AmongTrailing,
    Position::Final,
];

/// The characters each position is swept with: every printable ASCII character — so the
/// whole of the class the member states, and every neighbour of it — plus characters from
/// outside ASCII, which no term of the expression admits anywhere.
fn candidates() -> Vec<char> {
    let printable_ascii = (0x20_u8..=0x7e).map(char::from);
    let beyond_ascii = ['\t', 'é', 'Ä', 'ß', 'ı', '中', 'Α', '０'];
    printable_ascii.chain(beyond_ascii).collect()
}

/// Ask `CreateView` for `name` over the rpcv2Cbor wire and report whether it was admitted.
/// A refusal is required to be the modelled pattern violation, so "not admitted" always
/// means the boundary decided the NAME, and an admitted name is read back through the
/// reader that carries the same member.
async fn name_is_served(omni: &Omni, case: &str, name: &str) -> bool {
    let (status, body) = omni
        .over_the_wire(
            "CreateView",
            CREATE_VIEW_INPUT_SCHEMA,
            &create_input(name, DEFINITION),
        )
        .await;
    if status != 200 {
        let (code, message) = error_envelope(case, &body);
        assert_eq!(
            (status, code.as_str(), message.as_str()),
            (
                VALIDATION_STATUS,
                VALIDATION_EXCEPTION,
                pattern_message("name").as_str()
            ),
            "case {case:?}: a refused name must earn the pattern violation, got {status} \
             {code:?}: {message:?}"
        );
        return false;
    }

    let created: CreateViewOutput = decoded(case, "CreateView", &body);
    assert_eq!(
        created.name, name,
        "case {case:?}: the created view must carry the name it was given, got {created:?}"
    );

    // An admitted name has to be usable, not merely accepted: the reader carries the same
    // member, so it resolves the name the create persisted.
    let (status, body) = omni
        .over_the_wire(
            "GetView",
            GET_VIEW_INPUT_SCHEMA,
            &GetViewInput {
                name: name.to_string(),
            },
        )
        .await;
    assert_eq!(
        status,
        200,
        "case {case:?}: GetView must resolve the name CreateView persisted, got {status}: {:?}",
        String::from_utf8_lossy(&body)
    );
    let read: GetViewOutput = decoded(case, "GetView", &body);
    assert_eq!(
        (read.name.as_str(), read.definition.as_str()),
        (name, DEFINITION),
        "case {case:?}: GetView must answer with the persisted view, got {read:?}"
    );
    true
}

#[tokio::test]
async fn each_position_admits_exactly_the_characters_the_member_states() {
    let omni = Omni::new();

    // What a client reads: the expression quoted in the message of a real refusal, compiled
    // as the regex it is and anchored the way the member anchors it. An upper-case trailing
    // character is outside every term of the class, so this row is a refusal whatever
    // punctuation the class carries.
    let message = refusal_message(&omni, "the advertised expression", "CreateView", "view.Sales")
        .await;
    let (_, advertised) = message
        .rsplit_once(PATTERN_REQUIREMENT)
        .unwrap_or_else(|| panic!("the refusal must state a pattern requirement, got {message:?}"));
    let compiled = regex::Regex::new(&format!("^{advertised}$"))
        .unwrap_or_else(|error| panic!("the advertised expression must compile: {error}"));

    let candidates = candidates();
    for position in POSITIONS {
        let mut served = Vec::new();
        let mut stated = Vec::new();
        for &candidate in &candidates {
            let name = position.name(candidate);
            let case = format!("{candidate:?} at {position:?} ({name:?})");
            if position.admits(candidate) {
                stated.push(candidate);
            }
            let serves = name_is_served(&omni, &case, &name).await;
            assert_eq!(
                serves,
                compiled.is_match(&name),
                "case {case:?}: the expression the refusal advertises must decide the name as \
                 the front door did (served: {serves})"
            );
            if serves {
                served.push(candidate);
            }
        }
        assert_eq!(
            served, stated,
            "position {position:?}: the characters the front door serves must be exactly the \
             class the member states, got {served:?}"
        );
    }
}
