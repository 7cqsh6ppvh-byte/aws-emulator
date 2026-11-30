// SPDX-License-Identifier: CC0-1.0

//! ONE composition for every clause this service words by hand.
//!
//! THE RULE UNDER TEST: a clause this service words itself for a constraint the MODEL
//! declares is composed one way, whichever member drew it and whichever kind of constraint
//! it broke — it names the member path in the lowerCamel spelling the validation envelope
//! states a member with, states the requirement that declared constraint puts on the value,
//! and quotes the rejected value through the tree's shared echo: the value itself while it
//! fits the ceiling one clause may carry, and past that a prefix of it with a marker naming
//! how many bytes were submitted, so a clause is never sized by the request. The value is
//! quoted rather than redacted, because no member of this service is `@sensitive`
//! (`smithy_query(query="shape",shape="channelName,teamId,channelId,awsAccountAlias,roleArn")`).
//!
//! Several declared constraints of this service have to be applied by a handler — the
//! request boundary's centralized constraint walk cannot apply a `.`-based, `\S`-based or
//! `\w`-based expression as the model spells it, and the members declaring the first two came
//! off that boundary with the whole of what they declare, as `channelRoleArn` did for the
//! pass-role step, its declared `@length` maximum included — so the clauses those rules word
//! are the ones this rule is about.
//!
//! The rows are that rule rather than one recorded request: they span the member that drew
//! the clause (`channelName`, `channelRoleArn`, `teamId`, `accountAlias`), the KIND of
//! declared constraint it broke (a `@pattern`, a `@length` maximum), the operation that
//! answered (`CreateSlackChannelConfiguration`, `UpdateSlackChannelConfiguration`,
//! `PutAccountAlias`) and the character or the size that put the value outside its
//! constraint. [`a_clause_quotes_a_value_under_the_shared_echo_ceiling`] then drives the one
//! member whose handler-worded clause can carry a value past that ceiling —
//! `channelRoleArn`, the only one whose declared `@length` maximum does not answer first — at
//! two
//! sizes far past it, where a clause that echoed the raw value would grow with the request
//! and the shared echo does not.
//!
//! Which clauses a request draws, how many of them travel in one envelope and in which
//! order, is [`crate::combined_declared_constraint_clauses`]; this suite is about how a
//! single clause is WORDED.

use serde_json::{json, Value};

use crate::error_message_templates::{pattern_refusal, refusal};
use crate::slack_channel_configurations::{role_arn, Emulator};

/// The `(teamId, channelId)` the workspace is registered for and the fixture configuration
/// is stored under, and the valid value of each member a row does not spoil.
const TEAM_ID: &str = "T012ABCDEFG";
const CHANNEL_ID: &str = "C01234A5BCD";
const CHANNEL_NAME: &str = "aws-support";
const ROLE_NAME: &str = "SupportAppRole";

/// `channelName`'s declared `@pattern` as a clause STATES it: the model's `^.+$`
/// (`smithy_query(query="shape",shape="channelName")`) without the anchor pair this service
/// drops from a reported expression. Written out here so the text this suite expects is not
/// read back off the code under test.
const CHANNEL_NAME_STATED_PATTERN: &str = r".+";

/// The same for the `^\S+$` `teamId` declares
/// (`smithy_query(query="shape",shape="teamId")`).
const SLACK_ID_STATED_PATTERN: &str = r"\S+";

/// The same for `accountAlias`'s `^[\w\- ]+$`
/// (`smithy_query(query="shape",shape="awsAccountAlias")`).
const ACCOUNT_ALIAS_STATED_PATTERN: &str = r"[\w\- ]+";

/// `channelRoleArn`'s declared `@length` maximum (`roleArn`, `len 31..2048`,
/// `smithy_query(query="operation",operation="CreateSlackChannelConfiguration")`), stated
/// here for the same reason.
const ROLE_ARN_MAX_LEN: usize = 2048;

/// Which operation a row is answered by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Call {
    Create,
    Update,
    PutAccountAlias,
}

/// The requirement a clause states about the value, as the declared constraint it broke puts
/// it.
#[derive(Debug)]
enum Requirement {
    /// A `@pattern`, stated without the anchors the model brackets it with.
    Pattern(&'static str),
    /// A `@length` maximum.
    MaxLength(usize),
}

/// One row: a member outside a constraint its model DECLARES, the operation that answers it,
/// and the requirement the clause has to state.
#[derive(Debug)]
struct Case {
    label: &'static str,
    call: Call,
    path: &'static str,
    submitted: String,
    requirement: Requirement,
}

impl Case {
    /// The request body this row sends, carrying the valid value of every member it does not
    /// spoil.
    fn body(&self) -> Value {
        match self.call {
            Call::PutAccountAlias => json!({ "accountAlias": self.submitted }),
            Call::Create | Call::Update => {
                let value_of = |member: &str, admitted: &str| {
                    if self.path == member {
                        self.submitted.clone()
                    } else {
                        admitted.to_string()
                    }
                };
                json!({
                    "teamId": value_of("teamId", TEAM_ID),
                    "channelId": value_of("channelId", CHANNEL_ID),
                    "channelName": value_of("channelName", CHANNEL_NAME),
                    "notifyOnCaseSeverity": "none",
                    "channelRoleArn": value_of("channelRoleArn", &role_arn(ROLE_NAME)),
                })
            }
        }
    }
}

/// A `channelRoleArn` of the caller's own account whose whole value is `length` characters
/// long, padded in the role name — the one part of the member's form that is free. The
/// account is the caller's, so a value past the bound is refused for its SIZE and not by the
/// pass-role attempt it never reaches.
fn role_arn_of_length(length: usize) -> String {
    let prefix = format!("arn:aws:iam::{}:role/", engine::EMULATOR_ACCOUNT_ID);
    let padding = length
        .checked_sub(prefix.chars().count())
        .expect("a row longer than the ARN prefix it pads");
    format!("{prefix}{}", "R".repeat(padding))
}

/// The table: every member of this service whose declared constraint a handler applies,
/// crossed with the kind of constraint it breaks and the operation that answers it.
fn cases() -> Vec<Case> {
    vec![
        Case {
            // The line separator U+2028, which a modelled `@pattern`'s `.` does not match
            // and the boundary walk's own engine admits.
            label: "channelName outside its pattern, on a create",
            call: Call::Create,
            path: "channelName",
            submitted: "aws\u{2028}support".to_string(),
            requirement: Requirement::Pattern(CHANNEL_NAME_STATED_PATTERN),
        },
        Case {
            label: "channelName outside its pattern, on an update",
            call: Call::Update,
            path: "channelName",
            submitted: "aws\u{2028}support".to_string(),
            requirement: Requirement::Pattern(CHANNEL_NAME_STATED_PATTERN),
        },
        Case {
            // The paragraph separator U+2029: the same member, another character of the
            // class, so the clause is not keyed to one terminator.
            label: "channelName outside its pattern on another terminator, on a create",
            call: Call::Create,
            path: "channelName",
            submitted: "aws\u{2029}support".to_string(),
            requirement: Requirement::Pattern(CHANNEL_NAME_STATED_PATTERN),
        },
        Case {
            label: "channelRoleArn one character past its declared maximum, on a create",
            call: Call::Create,
            path: "channelRoleArn",
            submitted: role_arn_of_length(ROLE_ARN_MAX_LEN + 1),
            requirement: Requirement::MaxLength(ROLE_ARN_MAX_LEN),
        },
        Case {
            label: "channelRoleArn one character past its declared maximum, on an update",
            call: Call::Update,
            path: "channelRoleArn",
            submitted: role_arn_of_length(ROLE_ARN_MAX_LEN + 1),
            requirement: Requirement::MaxLength(ROLE_ARN_MAX_LEN),
        },
        Case {
            // Far past the bound, and still within the ceiling one clause may quote: the
            // whole value is echoed.
            label: "channelRoleArn far past its declared maximum, on a create",
            call: Call::Create,
            path: "channelRoleArn",
            submitted: role_arn_of_length(4 * ROLE_ARN_MAX_LEN),
            requirement: Requirement::MaxLength(ROLE_ARN_MAX_LEN),
        },
        Case {
            // U+FEFF, which a modelled `@pattern`'s `\S` does not match and the boundary
            // walk's own engine admits: another member, another expression, one clause.
            label: "teamId outside its pattern, on a create",
            call: Call::Create,
            path: "teamId",
            submitted: "T012\u{FEFF}ABCDEFG".to_string(),
            requirement: Requirement::Pattern(SLACK_ID_STATED_PATTERN),
        },
        Case {
            // A letter outside the ASCII class a modelled `@pattern`'s `\w` is, which the
            // boundary walk's Unicode reading of `\w` admits.
            label: "accountAlias outside its pattern, on a put",
            call: Call::PutAccountAlias,
            path: "accountAlias",
            submitted: "caf\u{e9}-prod".to_string(),
            requirement: Requirement::Pattern(ACCOUNT_ALIAS_STATED_PATTERN),
        },
    ]
}

/// The whole message a row owes: the counted envelope over its ONE clause, which names the
/// echoed value, the member path and the requirement.
///
/// A `@pattern` row states it through the envelope this test target already holds in one
/// place ([`pattern_refusal`]); a `@length` maximum is the kind that helper has no
/// counterpart for, so [`max_length_refusal`] words it the same way.
fn expected_message(case: &Case) -> String {
    let echo = ::service_common::validation::quoted_echo(&case.submitted);
    match case.requirement {
        Requirement::Pattern(stated) => pattern_refusal(&echo, case.path, stated),
        Requirement::MaxLength(bound) => max_length_refusal(&echo, case.path, bound),
    }
}

/// The single-violation validation envelope for a `@length` maximum, worded as the
/// framework's renderer words that kind.
fn max_length_refusal(value: &str, member: &str, bound: usize) -> String {
    format!(
        "1 validation error detected: Value '{value}' at '{member}' failed to satisfy \
         constraint: Member must have length less than or equal to {bound}"
    )
}

/// An emulator with the workspace registered under the VALID team id — so a row that spoils
/// `teamId` is still refused for its own value and not for a missing workspace — and, for an
/// update row, one stored configuration to apply the update to.
async fn emulator_for(case: &Case) -> Emulator {
    let label = case.label;
    let emulator = Emulator::new();
    if case.call != Call::PutAccountAlias {
        let registered = emulator.register_workspace(TEAM_ID).await;
        assert_eq!(
            registered.status, 200,
            "case {label:?}: expected the workspace registration to answer HTTP 200, got {} / {}",
            registered.status, registered.body
        );
    }
    if case.call == Call::Update {
        let created = emulator
            .create(json!({
                "teamId": TEAM_ID,
                "channelId": CHANNEL_ID,
                "channelName": CHANNEL_NAME,
                "notifyOnCaseSeverity": "none",
                "channelRoleArn": role_arn(ROLE_NAME),
            }))
            .await;
        assert_eq!(
            created.status, 200,
            "case {label:?}: expected the fixture create to answer HTTP 200, got {} / {}",
            created.status, created.body
        );
    }
    emulator
}

/// The message `case` is answered with over the wire, once the status and the modelled error
/// class are what a request-validation refusal carries.
async fn refusal_message(case: &Case) -> String {
    let emulator = emulator_for(case).await;
    let body = case.body();
    let reply = match case.call {
        Call::Create => emulator.create(body).await,
        Call::Update => emulator.update(body).await,
        Call::PutAccountAlias => emulator.put_alias(&case.submitted).await,
    };
    refusal(case.label, &reply, 400, "ValidationException")
}

#[tokio::test]
async fn every_handler_worded_clause_is_composed_one_way() {
    for case in cases() {
        let label = case.label;
        let expected = expected_message(&case);
        let message = refusal_message(&case).await;
        assert_eq!(
            message, expected,
            "case {label:?}: expected {expected:?}, got {message:?}"
        );

        // And the composition itself, stated apart from the text: one counted clause, the
        // member path in its lowerCamel spelling, the requirement the declared constraint
        // puts on the value, and the value quoted rather than redacted.
        assert!(
            message.starts_with("1 validation error detected: Value '"),
            "case {label:?}: expected one counted clause quoting the value, got {message:?}"
        );
        let path = case.path;
        assert!(
            message.contains(&format!("at '{path}' failed to satisfy constraint: ")),
            "case {label:?}: expected the clause to name {path:?}, got {message:?}"
        );
        let quoted = ::service_common::validation::quoted_echo(&case.submitted);
        assert!(
            message.contains(&format!("Value '{quoted}' at ")),
            "case {label:?}: expected the clause to quote {quoted:?}, got {message:?}"
        );
    }
}

#[tokio::test]
async fn a_clause_quotes_a_value_under_the_shared_echo_ceiling() {
    // `channelRoleArn` is the one member whose handler-worded clause can carry a value past
    // the ceiling one clause may quote: every other member this service judges by hand
    // declares an `@length` maximum of 256, whose clause answers first.
    //
    // Two sizes far past that ceiling, differing only in how much was submitted and both
    // written with the same byte count width: the shared echo quotes the same prefix for
    // both, so the two messages are the SAME length and each still names how many bytes its
    // request carried. A clause that echoed the raw value instead would be as long as the
    // request.
    let sizes = [20_000_usize, 40_000];
    let mut answered: Vec<(usize, String)> = Vec::new();
    for size in sizes {
        let submitted = role_arn_of_length(size);
        let case = Case {
            label: "channelRoleArn past the ceiling one clause may quote",
            call: Call::Create,
            path: "channelRoleArn",
            submitted: submitted.clone(),
            requirement: Requirement::MaxLength(ROLE_ARN_MAX_LEN),
        };
        let label = format!("{} ({size} characters)", case.label);
        let message = refusal_message(&case).await;

        assert!(
            !message.contains(&submitted),
            "case {label:?}: expected the clause not to echo the whole value, got a {} byte \
             message",
            message.len()
        );
        let marker = format!("... [{} bytes]", submitted.len());
        assert!(
            message.contains(&marker),
            "case {label:?}: expected the clause to carry {marker:?}, got a {} byte message",
            message.len()
        );
        assert_eq!(
            message,
            expected_message(&case),
            "case {label:?}: expected the clause to quote the value through the shared echo, \
             got a {} byte message",
            message.len()
        );
        answered.push((size, message));
    }

    let [(smaller, from_smaller), (larger, from_larger)] = answered
        .try_into()
        .expect("one answer per size the loop above drove");
    assert_eq!(
        from_smaller.len(),
        from_larger.len(),
        "case \"the shared echo ceiling\": a clause must not be sized by the request: \
         {smaller} characters gave a {} byte message and {larger} a {} byte one",
        from_smaller.len(),
        from_larger.len()
    );
    assert!(
        from_smaller.len() < smaller,
        "case \"the shared echo ceiling\": expected a message shorter than the {smaller} \
         characters submitted, got {} bytes",
        from_smaller.len()
    );
}
