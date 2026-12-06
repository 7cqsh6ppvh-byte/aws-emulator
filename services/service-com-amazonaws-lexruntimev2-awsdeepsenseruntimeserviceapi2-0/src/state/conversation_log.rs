// SPDX-License-Identifier: CC0-1.0

//! The CONVERSATION LOG one turn appends to the destination the addressed alias
//! configures.
//!
//! "Determines whether conversation logs should be stored for an alias"
//! (`TextLogSetting$enabled`): the destination is the ALIAS's, not the bot's and
//! not the intent's, so a turn's log record follows the alias it was addressed
//! through — one alias of a bot can log a conversation while another logs
//! nothing, which is how a client keeps its environments apart. The destination
//! is "the Amazon CloudWatch Logs log group where the text and metadata logs are
//! delivered. The log group must exist before you enable logging"
//! (`CloudWatchLogGroupLogDestination`), so the record goes into the group the
//! account already holds under that name and this service creates none.
//!
//! The write is made THROUGH THIS EMULATOR, over the in-process transport the
//! framework hands this crate, into the CloudWatch Logs it mounts: what a client
//! reads back with `GetLogEvents` is the record this turn delivered. It is BEST
//! EFFORT, as every vended-logs delivery is — a group the account has since
//! deleted, or a write CloudWatch Logs refuses, loses the record and is traced
//! rather than failing a turn the caller has already been answered.
//!
//! What a record carries is the turn itself, written from the model's own schemas
//! ([`super::code_hook::struct_json`]) so the log and the code-hook event cannot
//! describe one turn two ways — with ONE difference, which is the whole point of
//! the slot setting: `obfuscationSetting` "determines whether Amazon Lex obscures
//! slot values in conversation logs", so a slot the bot marked obfuscated is
//! masked in the LOGGED copy while the turn, its response and the event handed to
//! a code hook carry the value in clear.

use std::time::SystemTime;

use serde_json::{json, Value};
use service_com_amazonaws_lexmodelsv2_lexmodelbuildingservicev2 as lexmodels;

use super::bot_model::BotLocaleModel;
use super::code_hook::{list_json, struct_json, INPUT_MODE_TEXT, MESSAGE_VERSION};
use super::{SessionKey, Turn};
use crate::ops::types::SessionState;

/// The `aws.api#service$arnNamespace` a CloudWatch Logs log-group ARN carries,
/// which is what [`::service_common::arn::region_of`] matches that ARN against to
/// read the Region the group lives in.
const LOGS_ARN_NAMESPACE: &str = "logs";

/// The most log destinations one turn delivers to.
///
/// `ConversationLogSettings$textLogSettings` is a list a client fills, and every
/// entry of it costs this turn one write, so the work one turn can be made to do
/// is bounded here. Well past the one destination a bot alias is configured with
/// in practice.
const MAX_LOG_DESTINATIONS: usize = 4;

/// Where one turn's log record goes, and the Region of the service that holds it.
#[derive(Debug, Clone)]
pub struct LogDestination {
    /// The Region the log group lives in, read off its own ARN.
    pub region: String,
    /// The name of the group, read off that ARN.
    pub log_group: String,
    /// The configured `logPrefix`: "the prefix of the log stream name within the
    /// log group that you specified".
    pub log_prefix: String,
}

/// The text logging one bot alias is configured with, for one locale: the
/// identity a record names the bot by, and every destination the record goes to.
#[derive(Debug, Clone)]
pub struct TextLogging {
    bot_name: String,
    bot_alias_name: String,
    bot_version: String,
    destinations: Vec<LogDestination>,
}

/// The text logging the alias `bot_alias_id` of `bot_id` configures, or `None`
/// where it configures none that this turn can deliver to.
///
/// Every level of the setting is optional, and only an ENABLED entry whose
/// destination names a log group is a destination at all: an alias with no
/// conversation log settings, with audio settings alone, with the text setting
/// turned off, or naming something that is no log-group ARN logs nothing, which
/// is what a client that configured none observes.
pub fn text_logging<Eng: Send + Sync + 'static>(
    engine: &Eng,
    bot_id: &str,
    bot_alias_id: &str,
) -> Option<TextLogging> {
    let control_plane = lexmodels::state::service_state(engine)?;
    let mut control_plane = control_plane.lock();
    let bot_name = control_plane
        .settled_bot(bot_id)
        .map(|bot| bot.bot_name.clone())?;
    let alias = control_plane
        .bot_aliases
        .get(&lexmodels::state::bot_alias_key(bot_id, bot_alias_id))?;
    let destinations: Vec<LogDestination> = alias
        .conversation_log_settings
        .as_ref()?
        .text_log_settings
        .iter()
        .flatten()
        .filter(|setting| setting.enabled)
        .filter_map(|setting| destination(&setting.destination.cloud_watch))
        .take(MAX_LOG_DESTINATIONS)
        .collect();
    if destinations.is_empty() {
        return None;
    }
    Some(TextLogging {
        bot_name,
        bot_alias_name: alias.bot_alias_name.clone(),
        bot_version: alias.bot_version.clone(),
        destinations,
    })
}

/// The destination one configured CloudWatch Logs entry names, or `None` where it
/// names no log group at all.
///
/// The group is read off the ARN the setting carries — the name
/// ([`::service_common::cloudwatch_logs::log_group_of_arn`]) and the Region the
/// group lives in — because that ARN is what the account pointed the alias at.
fn destination(
    configured: &lexmodels::ops::types::CloudWatchLogGroupLogDestination,
) -> Option<LogDestination> {
    let arn = configured.cloud_watch_log_group_arn.trim();
    let log_group = ::service_common::cloudwatch_logs::log_group_of_arn(arn)?;
    let region = ::service_common::arn::region_of(arn, LOGS_ARN_NAMESPACE)
        .unwrap_or(lexmodels::state::DEFAULT_REGION);
    Some(LogDestination {
        region: region.to_string(),
        log_group: log_group.to_string(),
        log_prefix: configured.log_prefix.clone(),
    })
}

/// APPEND this turn's record to every destination the addressed alias configures.
///
/// Call it with no state guard held: it awaits the writes. A turn whose alias
/// configures no text logging writes nothing and reaches CloudWatch Logs not at
/// all.
pub async fn log_turn<Eng: Send + Sync + 'static>(
    engine: &Eng,
    ctx: &smithy_server_runtime::OperationContext<'_>,
    key: &SessionKey,
    model: &BotLocaleModel,
    now: SystemTime,
    transcript: &str,
    turn: &Turn,
) {
    let Some(logging) = text_logging(engine, &key.bot_id, &key.bot_alias_id) else {
        return;
    };
    let Some(record) = record(key, model, &logging, now, transcript, turn) else {
        ::tracing::warn!(
            session_id = %key.session_id,
            "this turn could not be written as a conversation log record, so none was \
             delivered"
        );
        return;
    };
    let message = record.to_string();
    for destination in &logging.destinations {
        let written = ::service_common::cloudwatch_logs::delivered_into_held_group(
            ctx,
            &destination.region,
            &destination.log_group,
            &log_stream_name(destination, key),
            ::std::slice::from_ref(&message),
        )
        .await;
        if !written {
            ::tracing::warn!(
                log_group = %destination.log_group,
                "the log group this alias's text log settings name did not take the turn's \
                 conversation log record"
            );
        }
    }
}

/// The stream one conversation's records are appended to.
///
/// It BEGINS with the configured prefix — "the prefix of the log stream name
/// within the log group that you specified" — and is completed by the address the
/// conversation was held at, so one group carries the records of every bot, alias
/// and locale pointed at it without two of them sharing a stream.
fn log_stream_name(destination: &LogDestination, key: &SessionKey) -> String {
    let address = format!(
        "{}/{}/{}",
        key.bot_id, key.bot_alias_id, key.locale_id
    );
    let prefix = destination.log_prefix.trim_end_matches('/');
    if prefix.is_empty() {
        return address;
    }
    format!("{prefix}/{address}")
}

/// One turn as the record its conversation log carries, or `None` when this
/// service could not write the turn as JSON at all.
///
/// The turn's own shapes are written from the model's schemas, so the record
/// describes the turn exactly as the response and the code-hook event do, and
/// then the obfuscation rule is applied to THIS copy alone. The `inputMode` is
/// the one this service interprets a turn in, for the same reason the event
/// reports it ([`INPUT_MODE_TEXT`]).
fn record(
    key: &SessionKey,
    model: &BotLocaleModel,
    logging: &TextLogging,
    now: SystemTime,
    transcript: &str,
    turn: &Turn,
) -> Option<Value> {
    let mut session_state = struct_json("sessionState", &SessionState::SCHEMA, &turn.session_state)
        .ok()?;
    let mut interpretations = list_json("interpretations", &turn.interpretations).ok()?;
    let mut transcript = transcript.to_string();
    for slot in obfuscated_slots(model, turn) {
        mask_slot(&mut session_state, &slot, &mut transcript);
        mask_slot(&mut interpretations, &slot, &mut transcript);
    }
    Some(json!({
        "messageVersion": MESSAGE_VERSION,
        "bot": {
            "id": key.bot_id,
            "name": logging.bot_name,
            "aliasId": key.bot_alias_id,
            "aliasName": logging.bot_alias_name,
            "localeId": key.locale_id,
            "version": logging.bot_version,
        },
        "sessionId": turn.session_id,
        "inputTranscript": transcript,
        "inputMode": INPUT_MODE_TEXT,
        "interpretations": interpretations,
        "sessionState": session_state,
        // Did the utterance match no intent of the bot — the turn Amazon Lex V2
        // answers with the locale's fallback intent, "the intent used when it
        // can't determine another intent to invoke"?
        "missedUtterance": missed_utterance(model, turn),
        "timestamp": timestamp(now),
    }))
}

/// The names of the slots of this turn's intent whose values are obscured in the
/// logs ([`super::bot_model::ModelSlot::obfuscated`]).
fn obfuscated_slots(model: &BotLocaleModel, turn: &Turn) -> Vec<String> {
    let Some(intent) = turn
        .session_state
        .intent
        .as_ref()
        .and_then(|intent| model.intent(&intent.name))
    else {
        return Vec::new();
    };
    intent
        .slots
        .iter()
        .filter(|slot| slot.obfuscated)
        .map(|slot| slot.name.clone())
        .collect()
}

/// Did this turn fall to the locale's fallback intent?
fn missed_utterance(model: &BotLocaleModel, turn: &Turn) -> bool {
    turn.session_state
        .intent
        .as_ref()
        .is_some_and(|intent| intent.name == model.fallback_intent_name())
}

/// The instant the turn was taken, as the ISO-8601 instant in UTC a log record
/// reports it at.
fn timestamp(now: SystemTime) -> String {
    ::chrono::DateTime::<::chrono::Utc>::from(now)
        .format("%Y-%m-%dT%H:%M:%S%.3fZ")
        .to_string()
}

/// What an obfuscated slot's value reads as in the log: the slot's own NAME in
/// braces, which is what Amazon Lex puts in place of a value it obscures.
fn mask_of(slot: &str) -> String {
    format!("{{{slot}}}")
}

/// Mask every value `slot` holds anywhere in `document`, and in `transcript` the
/// words the user said for it.
///
/// A slot's value travels under the one modelled shape wherever it is reported —
/// the dialog state's intent and every interpretation's — so the masking walks
/// for the slot by NAME and replaces what it holds: a scalar value, each entry of
/// a list of values, and the values of the constituent sub slots below it. The
/// words that produced it are masked in the transcript too, since logging the
/// utterance in clear would report the value the setting obscures.
fn mask_slot(document: &mut Value, slot: &str, transcript: &mut String) {
    let mask = mask_of(slot);
    let mut said: Vec<String> = Vec::new();
    mask_entries(document, slot, &mask, &mut said);
    for words in said {
        if !words.is_empty() && words != mask {
            *transcript = transcript.replace(&words, &mask);
        }
    }
}

/// Walk `document` for the `slots` maps it carries, mask what each holds for
/// `slot`, and collect the words the user said for it.
fn mask_entries(document: &mut Value, slot: &str, mask: &str, said: &mut Vec<String>) {
    match document {
        Value::Object(members) => {
            for (name, member) in members.iter_mut() {
                if name == "slots" {
                    if let Some(entries) = member.as_object_mut() {
                        for (slot_name, entry) in entries.iter_mut() {
                            if slot_name.eq_ignore_ascii_case(slot) && !entry.is_null() {
                                collect_said(entry, said);
                                mask_value(entry, mask);
                            }
                        }
                    }
                    continue;
                }
                mask_entries(member, slot, mask, said);
            }
        }
        Value::Array(elements) => {
            for element in elements.iter_mut() {
                mask_entries(element, slot, mask, said);
            }
        }
        _ => {}
    }
}

/// The words the user said for the value `entry` holds, which are what the
/// transcript has to be masked of.
fn collect_said(entry: &Value, said: &mut Vec<String>) {
    match entry {
        Value::Object(members) => {
            for (name, member) in members {
                if name == "originalValue" {
                    if let Some(words) = member.as_str() {
                        said.push(words.to_string());
                    }
                    continue;
                }
                collect_said(member, said);
            }
        }
        Value::Array(elements) => {
            for element in elements {
                collect_said(element, said);
            }
        }
        _ => {}
    }
}

/// Replace every value nested under a slot entry with `mask`.
fn mask_value(entry: &mut Value, mask: &str) {
    match entry {
        Value::Object(members) => {
            for (name, member) in members.iter_mut() {
                match name.as_str() {
                    "originalValue" | "interpretedValue" => *member = json!(mask),
                    "resolvedValues" => {
                        if member.is_array() {
                            *member = json!([mask]);
                        }
                    }
                    _ => mask_value(member, mask),
                }
            }
        }
        Value::Array(elements) => {
            for element in elements.iter_mut() {
                mask_value(element, mask);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    //! The masking itself, over the shapes a slot value is reported under; the
    //! delivery is driven end to end against the CloudWatch Logs this emulator
    //! mounts in `core/router/tests/all/lexv2_runtime_conversation_text_logs.rs`.

    use super::*;

    #[test]
    fn an_obfuscated_slot_is_masked_wherever_the_turn_reports_it() {
        // The turn as JSON: the dialog state's intent and an interpretation of
        // the same utterance, each carrying the one slot map.
        let mut document = json!({
            "intent": {
                "name": "Enrol",
                "slots": {
                    "Member": {
                        "shape": "Scalar",
                        "value": {
                            "originalValue": "12345",
                            "interpretedValue": "12345",
                            "resolvedValues": ["12345"],
                        },
                    },
                    "Plan": {
                        "shape": "Scalar",
                        "value": {
                            "originalValue": "gold",
                            "interpretedValue": "gold",
                            "resolvedValues": ["gold"],
                        },
                    },
                },
            },
        });
        let mut transcript = "enrol 12345 on gold".to_string();
        mask_slot(&mut document, "Member", &mut transcript);

        let masked = &document["intent"]["slots"]["Member"]["value"];
        assert_eq!(
            (
                masked["originalValue"].as_str(),
                masked["interpretedValue"].as_str(),
                masked["resolvedValues"].as_array().map(Vec::len),
            ),
            (Some("{Member}"), Some("{Member}"), Some(1)),
            "the obfuscated slot must carry the mask in every member of its value, got \
             {masked}"
        );
        assert_eq!(
            document["intent"]["slots"]["Plan"]["value"]["interpretedValue"].as_str(),
            Some("gold"),
            "a slot the bot did not mark is logged in clear, got {document}"
        );
        assert_eq!(
            transcript, "enrol {Member} on gold",
            "the words the user said for the obfuscated slot must be masked in the \
             transcript too, got {transcript:?}"
        );
    }

    #[test]
    fn a_slot_reported_as_a_list_and_a_composite_is_masked_throughout() {
        let mut document = json!({
            "intent": {
                "slots": {
                    "Guests": {
                        "shape": "List",
                        "values": [
                            {"shape": "Scalar", "value": {"interpretedValue": "ana"}},
                            {"shape": "Scalar", "value": {"interpretedValue": "bo"}},
                        ],
                    },
                    "Pickup": {
                        "shape": "Composite",
                        "subSlots": {
                            "Time": {
                                "shape": "Scalar",
                                "value": {"interpretedValue": "15:30"},
                            },
                        },
                    },
                },
            },
        });
        let mut transcript = "ana and bo at 15:30".to_string();
        mask_slot(&mut document, "Guests", &mut transcript);
        mask_slot(&mut document, "Pickup", &mut transcript);

        let guests = &document["intent"]["slots"]["Guests"]["values"];
        assert_eq!(
            (
                guests[0]["value"]["interpretedValue"].as_str(),
                guests[1]["value"]["interpretedValue"].as_str(),
            ),
            (Some("{Guests}"), Some("{Guests}")),
            "every value of a list slot must be masked, got {guests}"
        );
        assert_eq!(
            document["intent"]["slots"]["Pickup"]["subSlots"]["Time"]["value"]
                ["interpretedValue"]
                .as_str(),
            Some("{Pickup}"),
            "the values below a composite slot must be masked, got {document}"
        );
    }

    #[test]
    fn a_turn_with_nothing_to_mask_is_logged_as_it_stands() {
        let before = json!({
            "intent": {"slots": {"Plan": {"value": {"interpretedValue": "gold"}}}},
        });
        let mut document = before.clone();
        let mut transcript = "gold".to_string();
        mask_slot(&mut document, "Member", &mut transcript);
        assert_eq!(
            (document, transcript.as_str()),
            (before, "gold"),
            "a slot the turn does not carry masks nothing"
        );
    }
}
