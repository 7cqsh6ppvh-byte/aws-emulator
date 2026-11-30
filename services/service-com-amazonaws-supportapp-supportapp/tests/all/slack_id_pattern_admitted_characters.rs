// SPDX-License-Identifier: CC0-1.0

//! WHICH SLACK IDS the `\S`-based `@pattern` ADMITS, over the wire — the other side of
//! [`crate::slack_id_pattern`], which pins the values it excludes.
//!
//! THE RULE UNDER TEST: a modelled `@pattern` is an ECMA-262 regular expression, and the only
//! characters its `\s` matches are the WhiteSpace and LineTerminator productions — the tab,
//! the vertical tab, the form feed, the space, the no-break space, every character of the
//! Unicode `Space_Separator` category, the ZERO WIDTH NO-BREAK SPACE U+FEFF, and the four
//! line terminators. `\S` matches every OTHER character, whatever another whitespace class
//! calls it, so `teamId`, `channelId` and `paginationToken` — each `len 1..256, pattern
//! ^\S+$` (`smithy_query(query="shape",shape="teamId,channelId,paginationToken")`) — admit a
//! value made of those characters, and every operation that carries one of the members SERVES
//! such a value and reports it back verbatim rather than refusing it.
//!
//! Why this suite exists beside the one for the excluded characters: the two readings of the
//! class differ in BOTH directions, so a layer that reads `\s` as some other whitespace class
//! gets the rule wrong twice. The request boundary's centralized constraint walk compiles a
//! `@pattern` with an engine whose `\s` is the Unicode `White_Space` property: that property
//! does not hold U+FEFF, which the modelled class does (the excluded-character suite's rows),
//! and it DOES hold the next-line character U+0085, which the modelled class does not — so
//! that engine's `\S` refuses a value the model admits. The members are therefore off that
//! boundary altogether and the whole of what each declares — its `@length` bounds and its
//! `@pattern` — is applied as the model spells it, which is what the rows below drive.
//!
//! The tables are that rule, not one recorded request. The admitted rows are the cross
//! product of every character a reader (or another whitespace class) might take for spacing
//! or control while ECMA-262 does not — the next-line character among them — with every place
//! one can sit in an otherwise well-formed id, driven through every operation that carries one
//! of the members and read back through both paths that report them. The length rows drive the
//! same character at each published `@length` bound and one past it, and the last rows are the
//! boundary of the rule from the other side: the characters the expression really does exclude
//! are still refused, and a request whose members are caught by the two different readings of
//! a class still names every clause in one envelope.

use serde_json::{json, Value};

use crate::error_message_templates::{not_found, pattern_refusal, refusal};
use crate::slack_channel_configurations::{role_arn, Emulator, Reply};
use crate::slack_workspace_configurations::{list_workspaces, reported, reported_team_ids};

/// The `(teamId, channelId)` pair every row that does not spoil a member names.
const TEAM_ID: &str = "T012ABCDEFG";
const CHANNEL_ID: &str = "C01234A5BCD";

/// The channel name a create carries when the row is not about that member.
const CHANNEL_NAME: &str = "aws-support";

/// The members' declared `@length` bounds (`@length min 1 max 256`, from the same shapes as
/// the expression), stated here independently of the code under test.
const SLACK_ID_MIN_LEN: usize = 1;
const SLACK_ID_MAX_LEN: usize = 256;

/// The `@pattern` those members declare as a clause STATES it: the model's `^\S+$` without the
/// anchor pair this service drops from a reported expression.
const SLACK_ID_STATED_PATTERN: &str = r"\S+";

/// The same for `channelName`'s `^.+$` (`smithy_query(query="shape",shape="channelName")`),
/// which one row below pairs with an id so a request is caught by both readings of a class at
/// once.
const CHANNEL_NAME_STATED_PATTERN: &str = r".+";

/// Characters a modelled `@pattern`'s `\S` MATCHES although a reader, or another whitespace
/// class, might count them as spacing or control.
///
/// Source: the ECMA-262 WhiteSpace and LineTerminator productions name the tab, the vertical
/// tab, the form feed, the space, the no-break space, U+FEFF, the `Space_Separator` category
/// and the four line terminators — and none of these. U+0085 is the one of them the Unicode
/// `White_Space` property does hold, so it is the character the two readings of the class
/// disagree about; the others are outside both readings and are here so no row is the whole
/// table.
fn characters_the_pattern_admits() -> Vec<(&'static str, char)> {
    vec![
        ("the next-line character U+0085", '\u{0085}'),
        ("the Mongolian vowel separator U+180E", '\u{180E}'),
        ("the zero width space U+200B", '\u{200B}'),
        ("the word joiner U+2060", '\u{2060}'),
        ("the start-of-heading control U+0001", '\u{0001}'),
        ("the delete control U+007F", '\u{007F}'),
    ]
}

/// Characters the expression really does exclude, one per production the class is built from:
/// a named WhiteSpace character, a `Space_Separator` one, a line terminator, and the U+FEFF
/// the boundary's own engine admits. A value carrying one of them is refused however long it
/// is.
fn characters_the_pattern_excludes() -> Vec<(&'static str, char)> {
    vec![
        ("a tab", '\u{0009}'),
        ("a space", '\u{0020}'),
        ("a no-break space", '\u{00A0}'),
        ("the ideographic space U+3000", '\u{3000}'),
        ("a line feed", '\u{000A}'),
        ("the paragraph separator U+2029", '\u{2029}'),
        ("the zero width no-break space U+FEFF", '\u{FEFF}'),
    ]
}

/// Where in an otherwise well-formed id the character sits. Each entry turns the character
/// into a whole value too, so a table over it spans both axes the rule generalises over:
/// WHICH character, and WHERE it is.
fn placements(character: char, well_formed: &str) -> Vec<(&'static str, String)> {
    let (head, tail) = well_formed.split_at(well_formed.len() / 2);
    vec![
        ("at the start of the id", format!("{character}{well_formed}")),
        ("inside the id", format!("{head}{character}{tail}")),
        ("at the end of the id", format!("{well_formed}{character}")),
        ("as the whole id", character.to_string()),
        (
            "twice over in the id",
            format!("{head}{character}{character}{tail}"),
        ),
    ]
}

/// Every admitted value for `well_formed`: each admitted character in each placement.
fn ids_the_pattern_admits(well_formed: &str) -> Vec<(String, String)> {
    characters_the_pattern_admits()
        .into_iter()
        .flat_map(|(character_case, character)| {
            placements(character, well_formed)
                .into_iter()
                .map(move |(placement, submitted)| {
                    (format!("{character_case} {placement}"), submitted)
                })
        })
        .collect()
}

/// A create body for `(team_id, channel_id)`, carrying everything else the model requires.
fn create_body(team_id: &str, channel_id: &str) -> Value {
    json!({
        "teamId": team_id,
        "channelId": channel_id,
        "channelName": CHANNEL_NAME,
        "notifyOnCaseSeverity": "none",
        "channelRoleArn": role_arn("SupportAppRole"),
    })
}

/// An update body naming `(team_id, channel_id)` and renaming the channel, so the answer
/// reports the pair the configuration is stored under.
fn update_body(team_id: &str, channel_id: &str, channel_name: &str) -> Value {
    json!({
        "teamId": team_id,
        "channelId": channel_id,
        "channelName": channel_name,
    })
}

/// The whole message a value outside the ids' declared `@pattern` is refused with.
fn expected_pattern_refusal(member: &str, submitted: &str) -> String {
    pattern_refusal(submitted, member, SLACK_ID_STATED_PATTERN)
}

/// Require `reply` to be an HTTP 200, naming the case and what came back if it is not.
fn assert_served(case: &str, submitted: &str, reply: &Reply) {
    assert_eq!(
        reply.status, 200,
        "case {case:?} ({submitted:?}): expected HTTP 200, got {} / {}",
        reply.status, reply.body
    );
}

#[tokio::test]
async fn a_channel_id_the_expression_admits_is_served_and_reported_back() {
    for (case, submitted) in ids_the_pattern_admits(CHANNEL_ID) {
        let emulator = Emulator::new();
        let created = emulator
            .create_in_registered_workspace(create_body(TEAM_ID, &submitted))
            .await;
        assert_served(&case, &submitted, &created);

        // The first read path: the listing reports the stored configuration under the id it
        // was created with, verbatim.
        let listed = emulator.listed(TEAM_ID, &submitted).await;
        assert!(
            listed.is_some(),
            "case {case:?} ({submitted:?}): expected the created configuration to be reported, \
             got {listed:?}"
        );

        // And the other read path of the same member: the update answers with the pair it
        // persisted under.
        let renamed = "aws-support-renamed";
        let updated = emulator
            .update(update_body(TEAM_ID, &submitted, renamed))
            .await;
        assert_eq!(
            (updated.status, updated.string("channelId")),
            (200, Some(submitted.clone())),
            "case {case:?}: expected the update to answer with the stored channelId, got {} / {}",
            updated.status,
            updated.body
        );

        // A delete of an admitted pair is the resource rule, not a refusal of the value: the
        // configuration goes, and a second delete is the documented miss.
        let deleted = emulator.delete(TEAM_ID, &submitted).await;
        assert_served(&case, &submitted, &deleted);
        let repeated = emulator.delete(TEAM_ID, &submitted).await;
        let message = refusal(&case, &repeated, 404, "ResourceNotFoundException");
        assert_eq!(
            message,
            not_found(TEAM_ID, &submitted),
            "case {case:?} ({submitted:?}): expected the miss template, got {message:?}"
        );
    }
}

#[tokio::test]
async fn a_team_id_the_expression_admits_is_served_by_every_operation_that_carries_it() {
    for (case, submitted) in ids_the_pattern_admits(TEAM_ID) {
        let emulator = Emulator::new();

        // The registration is the operation that carries the member alone, and the workspace
        // listing is the read path that reports it back.
        let registered = emulator.register_workspace(&submitted).await;
        assert_served(&case, &submitted, &registered);
        let workspaces = reported_team_ids(&reported(&list_workspaces(&emulator, None).await));
        assert!(
            workspaces.contains(&submitted),
            "case {case:?} ({submitted:?}): expected the registry to report the workspace, got \
             {workspaces:?}"
        );

        // A channel configuration inside that workspace, reported back under the same id.
        let created = emulator.create(create_body(&submitted, CHANNEL_ID)).await;
        assert_served(&case, &submitted, &created);
        let listed = emulator.listed(&submitted, CHANNEL_ID).await;
        assert!(
            listed.is_some(),
            "case {case:?} ({submitted:?}): expected the created configuration to be reported, \
             got {listed:?}"
        );
        let updated = emulator
            .update(update_body(&submitted, CHANNEL_ID, "aws-support-renamed"))
            .await;
        assert_eq!(
            (updated.status, updated.string("teamId")),
            (200, Some(submitted.clone())),
            "case {case:?}: expected the update to answer with the stored teamId, got {} / {}",
            updated.status,
            updated.body
        );

        // And the workspace delete, the other operation carrying the member alone: the
        // registry drops exactly the id it was given.
        let deleted = emulator.delete_workspace(&submitted).await;
        assert_served(&case, &submitted, &deleted);
        let workspaces = reported_team_ids(&reported(&list_workspaces(&emulator, None).await));
        assert!(
            !workspaces.contains(&submitted),
            "case {case:?} ({submitted:?}): expected the workspace to be removed, got \
             {workspaces:?}"
        );
    }
}

#[tokio::test]
async fn an_admitted_character_is_judged_against_the_declared_length_bounds() {
    // The members' declared `@length` is applied to a value the expression admits, on each
    // published bound and one past the upper one — the character the two readings of the class
    // disagree about is the one every row carries, so what a row is answered for is its SIZE.
    let admitted = '\u{0085}';
    let at_the_minimum = admitted.to_string();
    let at_the_maximum: String = "C"
        .repeat(SLACK_ID_MAX_LEN - 1)
        .chars()
        .chain(std::iter::once(admitted))
        .collect();
    let past_the_maximum: String = "C"
        .repeat(SLACK_ID_MAX_LEN)
        .chars()
        .chain(std::iter::once(admitted))
        .collect();

    for (case, submitted) in [
        ("an id at the published minimum", at_the_minimum),
        ("an id at the published maximum", at_the_maximum),
    ] {
        assert_eq!(
            submitted.chars().count(),
            if case.ends_with("minimum") {
                SLACK_ID_MIN_LEN
            } else {
                SLACK_ID_MAX_LEN
            },
            "case {case:?}: the row must sit on the bound it names, got {} characters",
            submitted.chars().count()
        );
        let emulator = Emulator::new();
        let created = emulator
            .create_in_registered_workspace(create_body(TEAM_ID, &submitted))
            .await;
        assert_served(case, &submitted, &created);
        let listed = emulator.listed(TEAM_ID, &submitted).await;
        assert!(
            listed.is_some(),
            "case {case:?} ({submitted:?}): expected the configuration to be reported, got \
             {listed:?}"
        );
    }

    // One character past the upper bound: the length clause alone, and no clause about the
    // expression — every character of the value is one `\S` matches. The clause quotes the
    // value under the shared echo ceiling, so the row asserts the clause the bound draws
    // rather than how much of the value a message keeps.
    let case = "an id one character past the published maximum";
    let emulator = Emulator::new();
    let reply = emulator
        .create(create_body(TEAM_ID, &past_the_maximum))
        .await;
    let message = refusal(case, &reply, 400, "ValidationException");
    let expected_clause = format!(
        "at 'channelId' failed to satisfy constraint: Member must have length less than or equal \
         to {SLACK_ID_MAX_LEN}"
    );
    assert!(
        message.starts_with("1 validation error detected: ") && message.ends_with(&expected_clause),
        "case {case:?}: expected one {expected_clause:?} clause, got {message:?}"
    );
    assert!(
        !message.contains("regular expression pattern"),
        "case {case:?}: expected no pattern clause, got {message:?}"
    );

    // And the lower bound, where the empty value is short AND matches no `+`: both clauses in
    // one counted envelope, in the order the constraints are judged.
    let case = "an empty id";
    let expected = format!(
        "2 validation errors detected: Value '' at 'channelId' failed to satisfy constraint: \
         Member must have length greater than or equal to {SLACK_ID_MIN_LEN}; Value '' at \
         'channelId' failed to satisfy constraint: Member must satisfy regular expression \
         pattern: {SLACK_ID_STATED_PATTERN}"
    );
    let reply = emulator.create(create_body(TEAM_ID, "")).await;
    let message = refusal(case, &reply, 400, "ValidationException");
    assert_eq!(
        message, expected,
        "case {case:?}: expected {expected:?}, got {message:?}"
    );
}

#[tokio::test]
async fn a_token_the_expression_admits_reaches_this_services_own_pagination_rule() {
    // `paginationToken` declares the same expression, so a token made of admitted characters
    // is NOT refused for its form: it reaches this service's own rule about a token no listing
    // of it ever minted, which quotes no expression at all.
    let emulator = Emulator::new();
    for (case, character) in characters_the_pattern_admits() {
        let token = format!("Zm9y{character}Z2Vk");
        for (operation, reply) in [
            (
                "ListSlackChannelConfigurations",
                emulator.list(Some(&token)).await,
            ),
            (
                "ListSlackWorkspaceConfigurations",
                list_workspaces(&emulator, Some(&token)).await,
            ),
        ] {
            let label = format!("{case} in a token on {operation}");
            let message = refusal(&label, &reply, 400, "ValidationException");
            let expected = format!(
                "Your {operation} request isn't valid. NextToken must be a pagination token that \
                 an earlier {operation} response returned. Try your request again."
            );
            assert_eq!(
                message, expected,
                "case {label:?} ({token:?}): expected {expected:?}, got {message:?}"
            );
        }
    }
}

#[tokio::test]
async fn the_characters_the_expression_excludes_are_still_refused() {
    // The other side of the rule: widening the class to what the model states must not admit
    // what it excludes, whichever production the character comes from.
    for (case, character) in characters_the_pattern_excludes() {
        let submitted = format!("C0123{character}45");
        let emulator = Emulator::new();
        let reply = emulator
            .create_in_registered_workspace(create_body(TEAM_ID, &submitted))
            .await;
        let message = refusal(case, &reply, 400, "ValidationException");
        let expected = expected_pattern_refusal("channelId", &submitted);
        assert_eq!(
            message, expected,
            "case {case:?} ({submitted:?}): expected {expected:?}, got {message:?}"
        );

        let listed = emulator.listed(TEAM_ID, &submitted).await;
        assert!(
            listed.is_none(),
            "case {case:?} ({submitted:?}): expected no configuration to be recorded, got \
             {listed:?}"
        );
    }
}

#[tokio::test]
async fn one_request_caught_by_both_readings_of_a_class_names_every_clause() {
    // A `teamId` carrying a character the boundary's own engine reads as whitespace too, and a
    // `channelName` carrying one only the modelled reading of `.` excludes: the request is
    // refused in ONE counted envelope naming both clauses, in the order the model declares the
    // members, rather than with whichever reading caught a member first.
    let team_id = "T012 ABCDEFG";
    let channel_name = "aws\u{2028}support";
    let case = "a space in the teamId and a line separator in the channelName";
    let expected = format!(
        "2 validation errors detected: Value '{team_id}' at 'teamId' failed to satisfy \
         constraint: Member must satisfy regular expression pattern: {SLACK_ID_STATED_PATTERN}; \
         Value '{channel_name}' at 'channelName' failed to satisfy constraint: Member must \
         satisfy regular expression pattern: {CHANNEL_NAME_STATED_PATTERN}"
    );
    let emulator = Emulator::new();
    let mut body = create_body(team_id, CHANNEL_ID);
    body["channelName"] = json!(channel_name);
    let reply = emulator.create(body).await;
    let message = refusal(case, &reply, 400, "ValidationException");
    assert_eq!(
        message, expected,
        "case {case:?}: expected {expected:?}, got {message:?}"
    );

    // And a member the model ADMITS draws no clause at all, even when another member of the
    // same request is outside its own expression: only the channel name is named.
    let admitted_team_id = "T012\u{0085}ABCDEFG";
    let case = "the next-line character in the teamId and a line separator in the channelName";
    let expected = format!(
        "1 validation error detected: Value '{channel_name}' at 'channelName' failed to satisfy \
         constraint: Member must satisfy regular expression pattern: {CHANNEL_NAME_STATED_PATTERN}"
    );
    let mut body = create_body(admitted_team_id, CHANNEL_ID);
    body["channelName"] = json!(channel_name);
    let reply = emulator.create(body).await;
    let message = refusal(case, &reply, 400, "ValidationException");
    assert_eq!(
        message, expected,
        "case {case:?}: expected {expected:?}, got {message:?}"
    );
}
