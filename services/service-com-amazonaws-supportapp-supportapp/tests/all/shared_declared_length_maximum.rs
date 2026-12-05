// SPDX-License-Identifier: CC0-1.0

//! ONE declared `@length` MAXIMUM rule for every member this service applies one to by hand.
//!
//! THE RULE UNDER TEST: a declared `@length` maximum this service applies itself bounds the
//! value's CHARACTER count, and a value past that maximum is refused with the one counted
//! clause naming the member path, the rejected value and the maximum the MODEL declares for
//! that member — one rule, whichever member declared the bound and whichever operation
//! carried the value. A value whose character count is AT the maximum is admitted and stored
//! however many BYTES it occupies, which is what separates this rule from a byte-count
//! reading of it.
//!
//! Why every member has to be driven: several members of this service came off the request
//! boundary's centralized constraint walk — `teamId`, `channelId` and `channelName` because
//! that walk cannot apply a `\S`-based or `.`-based expression as the model spells it,
//! `accountAlias` because it cannot apply a `\w`-based one, and `channelRoleArn` whole, for
//! the pass-role attempt that judges which role it names — so each of them has its declared
//! `@length` maximum applied by a handler instead. The rule above is what makes those
//! maxima ONE rule rather than one reading per member: a change to how a length is counted,
//! to how a bound is narrowed to the clause's integer, or to which clause a maximum draws
//! has to land on every member at once.
//!
//! The rows are that rule rather than one recorded request: they span the member that
//! declares the bound (`teamId`, `channelId`, `channelName`, `channelRoleArn`,
//! `accountAlias`), the bound's VALUE (30, 256 and 2048 characters), the operation that
//! carries the member (`CreateSlackChannelConfiguration`,
//! `UpdateSlackChannelConfiguration`, `RegisterSlackWorkspaceForOrganization` and
//! `PutAccountAlias`) and the character the value is built from — an ASCII one and, for
//! every member whose `@pattern` admits one, a two-, three- or four-byte one, so a value at
//! the maximum occupies several times the maximum in bytes.
//!
//! How a single clause is WORDED is [`crate::handler_clause_composition`], and how several
//! clauses of one request travel together is
//! [`crate::combined_declared_constraint_clauses`]; this suite is about the bound every one
//! of those clauses is drawn from.

use serde_json::{json, Value};

use crate::error_message_templates::refusal;
use crate::slack_channel_configurations::{role_arn, Emulator, Reply};

/// The `(teamId, channelId)` the fixture workspace and configuration are stored under, and
/// the valid value of each member a row does not lengthen.
const TEAM_ID: &str = "T012ABCDEFG";
const CHANNEL_ID: &str = "C01234A5BCD";
const CHANNEL_NAME: &str = "aws-support";
const ROLE_NAME: &str = "SupportAppRole";

/// `teamId`'s and `channelId`'s declared `@length` maximum (`@length min 1 max 256`,
/// `smithy_query(query="shape",shape="teamId,channelId")`), written out here so the bound
/// this suite expects is not read back off the code under test.
const SLACK_ID_MAX_LEN: usize = 256;

/// The same for `channelName` (`@length min 1 max 256`,
/// `smithy_query(query="shape",shape="channelName")`).
const CHANNEL_NAME_MAX_LEN: usize = 256;

/// The same for `accountAlias` (`awsAccountAlias`, `@length min 1 max 30`,
/// `smithy_query(query="shape",shape="awsAccountAlias")`).
const ACCOUNT_ALIAS_MAX_LEN: usize = 30;

/// The same for `channelRoleArn` (`roleArn`, `@length min 31 max 2048`,
/// `smithy_query(query="shape",shape="roleArn")`).
const ROLE_ARN_MAX_LEN: usize = 2048;

/// Which operation carries the member a row lengthens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Call {
    Create,
    Update,
    Register,
    PutAlias,
}

/// Whether a row submits a value whose character count is exactly the declared maximum or one
/// character past it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Size {
    AtTheMaximum,
    OnePastTheMaximum,
}

impl Size {
    /// The character count a row of this size submits for a member whose declared maximum is
    /// `max`.
    fn characters(self, max: usize) -> usize {
        match self {
            Size::AtTheMaximum => max,
            Size::OnePastTheMaximum => max + 1,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Size::AtTheMaximum => "at the declared maximum",
            Size::OnePastTheMaximum => "one character past the declared maximum",
        }
    }
}

/// One row: a member whose declared `@length` maximum this service applies by hand, the
/// operation that carries it, that maximum, and the character the value is built from.
#[derive(Debug, Clone, Copy)]
struct Row {
    label: &'static str,
    call: Call,
    /// The member path, in the lowerCamel spelling both the request and a clause about it
    /// use — which is also the name the stored value is reported back under.
    path: &'static str,
    max: usize,
    /// A single character the member's own `@pattern` admits, repeated to fill the value, so
    /// nothing but the LENGTH can draw a clause.
    filler: &'static str,
}

/// The table: every member whose declared `@length` maximum a handler applies, crossed with
/// the operations that carry it and with an ASCII and a multi-byte filler wherever the
/// member's `@pattern` admits one.
///
/// The fillers: `teamId` and `channelId` declare `^\S+$`, so every non-space character is
/// admitted; `channelName` declares `^.+$`; `channelRoleArn`'s role name is the `(.+)` of
/// `^arn:aws:iam::[0-9]{12}:role/(.+)$`; and `accountAlias` declares `^[\w\- ]+$`, whose
/// ECMA-262 `\w` is the ASCII class `[A-Za-z0-9_]`, which is why that member's rows differ in
/// ASCII characters alone.
fn rows() -> Vec<Row> {
    vec![
        Row {
            label: "teamId on a create, ASCII",
            call: Call::Create,
            path: "teamId",
            max: SLACK_ID_MAX_LEN,
            filler: "T",
        },
        Row {
            // U+00E9, two bytes: a value at the maximum is twice the maximum in bytes.
            label: "teamId on a create, two-byte characters",
            call: Call::Create,
            path: "teamId",
            max: SLACK_ID_MAX_LEN,
            filler: "\u{e9}",
        },
        Row {
            label: "channelId on a create, ASCII",
            call: Call::Create,
            path: "channelId",
            max: SLACK_ID_MAX_LEN,
            filler: "C",
        },
        Row {
            // U+1F600, four bytes.
            label: "channelId on a create, four-byte characters",
            call: Call::Create,
            path: "channelId",
            max: SLACK_ID_MAX_LEN,
            filler: "\u{1f600}",
        },
        Row {
            label: "channelName on a create, ASCII",
            call: Call::Create,
            path: "channelName",
            max: CHANNEL_NAME_MAX_LEN,
            filler: "n",
        },
        Row {
            // U+5B57, three bytes.
            label: "channelName on a create, three-byte characters",
            call: Call::Create,
            path: "channelName",
            max: CHANNEL_NAME_MAX_LEN,
            filler: "\u{5b57}",
        },
        Row {
            label: "channelName on an update, four-byte characters",
            call: Call::Update,
            path: "channelName",
            max: CHANNEL_NAME_MAX_LEN,
            filler: "\u{1f600}",
        },
        Row {
            label: "channelRoleArn on a create, ASCII",
            call: Call::Create,
            path: "channelRoleArn",
            max: ROLE_ARN_MAX_LEN,
            filler: "R",
        },
        Row {
            label: "channelRoleArn on a create, two-byte characters",
            call: Call::Create,
            path: "channelRoleArn",
            max: ROLE_ARN_MAX_LEN,
            filler: "\u{e9}",
        },
        Row {
            label: "channelRoleArn on an update, ASCII",
            call: Call::Update,
            path: "channelRoleArn",
            max: ROLE_ARN_MAX_LEN,
            filler: "R",
        },
        Row {
            label: "teamId on a workspace registration, ASCII",
            call: Call::Register,
            path: "teamId",
            max: SLACK_ID_MAX_LEN,
            filler: "T",
        },
        Row {
            label: "teamId on a workspace registration, two-byte characters",
            call: Call::Register,
            path: "teamId",
            max: SLACK_ID_MAX_LEN,
            filler: "\u{e9}",
        },
        Row {
            label: "accountAlias on a put, ASCII letters",
            call: Call::PutAlias,
            path: "accountAlias",
            max: ACCOUNT_ALIAS_MAX_LEN,
            filler: "a",
        },
        Row {
            // Another character of the member's own class, so the bound is not keyed to one
            // of them.
            label: "accountAlias on a put, ASCII hyphens",
            call: Call::PutAlias,
            path: "accountAlias",
            max: ACCOUNT_ALIAS_MAX_LEN,
            filler: "-",
        },
    ]
}

/// The value a row submits: exactly `characters` characters of its filler.
///
/// A `channelRoleArn` is padded inside the ROLE NAME — the one part of the member's form that
/// is free — so the value stays a role ARN of the caller's own account and is judged for its
/// size rather than by the pass-role attempt a foreign value would draw.
fn value_of_length(row: &Row, characters: usize) -> String {
    assert_eq!(
        row.filler.chars().count(),
        1,
        "case {:?}: a row's filler is one character",
        row.label
    );
    if row.path == "channelRoleArn" {
        let prefix = format!("arn:aws:iam::{}:role/", engine::EMULATOR_ACCOUNT_ID);
        let padding = characters
            .checked_sub(prefix.chars().count())
            .expect("a role ARN longer than the prefix it pads");
        return format!("{prefix}{}", row.filler.repeat(padding));
    }
    row.filler.repeat(characters)
}

/// The channel-write body a row sends: the submitted value for the member it lengthens and
/// the admitted value of every other member, so nothing else can draw a clause.
fn write_body(row: &Row, submitted: &str) -> Value {
    let value_of = |member: &str, admitted: &str| {
        if row.path == member {
            submitted.to_string()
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

/// The single-violation validation envelope for a declared `@length` maximum, as AWS words
/// that class: the counted envelope over one clause naming the rejected value, the member
/// path and the bound. Written out here rather than read off the code under test.
fn max_length_refusal(value: &str, member: &str, bound: usize) -> String {
    format!(
        "1 validation error detected: Value '{value}' at '{member}' failed to satisfy \
         constraint: Member must have length less than or equal to {bound}"
    )
}

/// The clause with everything a row differs in replaced: the echoed value, the member path
/// and the bound. Two rows reduced to the same text were worded from one rule.
fn clause_shape(message: &str, row: &Row, value: &str) -> String {
    message
        .replace(value, "<value>")
        .replace(&format!("at '{}'", row.path), "at '<member>'")
        .replace(&format!("equal to {}", row.max), "equal to <bound>")
}

/// Drive `row` at `size` over the wire, with the preconditions its operation needs arranged,
/// and hand back the emulator so the answer can be read back from it.
async fn drive(row: &Row, size: Size, submitted: &str, label: &str) -> (Emulator, Reply) {
    let emulator = Emulator::new();
    match row.call {
        Call::PutAlias => {
            let reply = emulator.put_alias(submitted).await;
            (emulator, reply)
        }
        Call::Register => {
            // The console authorization and the organization membership a registration needs
            // are arranged for the very value the request carries; a value past the bound is
            // refused before either is read, which is what the row at that size asserts.
            emulator.authorize_workspace_in_console(submitted);
            emulator.ensure_organization().await;
            let reply = emulator
                .call(
                    "register-slack-workspace-for-organization",
                    json!({ "teamId": submitted }),
                )
                .await;
            (emulator, reply)
        }
        Call::Create | Call::Update => {
            assert!(
                row.call == Call::Create || matches!(row.path, "channelName" | "channelRoleArn"),
                "case {label:?}: an update row names the stored configuration by the fixture \
                 pair, so it may only lengthen a member that is not part of that pair"
            );
            let body = write_body(row, submitted);
            let workspace = body
                .get("teamId")
                .and_then(Value::as_str)
                .expect("the channel-write body carries a teamId")
                .to_string();
            let registered = emulator.register_workspace(&workspace).await;
            if size == Size::AtTheMaximum {
                assert_eq!(
                    registered.status, 200,
                    "case {label:?}: expected the workspace registration to answer HTTP 200, got \
                     {} / {}",
                    registered.status, registered.body
                );
            }
            if row.call == Call::Update {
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
                let reply = emulator.update(body).await;
                return (emulator, reply);
            }
            let reply = emulator.create(body).await;
            (emulator, reply)
        }
    }
}

#[tokio::test]
async fn a_value_past_a_declared_maximum_draws_the_same_clause_for_every_member() {
    let mut shapes: Vec<(String, String)> = Vec::new();
    for row in rows() {
        let label = format!("{} ({})", row.label, Size::OnePastTheMaximum.label());
        let submitted = value_of_length(&row, Size::OnePastTheMaximum.characters(row.max));
        let expected = max_length_refusal(&submitted, row.path, row.max);

        let (_emulator, reply) = drive(&row, Size::OnePastTheMaximum, &submitted, &label).await;
        let message = refusal(&label, &reply, 400, "ValidationException");
        assert_eq!(
            message, expected,
            "case {label:?}: expected {expected:?}, got {message:?}"
        );

        shapes.push((label, clause_shape(&message, &row, &submitted)));
    }

    // And the clause each member drew is the SAME clause: once the member path, the bound and
    // the echoed value are taken out, every row's message is one text. A member whose maximum
    // were applied by a reading of its own could word this differently and still name the
    // right bound.
    let (first_case, first_shape) = shapes
        .first()
        .cloned()
        .expect("the table drives at least one row");
    for (label, shape) in &shapes {
        assert_eq!(
            shape, &first_shape,
            "case {label:?}: expected the clause of case {first_case:?}, {first_shape:?}, got \
             {shape:?}"
        );
    }
}

#[tokio::test]
async fn a_value_at_a_declared_maximum_is_admitted_and_stored_whatever_it_costs_in_bytes() {
    for row in rows() {
        let label = format!("{} ({})", row.label, Size::AtTheMaximum.label());
        let submitted = value_of_length(&row, Size::AtTheMaximum.characters(row.max));
        // The point of the multi-byte rows: at the maximum in CHARACTERS, a value can be
        // several times the maximum in bytes, and the bound is still the character count.
        assert!(
            submitted.chars().count() == row.max && submitted.len() >= row.max,
            "case {label:?}: expected {} characters, got {} characters in {} bytes",
            row.max,
            submitted.chars().count(),
            submitted.len()
        );

        let (emulator, reply) = drive(&row, Size::AtTheMaximum, &submitted, &label).await;
        assert_eq!(
            reply.status, 200,
            "case {label:?}: expected a value at the declared maximum to be admitted with HTTP \
             200, got {} / {}",
            reply.status, reply.body
        );

        // And the admitted value is what the service STORED: read back through the operation
        // that reports the member, never off the state struct.
        let stored = match row.call {
            Call::PutAlias => emulator.get_alias().await.string("accountAlias"),
            Call::Register => reply.string("teamId"),
            Call::Create | Call::Update => {
                let team_id = if row.path == "teamId" {
                    submitted.clone()
                } else {
                    TEAM_ID.to_string()
                };
                let channel_id = if row.path == "channelId" {
                    submitted.clone()
                } else {
                    CHANNEL_ID.to_string()
                };
                emulator
                    .listed(&team_id, &channel_id)
                    .await
                    .and_then(|listed| {
                        listed
                            .get(row.path)
                            .and_then(Value::as_str)
                            .map(str::to_string)
                    })
            }
        };
        assert_eq!(
            stored.as_deref(),
            Some(submitted.as_str()),
            "case {label:?}: expected the stored {} to read back as the submitted value of {} \
             characters, got {stored:?}",
            row.path,
            row.max
        );
    }
}
