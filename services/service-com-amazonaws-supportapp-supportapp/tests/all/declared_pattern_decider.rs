// SPDX-License-Identifier: CC0-1.0

//! WHICH VALUES the members this service holds to a declared `@pattern` by hand admit, over
//! the wire — every one of them decided by the WHOLE expression its member declares.
//!
//! THE RULE UNDER TEST: a Smithy `@pattern` is an ECMA-262 regular expression, so a member
//! this service takes off the request boundary is admitted exactly when the expression the
//! model declares for it matches the value, read as ECMA-262 reads it — every class that
//! expression names included, and whatever a reader, another whitespace class or another word
//! class would say about one of its characters. The four members this service applies such an
//! expression for are `channelName` (`^.+$`), the `^\S+$` that `teamId`, `channelId` and
//! `paginationToken` share, `accountAlias` (`^[\w\- ]+$`) and `channelRoleArn`
//! (`^arn:aws:iam::[0-9]{12}:role/(.+)$`)
//! (`smithy_query(query="shape",shape="channelName,teamId,channelId,paginationToken,awsAccountAlias,roleArn")`),
//! and the refusal each draws is worded from that same declared text.
//!
//! Why this suite exists beside the per-member ones: the decision used to be reached PER
//! CHARACTER CLASS — one reading of `.`, one of `\S`, one of `\w` — so the three could differ
//! from each other and from the expression a clause quotes. The rows below are the
//! CHARACTERS where the reading of a class parts company with the engine the request
//! boundary's own constraint walk compiles a `@pattern` with: the line separators that walk's
//! `.` admits, the U+FEFF its `\S` admits, the U+0085 its `\S` refuses although the modelled
//! class does not hold it, and the non-ASCII word characters its `\w` admits. Each is driven
//! through an operation that carries the member, on both sides of the rule — refused and
//! recorded nowhere, or served and reported back verbatim — together with a character both
//! readings agree on, so no row is the whole table. `channelRoleArn`'s rows add the parts of
//! an expression no class names at all: the literal ARN text and the twelve-digit account
//! field its `(.+)` follows.
//!
//! Every expected message is the standard validation envelope this service states a declared
//! constraint in, built from the expression as the model spells it with the anchor pair
//! dropped, so a decision taken anywhere but on that declared text fails here.

use serde_json::{json, Value};

use crate::error_message_templates::pattern_refusal;
use crate::slack_channel_configurations::{role_arn, Emulator, Reply};

/// The `(teamId, channelId)` a row that is not about one of those members names, and the
/// `channelName` a row that is not about that member carries. All three are values their own
/// member's declared expression admits, so what a row is refused for is the value it submits.
const TEAM_ID: &str = "T012ABCDEFG";
const CHANNEL_ID: &str = "C01234A5BCD";
const CHANNEL_NAME: &str = "aws-support";

/// The declared expressions, as the model spells them — ANCHORED, written out here so what
/// this suite holds the service to is the model's text and not the crate's constant
/// (`smithy_query(query="shape",shape="channelName,teamId,awsAccountAlias,roleArn")`).
const CHANNEL_NAME_DECLARED_PATTERN: &str = r"^.+$";
const SLACK_ID_DECLARED_PATTERN: &str = r"^\S+$";
const ACCOUNT_ALIAS_DECLARED_PATTERN: &str = r"^[\w\- ]+$";

/// What a clause reporting `declared` states: the model's text with the anchor pair the model
/// brackets it with dropped, which is this service's shared rendering of a reported
/// expression.
fn without_the_anchor_pair(declared: &str) -> &str {
    declared
        .strip_prefix('^')
        .and_then(|body| body.strip_suffix('$'))
        .unwrap_or_else(|| {
            panic!("every @pattern this service declares is bracketed by ^ and $: {declared:?}")
        })
}

/// Whether the expression a row is about ADMITS the value it submits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Decision {
    /// The value is one the declared expression matches, so the operation serves it.
    Admitted,
    /// The value is one it does not match, so the operation refuses it and records nothing.
    Refused,
}

/// Require `reply` to be the modelled refusal of a declared `@pattern` on `member`: the
/// standard single-violation envelope naming the submitted value, the member path and the
/// expression without its anchor pair.
fn assert_pattern_refusal(case: &str, member: &str, declared: &str, submitted: &str, reply: &Reply) {
    assert_eq!(
        reply.status, 400,
        "case {case:?} ({submitted:?}): expected HTTP 400, got {} / {}",
        reply.status, reply.body
    );
    assert_eq!(
        reply.error_type, "ValidationException",
        "case {case:?} ({submitted:?}): expected ValidationException, got {:?} / {}",
        reply.error_type, reply.body
    );
    let expected = pattern_refusal(submitted, member, without_the_anchor_pair(declared));
    let message = reply.string("message").unwrap_or_else(|| {
        panic!(
            "case {case:?} ({submitted:?}): the refusal carries no message: {}",
            reply.body
        )
    });
    assert_eq!(
        message, expected,
        "case {case:?} ({submitted:?}): expected {expected:?}, got {message:?}"
    );
}

/// Require `reply` to be a served answer.
fn assert_served(case: &str, submitted: &str, reply: &Reply) {
    assert_eq!(
        reply.status, 200,
        "case {case:?} ({submitted:?}): expected HTTP 200, got {} / {}",
        reply.status, reply.body
    );
}

/// A create body carrying `channel_name` for the fixture pair.
fn create_with_channel_name(channel_name: &str) -> Value {
    json!({
        "teamId": TEAM_ID,
        "channelId": CHANNEL_ID,
        "channelName": channel_name,
        "notifyOnCaseSeverity": "none",
        "channelRoleArn": role_arn("SupportAppRole"),
    })
}

/// A create body for `(team_id, channel_id)`, with everything else the model requires.
fn create_with_pair(team_id: &str, channel_id: &str) -> Value {
    json!({
        "teamId": team_id,
        "channelId": channel_id,
        "channelName": CHANNEL_NAME,
        "notifyOnCaseSeverity": "none",
        "channelRoleArn": role_arn("SupportAppRole"),
    })
}

/// The member of a listed configuration, or `None` when nothing is stored for the pair.
async fn listed_member(
    emulator: &Emulator,
    team_id: &str,
    channel_id: &str,
    member: &str,
) -> Option<String> {
    emulator.listed(team_id, channel_id).await.map(|listed| {
        listed
            .get(member)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    })
}

/// `channelName`'s rows: the characters the two readings of a `.` part company over, the one
/// they agree on, and the characters that are spacing or control to a reader while the
/// expression's `.` matches them. Source for which characters a `.` does NOT match: the
/// ECMA-262 LineTerminator production — line feed, carriage return, U+2028 and U+2029.
fn channel_name_rows() -> Vec<(&'static str, String, Decision)> {
    vec![
        (
            "the line separator U+2028, which the boundary's own engine admits",
            "aws\u{2028}support".to_string(),
            Decision::Refused,
        ),
        (
            "the paragraph separator U+2029, which the boundary's own engine admits",
            "aws\u{2029}support".to_string(),
            Decision::Refused,
        ),
        (
            "a carriage return, which the boundary's own engine admits",
            "aws\rsupport".to_string(),
            Decision::Refused,
        ),
        (
            "a line feed, which both readings of the class exclude",
            "aws\nsupport".to_string(),
            Decision::Refused,
        ),
        (
            "a line terminator as the whole name",
            "\u{2028}".to_string(),
            Decision::Refused,
        ),
        (
            "the next-line character U+0085, which no LineTerminator production names",
            "aws\u{0085}support".to_string(),
            Decision::Admitted,
        ),
        (
            "the zero width no-break space U+FEFF, which a `.` matches",
            "aws\u{FEFF}support".to_string(),
            Decision::Admitted,
        ),
        (
            "a tab, which a `.` matches",
            "aws\tsupport".to_string(),
            Decision::Admitted,
        ),
    ]
}

/// The rows for the `\S`-based expression the Slack ids and the pagination token share: the
/// characters the two readings of the class part company over at BOTH ends, a character both
/// exclude, and ids the expression admits. Source for the class: the ECMA-262 WhiteSpace and
/// LineTerminator productions — which hold U+FEFF and do NOT hold U+0085.
fn slack_id_rows() -> Vec<(&'static str, String, Decision)> {
    vec![
        (
            "the zero width no-break space U+FEFF, which the boundary's own `\\S` admits",
            "C0123\u{FEFF}45".to_string(),
            Decision::Refused,
        ),
        (
            "a space, which both readings of the class exclude",
            "C0123 45".to_string(),
            Decision::Refused,
        ),
        (
            "the Ogham space mark U+1680, a Space_Separator character",
            "C0123\u{1680}45".to_string(),
            Decision::Refused,
        ),
        (
            "the next-line character U+0085, which the boundary's own `\\S` refuses",
            "C0123\u{0085}45".to_string(),
            Decision::Admitted,
        ),
        (
            "the zero width space U+200B, which is no WhiteSpace production's member",
            "C0123\u{200B}45".to_string(),
            Decision::Admitted,
        ),
    ]
}

/// `accountAlias`'s rows: one non-ASCII word character of each kind the UNICODE class the
/// boundary's own engine reads carries, and the ASCII members the declared class really does
/// admit. Source for the class: the ECMA-262 reading of `\w` as `[A-Za-z0-9_]`, beside the
/// escaped literal hyphen and the space the expression writes.
fn account_alias_rows() -> Vec<(&'static str, String, Decision)> {
    vec![
        (
            "a Latin letter with a diaeresis, which the boundary's own `\\w` admits",
            "my-tüam".to_string(),
            Decision::Refused,
        ),
        (
            "a Cyrillic letter, which the boundary's own `\\w` admits",
            "myжteam".to_string(),
            Decision::Refused,
        ),
        (
            "an Arabic-Indic digit, which the boundary's own `\\w` admits",
            "my٣team".to_string(),
            Decision::Refused,
        ),
        (
            "the undertie U+203F, a connector punctuation character",
            "my\u{203F}team".to_string(),
            Decision::Refused,
        ),
        (
            "a slash, which neither reading of the class admits",
            "my/team".to_string(),
            Decision::Refused,
        ),
        (
            "every ASCII kind the class admits at once",
            "aZ_9 -team".to_string(),
            Decision::Admitted,
        ),
    ]
}

/// `channelRoleArn`'s rows, which span its `(.+)` tail AND the parts of the expression no
/// character class names: the literal ARN text and the twelve-digit account field. A value
/// the member's form does not admit is the pass-role refusal rather than a validation clause,
/// which is the class this member's rule answers in.
fn role_arn_rows() -> Vec<(&'static str, String, Decision)> {
    vec![
        (
            "a line separator U+2028 in the role name, which the boundary's own `.` admits",
            role_arn("Support\u{2028}AppRole"),
            Decision::Refused,
        ),
        (
            "a line feed in the role name, which both readings of the class exclude",
            role_arn("Support\nAppRole"),
            Decision::Refused,
        ),
        (
            "no role name after role/, which the `+` requires",
            role_arn(""),
            Decision::Refused,
        ),
        (
            "an account field that is not twelve digits",
            "arn:aws:iam::12345:role/SupportAppRole".to_string(),
            Decision::Refused,
        ),
        (
            "the literal text of another resource type",
            format!(
                "arn:aws:iam::{account}:user/SupportAppUser",
                account = engine::EMULATOR_ACCOUNT_ID
            ),
            Decision::Refused,
        ),
        (
            "the next-line character U+0085 in the role name, which a `.` matches",
            role_arn("Support\u{0085}AppRole"),
            Decision::Admitted,
        ),
        (
            "a role under a path, which the `(.+)` admits",
            role_arn("service-role/SupportAppRole"),
            Decision::Admitted,
        ),
    ]
}

#[tokio::test]
async fn a_channel_name_is_decided_by_its_whole_declared_expression() {
    for (case, submitted, decision) in channel_name_rows() {
        let emulator = Emulator::new();
        let created = emulator
            .create_in_registered_workspace(create_with_channel_name(&submitted))
            .await;
        match decision {
            Decision::Refused => {
                assert_pattern_refusal(
                    case,
                    "channelName",
                    CHANNEL_NAME_DECLARED_PATTERN,
                    &submitted,
                    &created,
                );
                let listed = emulator.listed(TEAM_ID, CHANNEL_ID).await;
                assert!(
                    listed.is_none(),
                    "case {case:?} ({submitted:?}): expected no configuration to be recorded, \
                     got {listed:?}"
                );
            }
            Decision::Admitted => {
                assert_served(case, &submitted, &created);
                let listed = listed_member(&emulator, TEAM_ID, CHANNEL_ID, "channelName").await;
                assert_eq!(
                    listed.as_deref(),
                    Some(submitted.as_str()),
                    "case {case:?}: expected the created channel name to be reported, got \
                     {listed:?}"
                );
            }
        }

        // The other operation that writes the member answers the same row the same way, so
        // the decision is the member's and not one write's.
        let emulator = Emulator::new();
        let fixture = emulator
            .create_in_registered_workspace(create_with_channel_name(CHANNEL_NAME))
            .await;
        assert_served(case, CHANNEL_NAME, &fixture);
        let updated = emulator
            .update(json!({
                "teamId": TEAM_ID,
                "channelId": CHANNEL_ID,
                "channelName": submitted.clone(),
            }))
            .await;
        match decision {
            Decision::Refused => {
                assert_pattern_refusal(
                    case,
                    "channelName",
                    CHANNEL_NAME_DECLARED_PATTERN,
                    &submitted,
                    &updated,
                );
                let stored = listed_member(&emulator, TEAM_ID, CHANNEL_ID, "channelName").await;
                assert_eq!(
                    stored.as_deref(),
                    Some(CHANNEL_NAME),
                    "case {case:?} ({submitted:?}): expected the stored channel name to be \
                     unchanged, got {stored:?}"
                );
            }
            Decision::Admitted => {
                assert_served(case, &submitted, &updated);
                assert_eq!(
                    updated.string("channelName"),
                    Some(submitted.clone()),
                    "case {case:?}: expected the update to answer with the new channel name, \
                     got {}",
                    updated.body
                );
            }
        }
    }
}

#[tokio::test]
async fn a_slack_id_is_decided_by_its_whole_declared_expression() {
    for (case, submitted, decision) in slack_id_rows() {
        // The member as `teamId`, on the operation that carries it beside another patterned
        // member. A value outside the expression is refused before the account's store is
        // reached, so a row the expression rejects needs no registered workspace — and could
        // not have one, the registration carrying the same member.
        let emulator = Emulator::new();
        let body = create_with_pair(&submitted, CHANNEL_ID);
        let created = match decision {
            Decision::Refused => emulator.create(body).await,
            Decision::Admitted => emulator.create_in_registered_workspace(body).await,
        };
        match decision {
            Decision::Refused => {
                assert_pattern_refusal(
                    case,
                    "teamId",
                    SLACK_ID_DECLARED_PATTERN,
                    &submitted,
                    &created,
                );
                let listed = emulator.listed(&submitted, CHANNEL_ID).await;
                assert!(
                    listed.is_none(),
                    "case {case:?} ({submitted:?}): expected no configuration to be recorded, \
                     got {listed:?}"
                );
            }
            Decision::Admitted => {
                assert_served(case, &submitted, &created);
                let listed = listed_member(&emulator, &submitted, CHANNEL_ID, "teamId").await;
                assert_eq!(
                    listed.as_deref(),
                    Some(submitted.as_str()),
                    "case {case:?}: expected the created team id to be reported, got {listed:?}"
                );
            }
        }

        // The same expression as `channelId`.
        let emulator = Emulator::new();
        let created = emulator
            .create_in_registered_workspace(create_with_pair(TEAM_ID, &submitted))
            .await;
        match decision {
            Decision::Refused => assert_pattern_refusal(
                case,
                "channelId",
                SLACK_ID_DECLARED_PATTERN,
                &submitted,
                &created,
            ),
            Decision::Admitted => {
                assert_served(case, &submitted, &created);
                let listed = listed_member(&emulator, TEAM_ID, &submitted, "channelId").await;
                assert_eq!(
                    listed.as_deref(),
                    Some(submitted.as_str()),
                    "case {case:?}: expected the created channel id to be reported, got \
                     {listed:?}"
                );
            }
        }

        // And the operation that carries the member ALONE.
        let emulator = Emulator::new();
        let registered = emulator.register_workspace(&submitted).await;
        match decision {
            Decision::Refused => assert_pattern_refusal(
                case,
                "teamId",
                SLACK_ID_DECLARED_PATTERN,
                &submitted,
                &registered,
            ),
            Decision::Admitted => assert_served(case, &submitted, &registered),
        }
    }
}

#[tokio::test]
async fn a_pagination_token_is_decided_by_the_same_declared_expression() {
    // The third member that declares the expression. A token the expression does not admit
    // draws the member's own `@pattern` clause; a token it DOES admit is past the expression
    // and is answered by the rule about which positions a listing of this service names, so
    // that answer states no expression at all.
    for (case, submitted, decision) in slack_id_rows() {
        let emulator = Emulator::new();
        let listing = emulator.list(Some(&submitted)).await;
        match decision {
            Decision::Refused => assert_pattern_refusal(
                case,
                "nextToken",
                SLACK_ID_DECLARED_PATTERN,
                &submitted,
                &listing,
            ),
            Decision::Admitted => {
                let message = listing.string("message").unwrap_or_default();
                assert!(
                    !message.contains("regular expression pattern"),
                    "case {case:?} ({submitted:?}): expected a token the expression admits to \
                     be answered past it, got {message:?}"
                );
            }
        }
    }
}

#[tokio::test]
async fn an_account_alias_is_decided_by_its_whole_declared_expression() {
    for (case, submitted, decision) in account_alias_rows() {
        let emulator = Emulator::new();
        let put = emulator.put_alias(&submitted).await;
        match decision {
            Decision::Refused => {
                assert_pattern_refusal(
                    case,
                    "accountAlias",
                    ACCOUNT_ALIAS_DECLARED_PATTERN,
                    &submitted,
                    &put,
                );
                let got = emulator.get_alias().await;
                assert_served(case, &submitted, &got);
                assert_eq!(
                    got.string("accountAlias"),
                    None,
                    "case {case:?} ({submitted:?}): expected no alias to be recorded, got {}",
                    got.body
                );
            }
            Decision::Admitted => {
                assert_served(case, &submitted, &put);
                let got = emulator.get_alias().await;
                assert_served(case, &submitted, &got);
                assert_eq!(
                    got.string("accountAlias"),
                    Some(submitted.clone()),
                    "case {case:?}: expected the persisted alias to be reported, got {}",
                    got.body
                );
            }
        }
    }
}

#[tokio::test]
async fn a_channel_role_arn_is_decided_by_its_whole_declared_expression() {
    for (case, submitted, decision) in role_arn_rows() {
        let emulator = Emulator::new();
        let created = emulator
            .create_in_registered_workspace(json!({
                "teamId": TEAM_ID,
                "channelId": CHANNEL_ID,
                "channelName": CHANNEL_NAME,
                "notifyOnCaseSeverity": "none",
                "channelRoleArn": submitted.clone(),
            }))
            .await;
        match decision {
            Decision::Refused => {
                assert_eq!(
                    created.status, 403,
                    "case {case:?} ({submitted:?}): expected HTTP 403, got {} / {}",
                    created.status, created.body
                );
                assert_eq!(
                    created.error_type, "AccessDeniedException",
                    "case {case:?} ({submitted:?}): expected AccessDeniedException, got {:?} / {}",
                    created.error_type, created.body
                );
                let listed = emulator.listed(TEAM_ID, CHANNEL_ID).await;
                assert!(
                    listed.is_none(),
                    "case {case:?} ({submitted:?}): expected no configuration to be recorded, \
                     got {listed:?}"
                );
            }
            Decision::Admitted => {
                assert_served(case, &submitted, &created);
                let listed =
                    listed_member(&emulator, TEAM_ID, CHANNEL_ID, "channelRoleArn").await;
                assert_eq!(
                    listed.as_deref(),
                    Some(submitted.as_str()),
                    "case {case:?}: expected the created role ARN to be reported, got {listed:?}"
                );
            }
        }
    }
}
