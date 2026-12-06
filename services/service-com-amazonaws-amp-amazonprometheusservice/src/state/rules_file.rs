// SPDX-License-Identifier: CC0-1.0

//! The Prometheus RULES FILE a rule groups namespace holds, read once.
//!
//! `RuleGroupsNamespaceData` is a blob — stored byte for byte, whatever it holds — and what
//! that blob IS is a Prometheus rule groups file: `groups:` carrying a sequence of rule
//! groups, each with a `name`, an optional evaluation `interval` and a `rules` sequence whose
//! items each name a recording rule (`record`) or an alerting rule (`alert`) and the PromQL
//! `expr` it evaluates. (`RuleGroupsNamespaceData` links to that structure as "the rule
//! groups namespace structure".)
//!
//! ONE reading of that file serves everything this crate decides from it: the published
//! bound on the combined length of a namespace name and a rule group name
//! ([`crate::state::rule_group_name_bound_exceeded`]) and the rule evaluations the ruler
//! performs ([`crate::state::ruler`]).
//!
//! Read with `yaml-rust2` — the YAML 1.2 implementation the sibling apigateway,
//! cloudformation and greengrassv2 crates already read caller-supplied documents with —
//! driven EVENT BY EVENT rather than loaded into a tree, so nothing recurses over a
//! caller-supplied document and an alias (the one way a YAML body amplifies itself) is not
//! expanded. Every bound on what one file costs to read is here: the parse events read
//! ([`MAX_RULES_FILE_EVENTS`]), the collections tracked ([`MAX_RULES_FILE_DEPTH`]) and the
//! groups and rules kept ([`MAX_RULE_GROUPS`], [`MAX_RULES_PER_GROUP`]).
//!
//! A blob that is not UTF-8, not YAML, or carries no top-level `groups` sequence declares no
//! rule group at all: nothing else about the file is judged here.

use std::time::Duration;

/// The mapping key a Prometheus rules file carries its rule groups under.
const RULE_GROUPS_KEY: &str = "groups";
/// The key each group carries its name under; see [`RULE_GROUPS_KEY`].
const RULE_GROUP_NAME_KEY: &str = "name";
/// The key a group states its own evaluation interval under.
const RULE_GROUP_INTERVAL_KEY: &str = "interval";
/// The key a group carries its rules under.
const RULE_GROUP_RULES_KEY: &str = "rules";
/// The key a RECORDING rule carries its name under.
const RECORDING_RULE_KEY: &str = "record";
/// The key an ALERTING rule carries its name under.
const ALERTING_RULE_KEY: &str = "alert";
/// The key either kind of rule carries the PromQL it evaluates under.
const RULE_EXPRESSION_KEY: &str = "expr";
/// The key either kind of rule states the labels of what it produces under.
const RULE_LABELS_KEY: &str = "labels";

/// How many parse events of a caller-supplied rules file are read. The reader is driven
/// event by event off an iterative state machine, so this bounds the WORK one request can
/// ask of it (nothing recurses over the document): a file longer than this is read as far as
/// this bound and no further.
const MAX_RULES_FILE_EVENTS: usize = 1 << 20;

/// How deeply the reader follows a caller-supplied rules file. A rule's own members sit
/// exactly five collections deep (`groups` -> group -> `rules` -> rule -> value), so a
/// document that nests further carries nothing this reader has to track.
const MAX_RULES_FILE_DEPTH: usize = 32;

/// How many rule groups of one file are kept, and how many rules of one group — the bound on
/// what one stored blob costs to READ, beside the bound on the blob itself. Far above the
/// handful of groups a rules file really declares.
const MAX_RULE_GROUPS: usize = 1 << 10;
/// See [`MAX_RULE_GROUPS`].
const MAX_RULES_PER_GROUP: usize = 1 << 10;
/// See [`MAX_RULE_GROUPS`]: the same bound on the labels ONE rule states.
const MAX_LABELS_PER_RULE: usize = 1 << 10;

/// One rule group a rules file declares.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RuleGroup {
    /// The group's `name`, as the file wrote it. Empty when the group states none.
    pub name: String,
    /// The group's own `interval`, when it states one — how often its rules are evaluated.
    pub interval: Option<Duration>,
    /// The rules the group declares, in the order the file lists them.
    pub rules: Vec<Rule>,
}

/// One rule of a rule group: what it is called, what kind of rule it is, the PromQL it
/// evaluates and the labels it states.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Rule {
    /// The rule's name — a recording rule's `record` or an alerting rule's `alert`. Empty
    /// when the rule states neither.
    pub name: String,
    /// Which of the two the file declared it as; see [`RuleKind`].
    pub kind: RuleKind,
    /// The rule's `expr`: the PromQL expression its evaluation evaluates.
    pub expression: String,
    /// The rule's own `labels`, which a recording rule's result series carry and an
    /// alerting rule's alerts do. Sorted, so one stated label set is read one way.
    pub labels: ::std::collections::BTreeMap<String, String>,
}

/// The two kinds of rule a Prometheus rules file declares.
///
/// They differ in what an evaluation PRODUCES: a recording rule's result is INGESTED as the
/// series it names (`record`), which later rules then read; an alerting rule's result is the
/// alerts it fires (`alert`) and ingests no series.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum RuleKind {
    /// `record: <series name>`.
    #[default]
    Recording,
    /// `alert: <alert name>`.
    Alerting,
}

/// The rule groups `data` declares, with the rules of each.
pub fn rule_groups(data: &[u8]) -> Vec<RuleGroup> {
    use ::yaml_rust2::parser::Event;

    let Ok(text) = ::std::str::from_utf8(data) else {
        return Vec::new();
    };
    let mut groups: Vec<RuleGroup> = Vec::new();
    let mut frames: Vec<RulesFrame> = Vec::new();
    let mut parser = ::yaml_rust2::parser::Parser::new_from_str(text);

    for _ in 0..MAX_RULES_FILE_EVENTS {
        // Not a YAML document (or no longer one): there is nothing further to read.
        let Ok((event, _marker)) = parser.next_token() else {
            break;
        };
        match event {
            Event::Scalar(value, ..) => {
                // The first scalar of a mapping pair is the KEY, not a value.
                if let Some(frame) = frames.last_mut() {
                    if !frame.sequence && frame.pending_key.is_none() {
                        frame.pending_key = Some(value);
                        continue;
                    }
                }
                let key = take_pending_key(&mut frames);
                let Some(key) = key else {
                    continue;
                };
                if is_rule_group_item(&frames) {
                    let Some(group) = groups.last_mut() else {
                        continue;
                    };
                    match key.as_str() {
                        RULE_GROUP_NAME_KEY => group.name = value,
                        RULE_GROUP_INTERVAL_KEY => group.interval = prometheus_duration(&value),
                        _ => {}
                    }
                } else if is_rule_item(&frames) {
                    let Some(rule) = groups.last_mut().and_then(|group| group.rules.last_mut())
                    else {
                        continue;
                    };
                    match key.as_str() {
                        RECORDING_RULE_KEY => {
                            rule.name = value;
                            rule.kind = RuleKind::Recording;
                        }
                        ALERTING_RULE_KEY => {
                            rule.name = value;
                            rule.kind = RuleKind::Alerting;
                        }
                        RULE_EXPRESSION_KEY => rule.expression = value,
                        _ => {}
                    }
                } else if is_rule_labels(&frames) {
                    let Some(rule) = groups.last_mut().and_then(|group| group.rules.last_mut())
                    else {
                        continue;
                    };
                    if rule.labels.len() < MAX_LABELS_PER_RULE {
                        rule.labels.insert(key, value);
                    }
                }
            }
            Event::SequenceStart(..) | Event::MappingStart(..) => {
                let sequence = matches!(event, Event::SequenceStart(..));
                let key = take_pending_key(&mut frames);
                if frames.len() >= MAX_RULES_FILE_DEPTH {
                    break;
                }
                frames.push(RulesFrame {
                    sequence,
                    key,
                    pending_key: None,
                });
                // A mapping that has just opened as an item of `groups` IS a rule group,
                // and one that opened as an item of a group's `rules` is a rule of that
                // group: the frames say so, so the record is started here and the scalars
                // that follow fill it in.
                if !sequence && is_rule_group_item(&frames) {
                    if groups.len() >= MAX_RULE_GROUPS {
                        break;
                    }
                    groups.push(RuleGroup::default());
                } else if !sequence && is_rule_item(&frames) {
                    let Some(group) = groups.last_mut() else {
                        continue;
                    };
                    if group.rules.len() >= MAX_RULES_PER_GROUP {
                        break;
                    }
                    group.rules.push(Rule::default());
                }
            }
            Event::SequenceEnd | Event::MappingEnd => {
                frames.pop();
            }
            // An alias copies an anchored node, which is how a YAML body amplifies
            // itself. Nothing here expands one, so the document is read no further.
            Event::Alias(_) => break,
            // A rules file is ONE document; a second one in the same body is not it.
            Event::DocumentEnd | Event::StreamEnd => break,
            _ => {}
        }
    }
    groups
}

/// The rule group NAMES `data` declares — the `name` of each item of its top-level `groups`
/// sequence, which is what the published combined-length bound is measured against.
pub fn rule_group_names(data: &[u8]) -> Vec<String> {
    rule_groups(data)
        .into_iter()
        .filter(|group| !group.name.is_empty())
        .map(|group| group.name)
        .collect()
}

/// The [`Duration`] Prometheus's duration syntax spells `text`, or `None` for text that is
/// not one.
///
/// The syntax is a sequence of `<number><unit>` with no separator, where a unit is one of
/// `ms`, `s`, `m`, `h`, `d`, `w` or `y` (Prometheus's published duration format, in which
/// `1h30m` is an hour and a half). Read as the format defines it rather than by assuming a
/// unit: a value with no unit, with an unknown one, or with a number that is not a number is
/// no duration at all.
fn prometheus_duration(text: &str) -> Option<Duration> {
    if text.is_empty() {
        return None;
    }
    let mut total = Duration::ZERO;
    let mut rest = text;
    while !rest.is_empty() {
        // A term is digits then a unit. Text that is all digits names no unit, so it is no
        // duration — and neither is a term that starts with one.
        let digits_len = rest.find(|character: char| !character.is_ascii_digit())?;
        if digits_len == 0 {
            return None;
        }
        let (digits, after) = rest.split_at(digits_len);
        let unit_len = after
            .find(|character: char| character.is_ascii_digit())
            .unwrap_or(after.len());
        let (unit, remainder) = after.split_at(unit_len);
        total = total.checked_add(span(digits, unit)?)?;
        rest = remainder;
    }
    Some(total)
}

/// One `<number><unit>` term of a Prometheus duration.
fn span(digits: &str, unit: &str) -> Option<Duration> {
    let count: u64 = digits.parse().ok()?;
    let millis_per_unit: u64 = match unit {
        "ms" => 1,
        "s" => 1_000,
        "m" => 60 * 1_000,
        "h" => 60 * 60 * 1_000,
        "d" => 24 * 60 * 60 * 1_000,
        "w" => 7 * 24 * 60 * 60 * 1_000,
        "y" => 365 * 24 * 60 * 60 * 1_000,
        _ => return None,
    };
    count
        .checked_mul(millis_per_unit)
        .map(Duration::from_millis)
}

/// One open collection of the rules file being read.
#[derive(Clone)]
struct RulesFrame {
    /// A sequence keys its children by position, a mapping by name.
    sequence: bool,
    /// The mapping key this collection is the value of, if any.
    key: Option<String>,
    /// For a mapping, the key read but not yet matched with its value.
    pending_key: Option<String>,
}

/// The mapping key the node about to be read is the value of, consumed so it speaks for
/// that node only: a sequence item and the document's root node have none.
fn take_pending_key(frames: &mut [RulesFrame]) -> Option<String> {
    frames.last_mut().and_then(|frame| frame.pending_key.take())
}

/// Whether the open collections are exactly `groups` -> one item: the mapping at the
/// document's root, the sequence its `groups` key carries, and one mapping item of that
/// sequence. A `name` scalar THERE is a rule group's name.
fn is_rule_group_item(frames: &[RulesFrame]) -> bool {
    let [root, groups, item] = frames else {
        return false;
    };
    opens_a_group_item(root, groups, item)
}

/// Whether these three open collections are the document's root mapping, its `groups`
/// sequence and one mapping item of that sequence — which is a rule GROUP.
fn opens_a_group_item(root: &RulesFrame, groups: &RulesFrame, item: &RulesFrame) -> bool {
    !root.sequence
        && root.key.is_none()
        && groups.sequence
        && groups.key.as_deref() == Some(RULE_GROUPS_KEY)
        && !item.sequence
        && item.key.is_none()
}

/// Whether the open collections are `groups` -> one group -> `rules` -> one item: an `expr`
/// or a `record`/`alert` scalar THERE belongs to one rule of that group.
fn is_rule_item(frames: &[RulesFrame]) -> bool {
    let [root, groups, group, rules, item] = frames else {
        return false;
    };
    opens_a_group_item(root, groups, group)
        && rules.sequence
        && rules.key.as_deref() == Some(RULE_GROUP_RULES_KEY)
        && !item.sequence
        && item.key.is_none()
}

/// Whether the open collections are `groups` -> one group -> `rules` -> one rule ->
/// `labels`: a scalar THERE is one label that rule states.
fn is_rule_labels(frames: &[RulesFrame]) -> bool {
    let [root, groups, group, rules, item, labels] = frames else {
        return false;
    };
    is_rule_item(&[
        root.clone(),
        groups.clone(),
        group.clone(),
        rules.clone(),
        item.clone(),
    ]) && !labels.sequence
        && labels.key.as_deref() == Some(RULE_LABELS_KEY)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A rule as a row states it, so a row names only what it is about.
    fn rule(name: &str, kind: RuleKind, expression: &str, labels: &[(&str, &str)]) -> Rule {
        Rule {
            name: name.to_string(),
            kind,
            expression: expression.to_string(),
            labels: labels
                .iter()
                .map(|(label, value)| ((*label).to_string(), (*value).to_string()))
                .collect(),
        }
    }

    /// RULE: a rules file declares its rule groups under `groups`, each with its name, its
    /// own optional evaluation interval and the rules it holds — and a blob that is not such
    /// a file declares none. The rows span what the reading generalises over: the kinds of
    /// rule (recording and alerting), a group that states an interval and one that does not,
    /// the labels a rule states, a document carrying another top-level key beside `groups`,
    /// and three blobs that are no rules file at all.
    #[test]
    fn a_rules_file_declares_its_groups_their_intervals_and_their_rules() {
        let rows: &[(&str, &str, Vec<RuleGroup>)] = &[
            (
                "one group of two rules, with an interval",
                "groups:\n  - name: one\n    interval: 30s\n    rules:\n      - record: \
                 job:up\n        expr: up\n      - alert: Down\n        expr: up == 0\n",
                vec![RuleGroup {
                    name: "one".to_string(),
                    interval: Some(Duration::from_secs(30)),
                    rules: vec![
                        rule("job:up", RuleKind::Recording, "up", &[]),
                        rule("Down", RuleKind::Alerting, "up == 0", &[]),
                    ],
                }],
            ),
            (
                "a recording rule that states labels of its own",
                "groups:\n  - name: pairs\n    rules:\n      - record: pair\n        expr: \
                 vector(1)\n        labels:\n          side: left\n          tier: one\n",
                vec![RuleGroup {
                    name: "pairs".to_string(),
                    interval: None,
                    rules: vec![rule(
                        "pair",
                        RuleKind::Recording,
                        "vector(1)",
                        &[("side", "left"), ("tier", "one")],
                    )],
                }],
            ),
            (
                "two groups, one of them without an interval or rules",
                "groups:\n  - name: first\n    rules:\n      - record: a\n        expr: \
                 a_metric\n  - name: second\n",
                vec![
                    RuleGroup {
                        name: "first".to_string(),
                        interval: None,
                        rules: vec![rule("a", RuleKind::Recording, "a_metric", &[])],
                    },
                    RuleGroup {
                        name: "second".to_string(),
                        interval: None,
                        rules: Vec::new(),
                    },
                ],
            ),
            (
                "a document carrying another top-level key too",
                "note: kept\ngroups:\n  - name: only\n    interval: 1m30s\n    rules:\n      \
                 - alert: Any\n        expr: vector(1)\n",
                vec![RuleGroup {
                    name: "only".to_string(),
                    interval: Some(Duration::from_secs(90)),
                    rules: vec![rule("Any", RuleKind::Alerting, "vector(1)", &[])],
                }],
            ),
            ("not YAML at all", "\u{0}\u{1}not a document", Vec::new()),
            ("YAML with no groups", "other:\n  - name: one\n", Vec::new()),
            ("the empty blob", "", Vec::new()),
        ];
        for (case, text, expected) in rows {
            let read = rule_groups(text.as_bytes());
            assert_eq!(
                &read, expected,
                "case {case:?}: expected {expected:?}, got {read:?}"
            );
        }
    }

    /// RULE: an `interval` is read as Prometheus's duration format — a sequence of
    /// `<number><unit>` — so every published unit is understood and text that is not a
    /// duration states none. The rows span each unit, a multi-term value, and three values
    /// that are no duration.
    #[test]
    fn an_interval_is_read_as_a_prometheus_duration() {
        let rows: &[(&str, Option<Duration>)] = &[
            ("500ms", Some(Duration::from_millis(500))),
            ("15s", Some(Duration::from_secs(15))),
            ("1m", Some(Duration::from_secs(60))),
            ("2h", Some(Duration::from_secs(2 * 60 * 60))),
            ("1d", Some(Duration::from_secs(24 * 60 * 60))),
            ("1w", Some(Duration::from_secs(7 * 24 * 60 * 60))),
            ("1y", Some(Duration::from_secs(365 * 24 * 60 * 60))),
            ("1h30m", Some(Duration::from_secs(90 * 60))),
            ("1m30s500ms", Some(Duration::from_millis(90_500))),
            // No unit, an unknown unit and no number at all are no duration.
            ("30", None),
            ("30x", None),
            ("", None),
            ("m", None),
        ];
        for (text, expected) in rows {
            let read = prometheus_duration(text);
            assert_eq!(
                &read, expected,
                "case {text:?}: expected {expected:?}, got {read:?}"
            );
        }
    }
}
