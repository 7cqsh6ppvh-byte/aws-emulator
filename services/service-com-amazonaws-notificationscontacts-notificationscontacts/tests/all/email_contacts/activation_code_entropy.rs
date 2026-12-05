// SPDX-License-Identifier: CC0-1.0

//! Where the bytes of an activation code come from, as far as a caller can observe it.
//!
//! RULE: the value this service MINTS AND WITHHOLDS — the activation code, which the
//! real service delivers only to the mailbox the contact names and which presenting is
//! what proves a caller reached that mailbox — is drawn from the system's random
//! generator, uniformly over the whole space its modelled shape describes, so nothing
//! about the call that minted it (which store served it, how many calls that store had
//! already served, when it ran) narrows what the code is. A public identifier the
//! service hands back to its caller is not such a value and is not what this suite is
//! about.
//!
//! The space is the modelled `Token`'s: `len 7..7`, `^[a-z0-9]{7}$`, `@sensitive`
//! (`smithy_query(query="shape",shape="Token")`) — 36 characters in each of 7
//! positions.
//!
//! A child module of the email-contact suite rather than a suite of its own, so it
//! drives that one harness — the store is the only place a code exists, because the
//! service never puts one on the wire — rather than growing a second copy of it.
//!
//! What a test CAN observe of a draw is its results, so the cases below assert the
//! properties the rule implies over a SAMPLE of codes taken under conditions that
//! differ along everything a draw might otherwise depend on: which store served the
//! send, how much that store had already done, which contact the code belongs to, and
//! whether the send was a contact's first or one superseding an outstanding code. Every
//! bound is left an enormous margin, so a passing draw is not a lucky one: see each
//! assertion.

use std::collections::BTreeSet;

use service_com_amazonaws_notificationscontacts_notificationscontacts::state::{
    fresh_activation_code, ACTIVATION_CODE_LEN,
};

use crate::email_contacts::{activate, create_ok, emulator, get_ok, issued_code, list, send_code};

/// The characters the modelled `Token` pattern `^[a-z0-9]{7}$` admits, written out so a
/// case can ask which of them a sample of codes actually used. Source: the pattern of
/// `smithy_query(query="shape",shape="Token")` — the 26 lowercase ASCII letters
/// followed by the 10 ASCII digits.
const TOKEN_ALPHABET: &str = "abcdefghijklmnopqrstuvwxyz0123456789";

/// How many independent emulators — each with its own store, so each starting from the
/// same empty state the last one started from — the sample below is taken across.
const STORES: usize = 8;

/// How many contacts of one store the sample sends to.
const CONTACTS_PER_STORE: usize = 2;

/// How many sends each of those contacts takes, each superseding the code the last one
/// left outstanding.
const SENDS_PER_CONTACT: usize = 8;

/// The fewest DISTINCT characters each of the 7 positions must take across the sample.
///
/// The sample holds `STORES * CONTACTS_PER_STORE * SENDS_PER_CONTACT` codes, so a
/// uniform draw leaves a position expected to show all but a small fraction of the 36;
/// this asks for well under that, which no draw with structure in a position (a fixed
/// character, a counter, a timestamp field) could satisfy.
const MIN_DISTINCT_PER_POSITION: usize = 20;

/// How many codes the case that mints them straight from the service's own minter
/// takes. Large enough that a uniform draw leaves every one of the 36 characters
/// expected in every one of the 7 positions many times over, and small enough that the
/// case is a handful of milliseconds.
const DIRECT_DRAWS: usize = 2_048;

/// One code per row of the sample, with the label of the condition it was drawn under.
async fn sampled_codes() -> Vec<(String, String)> {
    let mut sampled = Vec::new();
    for store in 0..STORES {
        // A fresh emulator: its store has served nothing, so whatever a draw might read
        // off the store is in the same state it was in for every other row with this
        // ordinal.
        let em = emulator();
        for contact in 0..CONTACTS_PER_STORE {
            let name = format!("sample-{store}-{contact}");
            let arn = create_ok(&em, &name, &format!("{name}@example.com")).await;
            for send in 0..SENDS_PER_CONTACT {
                // Sends follow one another with nothing in between, so rows land as
                // close together in time as this host allows.
                let case = format!("store {store}, contact {contact}, send {send}");
                let (status, body) = send_code(&em, &arn).await;
                assert_eq!(
                    status, 200,
                    "case {case:?}: the send must mint an activation code, got {status} / {body:?}"
                );
                let code = issued_code(&em, &arn).unwrap_or_else(|| {
                    panic!("case {case:?}: the send must persist a code on the contact")
                });
                sampled.push((case, code));
            }
        }
    }
    sampled
}

/// Assert that `code` is a value the modelled `Token` admits.
fn assert_is_a_modelled_token(case: &str, code: &str) {
    assert_eq!(
        code.chars().count(),
        ACTIVATION_CODE_LEN,
        "case {case:?}: a code is {ACTIVATION_CODE_LEN} characters, got {code:?}"
    );
    assert!(
        code.chars().all(|c| TOKEN_ALPHABET.contains(c)),
        "case {case:?}: every character of a code is one of {TOKEN_ALPHABET:?}, got {code:?}"
    );
}

#[tokio::test]
async fn no_two_sends_anywhere_mint_the_same_code() {
    let sampled = sampled_codes().await;

    let mut seen: BTreeSet<&str> = BTreeSet::new();
    for (case, code) in &sampled {
        assert_is_a_modelled_token(case, code);
        assert!(
            seen.insert(code.as_str()),
            "case {case:?}: a code drawn from the system's random generator over the \
             36^{ACTIVATION_CODE_LEN} the modelled pattern describes repeats a value \
             only by coincidence far rarer than this sample of {} codes could show, so \
             {code:?} appearing twice means the draw is a function of the call rather \
             than of randomness",
            sampled.len()
        );
    }
}

#[tokio::test]
async fn the_sample_spreads_over_the_whole_modelled_space() {
    let sampled = sampled_codes().await;

    // Every character the modelled pattern admits is used somewhere in the sample: a
    // draw that reached only part of the alphabet would leave a guess a smaller space
    // to cover than the pattern advertises. With this many codes a uniform draw misses
    // a character with probability far below one in a billion.
    let used: BTreeSet<char> = sampled
        .iter()
        .flat_map(|(_, code)| code.chars())
        .collect();
    for expected in TOKEN_ALPHABET.chars() {
        assert!(
            used.contains(&expected),
            "case {expected:?}: the modelled pattern admits it, so a uniform draw over \
             the alphabet uses it somewhere in {} codes; the sample used only {:?}",
            sampled.len(),
            used.iter().collect::<String>()
        );
    }

    // ... and it is spread that way in EVERY position, not only in the code as a whole:
    // a position carrying a constant, a sequence number or a field of a clock reading
    // would show only a few characters here.
    for position in 0..ACTIVATION_CODE_LEN {
        let at_position: BTreeSet<char> = sampled
            .iter()
            .filter_map(|(_, code)| code.chars().nth(position))
            .collect();
        assert!(
            at_position.len() >= MIN_DISTINCT_PER_POSITION,
            "case {position}: position {position} of {} codes must take at least \
             {MIN_DISTINCT_PER_POSITION} of the 36 characters the pattern admits, got \
             {} ({:?})",
            sampled.len(),
            at_position.len(),
            at_position.iter().collect::<String>()
        );
    }
}

#[tokio::test]
async fn the_first_code_of_a_store_does_not_follow_from_the_store_being_fresh() {
    // Rows: the FIRST send of a store that has done nothing else, over independent
    // stores. Every row runs the identical call sequence against identical state, so
    // anything the draw read off the store or off the sequence of calls would make the
    // rows agree; what the rule requires is that they differ.
    let mut first_codes: Vec<(String, String)> = Vec::new();
    for store in 0..STORES * 3 {
        let em = emulator();
        let name = format!("first-{store}");
        let arn = create_ok(&em, &name, &format!("{name}@example.com")).await;
        let case = format!("fresh store {store}");
        let (status, body) = send_code(&em, &arn).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the send must mint an activation code, got {status} / {body:?}"
        );
        let code = issued_code(&em, &arn)
            .unwrap_or_else(|| panic!("case {case:?}: the send must persist a code"));
        assert_is_a_modelled_token(&case, &code);
        first_codes.push((case, code));
    }

    let distinct: BTreeSet<&str> = first_codes.iter().map(|(_, code)| code.as_str()).collect();
    assert_eq!(
        distinct.len(),
        first_codes.len(),
        "the first code of a fresh store must not be reconstructible from the store \
         being fresh, so {} independent stores must mint {} different codes; got {:?}",
        first_codes.len(),
        first_codes.len(),
        first_codes
    );
}

#[tokio::test]
async fn the_code_reaches_no_answer_the_service_gives() {
    let em = emulator();

    // Rows: every answer this service gives about a contact that holds an outstanding
    // code — the send itself, the single-contact read, the listing, a refused
    // activation and the successful one. The code is withheld from all of them, which
    // is what makes drawing it from the system's randomness the thing that protects the
    // contact: an answer that carried it would hand it to the caller instead.
    let arn = create_ok(&em, "withheld", "withheld@example.com").await;
    let (status, send_body) = send_code(&em, &arn).await;
    assert_eq!(status, 200, "the send must succeed, got {status} / {send_body:?}");
    let code = issued_code(&em, &arn).expect("the send must persist a code");

    let contact = get_ok(&em, &arn).await;
    let (_, listed) = list(&em, "").await;
    // A code that is not the issued one: seven digits, so the modelled pattern admits
    // it and only stored state can tell it apart.
    let wrong = "0000000";
    assert_ne!(wrong, code.as_str(), "the wrong-code row must differ from the issued code");
    let (_, refused) = activate(&em, &arn, wrong).await;
    let (_, activated) = activate(&em, &arn, &code).await;

    for (case, answer) in [
        ("SendActivationCode", &send_body),
        ("GetEmailContact", &contact),
        ("ListEmailContacts", &listed),
        ("ActivateEmailContact refused", &refused),
        ("ActivateEmailContact succeeded", &activated),
    ] {
        // The whole answer as the text a caller reads, so the case asks whether the
        // code appears anywhere in it — in a member, in a message or in a nested
        // structure alike.
        let rendered = answer.to_string();
        assert!(
            !rendered.contains(code.as_str()),
            "case {case:?}: the activation code is @sensitive and is delivered only to \
             the contact's address, so no answer may carry it; got {rendered:?}"
        );
    }
}

/// The draw itself, at a sample size the wire path above is too slow for: the service's
/// own minter, called with no store, no request and nothing at all between calls, so
/// the only thing a code can be a function of is the generator behind it.
///
/// What this pins is that EVERY position of a code ranges over the WHOLE alphabet — the
/// `36^7` space the modelled pattern describes, rather than some narrower set a draw
/// built out of a sequence number, a clock reading or a fixed character would leave.
#[test]
fn every_position_of_a_code_ranges_over_the_whole_alphabet() {
    let codes: Vec<String> = (0..DIRECT_DRAWS)
        .map(|draw| {
            fresh_activation_code().unwrap_or_else(|| {
                panic!("draw {draw}: the system's random generator must answer a code")
            })
        })
        .collect();
    for (draw, code) in codes.iter().enumerate() {
        assert_is_a_modelled_token(&format!("draw {draw}"), code);
    }

    let distinct: BTreeSet<&str> = codes.iter().map(String::as_str).collect();
    assert_eq!(
        distinct.len(),
        codes.len(),
        "{DIRECT_DRAWS} draws over a space of 36^{ACTIVATION_CODE_LEN} repeat a value \
         only by a coincidence this sample is far too small to show, so {} repeats mean \
         the draw is a function of something other than randomness",
        codes.len() - distinct.len()
    );

    for position in 0..ACTIVATION_CODE_LEN {
        let at_position: BTreeSet<char> = codes
            .iter()
            .filter_map(|code| code.chars().nth(position))
            .collect();
        for expected in TOKEN_ALPHABET.chars() {
            assert!(
                at_position.contains(&expected),
                "case {expected:?} at position {position}: a uniform draw over the \
                 alphabet puts every character in every position of {DIRECT_DRAWS} \
                 codes many times over; this position used only {:?}",
                at_position.iter().collect::<String>()
            );
        }
    }
}
