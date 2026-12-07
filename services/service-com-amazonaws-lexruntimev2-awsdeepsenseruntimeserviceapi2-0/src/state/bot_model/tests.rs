// SPDX-License-Identifier: CC0-1.0

//! The sentence this module hands an operation for a `botId`/`botAliasId` pair
//! that resolves to no alias of that bot — the one refusal of this service whose
//! message has variable parts, so what it renders is worth pinning on its own.
//! The resolution itself is driven end to end over HTTP in
//! `tests/all/bot_addressing.rs`, against a bot the control plane built.

use super::*;

/// RULE: the sentence names the two ids the request addressed the alias by, in
/// that order, and the text after them is fixed — so it is the same sentence
/// whatever the ids, and never the sentence a locale with no built model gets.
#[test]
fn an_unresolved_pair_is_stated_as_the_pair_the_request_carried() {
    // (case, botId, botAliasId) — the rows differ along the character classes
    // and the case of the two ids, which the modelled `Id` (ten `[0-9a-zA-Z]`)
    // and `BotAliasId` (`^(\bTSTALIASID\b|[0-9a-zA-Z]+)$`) admit.
    let rows: [(&str, &str, &str); 4] = [
        ("a minted bot id and the test alias", "BOTIDBOTID", "TSTALIASID"),
        ("an alias id of no alias", "BOTIDBOTID", "XXXXXXXXXX"),
        ("ids of digits", "0123456789", "9876543210"),
        ("lower-case ids", "zzzzzzzzzz", "liveailas1"),
    ];

    for (case, bot_id, bot_alias_id) in rows {
        let actual = bot_alias_not_valid_message(bot_id, bot_alias_id);
        let expected =
            format!("{bot_id}/{bot_alias_id} is not a valid BotId/BotAliasId combination.");
        assert_eq!(
            actual, expected,
            "case {case:?}: expected {expected:?}, got {actual:?}"
        );
        assert_ne!(
            actual, BOT_LOCALE_NOT_VALID_MESSAGE,
            "case {case:?}: an unresolved pair must not be stated as a locale with no built \
             model, got {actual:?}"
        );
    }
}

/// The slot the reading below resolves against: a slot type of two declared
/// values, one of them spelled in more than one way and one of several words.
fn slot(resolution_strategy: &str) -> ModelSlot {
    ModelSlot {
        name: "Size".to_string(),
        required: true,
        prompt_messages: Vec::new(),
        max_retries: 2,
        failure_messages: Vec::new(),
        slot_type: Some(ModelSlotType {
            resolution_strategy: resolution_strategy.to_string(),
            values: vec![
                ModelSlotTypeValue {
                    value: "large".to_string(),
                    synonyms: vec!["big".to_string(), "extra large".to_string()],
                },
                ModelSlotTypeValue {
                    value: "small".to_string(),
                    synonyms: Vec::new(),
                },
            ],
        }),
        allow_multiple_values: false,
        built_in_slot_type: None,
        obfuscated: false,
        sub_slots: Vec::new(),
        elicitation_code_hook: None,
        capture_code_hook: None,
    }
}

/// RULE: what a user said resolves to the value the slot type declares for it,
/// compared without regard to case or to the punctuation around a word, and
/// taken from inside a sentence as readily as from words said alone — while
/// words the slot type declares nowhere resolve to nothing under
/// `TopResolution` and stand as said under the strategy that "returns the value
/// entered by the user".
#[test]
fn what_was_said_resolves_to_the_value_the_slot_type_declares_for_it() {
    // (case, what was said, the interpreted value under TopResolution, the
    // original value it reports)
    //
    // The rows span what the rule generalises over: the declared value itself, a
    // synonym of it, a synonym of several words, the case it was typed in, the
    // punctuation around it, a value said inside a sentence, and words the slot
    // type declares nowhere.
    /// One row: the case, what was said, and the value/original pair it resolves
    /// to under `TopResolution`, or `None` where it resolves to nothing.
    type Row = (&'static str, &'static str, Option<(&'static str, &'static str)>);
    let rows: [Row; 8] = [
        ("the declared value itself", "large", Some(("large", "large"))),
        ("a synonym of it", "big", Some(("large", "big"))),
        (
            "a synonym of several words",
            "extra large",
            Some(("large", "extra large")),
        ),
        ("the value in capitals", "LARGE", Some(("large", "LARGE"))),
        (
            "the value with punctuation around it",
            "large!",
            Some(("large", "large!")),
        ),
        (
            "the value said inside a sentence",
            "make it a large one please",
            Some(("large", "large")),
        ),
        (
            // Not cited by any one case: the longest declared spelling wins, so a
            // synonym of several words is read as the one value it is.
            "a sentence naming the longer synonym",
            "I would like an extra large one",
            Some(("large", "extra large")),
        ),
        ("words the slot type declares nowhere", "enormous", None),
    ];

    for (case, said, expected) in rows {
        let top_resolution =
            resolve_slot_value(&slot(RESOLUTION_STRATEGY_TOP_RESOLUTION), said);
        let reported = top_resolution.as_ref().map(|value| {
            (
                value.interpreted_value.as_str(),
                value.original_value.as_deref().unwrap_or_default(),
            )
        });
        assert_eq!(
            reported, expected,
            "case {case:?}: expected {expected:?} under TopResolution, got {top_resolution:?}"
        );

        // The other strategy "returns the value entered by the user", so the
        // words stand whatever the slot type declares — and the canonical value,
        // where the words ARE one, is reported beside them as the resolution.
        let original_value = resolve_slot_value(&slot("OriginalValue"), said)
            .unwrap_or_else(|| panic!("case {case:?}: the words entered stand as the value"));
        assert_eq!(
            original_value.interpreted_value, said,
            "case {case:?}: expected the words entered, got {original_value:?}"
        );
    }
}

/// One plain-text message a bot author wrote on a step's response.
fn authored_message(text: &str) -> Message {
    Message {
        content: Some(text.to_string()),
        content_type: "PlainText".to_string(),
        image_response_card: None,
    }
}

/// RULE: the branch of a step's `postCodeHookSpecification` that follows one
/// dialog pass is decided by how THAT RUN ended — the failure response only for
/// a run that left the intent failed, the success response for every run that
/// did not, however far the dialog it handed back had got — and the three
/// branches are alternatives, so the response for one outcome never plays for
/// another.
#[test]
fn the_branch_a_step_plays_follows_the_run_and_not_the_dialog() {
    let step = CodeHookStep {
        enabled: true,
        invocation_label: Some("validate".to_string()),
        success_messages: vec![authored_message("validated")],
        failure_messages: vec![authored_message("could not validate")],
        timeout_messages: vec![authored_message("took too long to validate")],
    };
    // The rows span the two outcomes a run that ANSWERED reaches, each against a
    // step that authored every response and against one that authored none.
    let rows: [(&str, HookRun, &str); 2] = [
        ("a run that left the dialog standing", HookRun::Succeeded, "validated"),
        ("a run that left the intent failed", HookRun::Failed, "could not validate"),
    ];

    for (case, run, expected) in rows {
        let played: Vec<String> = step
            .post_code_hook_messages(run)
            .iter()
            .filter_map(|message| message.content.clone())
            .collect();
        assert_eq!(
            played,
            vec![expected.to_string()],
            "case {case:?}: expected the branch {expected:?}, got {played:?}"
        );

        // A step the bot authored no response on plays nothing for either run:
        // the branch is selected, never invented.
        let silent = CodeHookStep {
            success_messages: Vec::new(),
            failure_messages: Vec::new(),
            timeout_messages: Vec::new(),
            ..step.clone()
        };
        assert!(
            silent.post_code_hook_messages(run).is_empty(),
            "case {case:?}: a step with no authored response must play nothing, got {:?}",
            silent.post_code_hook_messages(run)
        );
    }
}
