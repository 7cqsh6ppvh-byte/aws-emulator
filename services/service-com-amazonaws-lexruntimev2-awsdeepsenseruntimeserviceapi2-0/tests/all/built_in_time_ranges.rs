// SPDX-License-Identifier: CC0-1.0

//! What a slot of the built-in `AMAZON.Time` type holds for a time RANGE.
//!
//! RULE: a built-in slot type reports the NORMALIZED reading of what was said as
//! `Value$interpretedValue`, "the value that Amazon Lex V2 determines for the
//! slot", with the candidate readings in `Value$resolvedValues` ("the first value
//! matches the interpretedValue"); for `AMAZON.Time` a reading that names a RANGE
//! of the day rather than one time in it is normalized to the CODE published for
//! that range, since a range names a span and there is nothing on the clock to
//! report. Words that are no value of the type fill nothing, so the dialog goes
//! on asking.
//!
//! The rows span what the rule generalises over: which range was named (each of
//! the four the type publishes, so the suite is not about the one the report
//! cited), how it was said (the range word on its own, and with the words a user
//! carries around it), the case it was written in, and words that are no value of
//! the type at all — beside a clock reading, which still reports the time it
//! names.
//!
//! Every bot is AUTHORED through the Lex Models V2 control plane mounted beside
//! the runtime, and every row answers a slot elicitation over `RecognizeText` and
//! reads the conversation back with `GetSession`, so what is asserted is the value
//! the turn STORED and not one rendering of it.

use serde_json::json;

use crate::built_in_slot_values::{built_bot, slot_value, SLOT};
use crate::harness::Emulator;
use crate::recognize_text_nlu::say;

/// The built-in type every row here names.
const AMAZON_TIME: &str = "AMAZON.Time";

/// The utterance that opens the intent the rows elicit the slot of
/// ([`crate::built_in_slot_values`] authors it).
const UTTERANCE: &str = "book a table";

/// One row: what was said for the slot, and the value the slot must then hold —
/// the interpreted value and the resolutions, or `None` for words that are no
/// value of the type.
struct Row {
    case: &'static str,
    said: &'static str,
    due: Option<(&'static str, &'static [&'static str])>,
}

/// RULE: a time range is normalized to its published code, and the words a user
/// says around the range name do not change which range it is.
#[tokio::test]
async fn a_time_range_resolves_to_the_code_published_for_it() {
    // The codes are the ones the `AMAZON.Time` built-in slot type reference
    // publishes for a range: MO (morning), AF (afternoon), EV (evening), NI
    // (night).
    let rows: [Row; 9] = [
        Row {
            case: "the morning range as a user says it",
            said: "in the morning",
            due: Some(("MO", &["MO"])),
        },
        Row {
            case: "the morning range as the one word for it",
            said: "morning",
            due: Some(("MO", &["MO"])),
        },
        Row {
            case: "the afternoon range",
            said: "this afternoon",
            due: Some(("AF", &["AF"])),
        },
        Row {
            case: "the evening range",
            said: "in the evening",
            due: Some(("EV", &["EV"])),
        },
        Row {
            case: "the night range",
            said: "at night",
            due: Some(("NI", &["NI"])),
        },
        Row {
            case: "a range written in another case",
            said: "In The Morning",
            due: Some(("MO", &["MO"])),
        },
        Row {
            // Words that are no value of the type at all: no range it publishes, and
            // nothing on the clock either.
            case: "words that name no time",
            said: "gravel",
            due: None,
        },
        Row {
            // The range reading does not swallow the clock: a reading that names
            // one time still reports that time.
            case: "a clock reading with its meridiem",
            said: "3:30 pm",
            due: Some(("15:30", &["15:30"])),
        },
        Row {
            case: "an hour the clock face reads two ways",
            said: "7",
            due: Some(("07:00", &["07:00", "19:00"])),
        },
    ];

    let emulator = Emulator::new();
    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let bot = built_bot(&emulator, &format!("TimeRangeBot{index}"), AMAZON_TIME).await;
        let session = format!("time-range-{index}");

        let opened = say(&emulator, &bot, &session, UTTERANCE).await;
        assert_eq!(
            opened.pointer("/sessionState/dialogAction/slotToElicit"),
            Some(&json!(SLOT)),
            "case {case:?}: the opening turn must elicit the slot, got {opened}"
        );

        let answered = say(&emulator, &bot, &session, row.said).await;
        let state = answered
            .get("sessionState")
            .unwrap_or_else(|| panic!("case {case:?}: the turn must report a sessionState"));
        let got = slot_value(state);

        let Some((interpreted, resolved)) = row.due else {
            assert!(
                got.is_none(),
                "case {case:?}: {:?} is no value of {AMAZON_TIME}, so the slot must stay \
                 unfilled, got {got:?}",
                row.said
            );
            assert_eq!(
                answered.pointer("/sessionState/dialogAction/slotToElicit"),
                Some(&json!(SLOT)),
                "case {case:?}: an answer that filled nothing leaves the slot being elicited, \
                 got {answered}"
            );
            continue;
        };

        let (got_interpreted, got_original, got_resolved) = got.clone().unwrap_or_else(|| {
            panic!("case {case:?}: {:?} must fill the slot, got {answered}", row.said)
        });
        assert_eq!(
            (got_interpreted.as_str(), got_original.as_str()),
            (interpreted, row.said),
            "case {case:?}: expected the normalized reading beside the words the user said, \
             got {got:?}"
        );
        let got_resolved_refs: Vec<&str> = got_resolved.iter().map(String::as_str).collect();
        assert_eq!(
            got_resolved_refs.as_slice(),
            resolved,
            "case {case:?}: expected the resolutions {resolved:?} with the interpreted value \
             first, got {got_resolved:?}"
        );

        // ROUND TRIP: the value is the session's, so the conversation reads back
        // with it.
        let read = emulator.send("GET", &bot.session(&session), None).await;
        assert_eq!(
            read.status,
            200,
            "case {case:?}: the session must read back, got {} {:?}",
            read.status,
            String::from_utf8_lossy(&read.body)
        );
        let stored = read.json();
        let stored_state = stored
            .get("sessionState")
            .unwrap_or_else(|| panic!("case {case:?}: GetSession must report a sessionState"));
        assert_eq!(
            slot_value(stored_state),
            got,
            "case {case:?}: GetSession must report the value the turn stored, got {stored}"
        );
    }
}
