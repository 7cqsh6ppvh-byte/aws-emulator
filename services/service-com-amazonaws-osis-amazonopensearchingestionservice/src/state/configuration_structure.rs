// SPDX-License-Identifier: CC0-1.0

//! Whether a submitted `PipelineConfigurationBody` READS as a Data Prepper pipeline set at
//! all — the structural half of the crate's one judgement of a configuration document.
//!
//! `CreatePipeline$PipelineConfigurationBody` is "the pipeline configuration in YAML format",
//! and a pipeline set has one shape: a mapping whose members other than `version` each name a
//! sub-pipeline and carry that sub-pipeline's own mapping. A body that states something else
//! under a top-level key — a sequence, a scalar — is not a pipeline set, so the service's
//! reader cannot bind it to a sub-pipeline and reports the member it stopped at rather than
//! going on to ask what the document's plugins or roles are: a document that never read as a
//! pipeline set holds no sub-pipeline for those questions to be about.
//!
//! The reading is taken from the YAML reader's own EVENT STREAM ([`DocumentReading`]) rather
//! than from the document loaded whole, because that is how a reader that binds a document
//! behaves: it stops at the first member it cannot bind, in the first document of the stream,
//! and what follows that member — a second document, a repeated key further down, a reference
//! it would not have to resolve — never comes up. The stream also carries the POSITION of each
//! node, which is what lets the report say where in the submitted text the reader stopped.
//!
//! Beyond the shape of a member's value this module asks nothing: a member bound to an empty
//! value states no sub-pipeline but IS bindable, the `version` member is not a sub-pipeline,
//! and WHICH plugins and roles a bound sub-pipeline names is
//! [`super::configuration_plugins`]'s and [`super::configuration_roles`]'s question.

/// The type the service's reader binds a whole pipeline set to.
///
/// It is named in the message a reading failure is reported with, and in the reference chain
/// that says which of its members the reader was on, so it is stated once here.
const PIPELINES_DATA_FLOW_MODEL: &str =
    "org.opensearch.dataprepper.model.configuration.PipelinesDataFlowModel";

/// The type the service's reader binds ONE named sub-pipeline to.
const PIPELINE_MODEL: &str = "org.opensearch.dataprepper.model.configuration.PipelineModel";

/// The top-level key that names the configuration version rather than a sub-pipeline.
const VERSION_KEY: &str = "version";

/// How the service opens the report that the submitted body is not a pipeline set: the member
/// it is about, and that the fault is in the body's STRUCTURE rather than in what a
/// sub-pipeline declares.
const STRUCTURE_INVALID: &str = "pipelineConfigurationBody structure is invalid: ";

/// What the reader reports the submitted body was read FROM: the request carries the
/// configuration as a string, so there is no file name to report.
const SOURCE: &str = "(StringReader)";

/// What the report says of a text that holds no document at all, where the reader has neither
/// a node to bind nor a complaint of its own to pass on.
const NO_DOCUMENT: &str = "the body holds no configuration document";

/// A line and a column in the submitted text, both counted from one.
type Position = (usize, usize);

/// The structural validation messages a submitted `PipelineConfigurationBody` raises — empty
/// for a body that reads as a pipeline set.
///
/// At most ONE: the reading stops at the first member it cannot bind, so that member is what
/// is reported, in the order the document states its members. A caller that corrects it is
/// told about the next one by the next call, which is how a reader that binds a document once
/// answers.
pub fn structural_messages(configuration_body: &str) -> Vec<String> {
    unreadable_structure(configuration_body)
        .map(|message| vec![message])
        .unwrap_or_default()
}

/// Why `configuration_body` does not read as a pipeline set, or `None` where it does.
fn unreadable_structure(configuration_body: &str) -> Option<String> {
    let nesting_bound = super::pipeline_configuration::MAX_CONFIGURATION_NESTING;
    if ::service_common::yaml_nesting::nesting_depth_bound(configuration_body, nesting_bound)
        > nesting_bound
    {
        // EMULATOR RESOURCE GUARD, as every other reading of a caller's document takes it: a
        // body past the bound is not read at all, so nothing is established about it and
        // nothing is reported.
        return None;
    }
    let (reading, complaint) = DocumentReading::of(configuration_body);
    // The member the reader stopped at comes first, whatever the rest of the text does: a
    // reader that binds as it reads never gets to what follows.
    if let Some((name, stated, position)) = reading.unbindable_member() {
        return Some(unbindable_value(PIPELINE_MODEL, stated, position, Some(name)));
    }
    match reading.root {
        // The whole body states something that is not a mapping, so the reader stopped on the
        // pipeline set itself and reached no member of it.
        Some((stated, position)) if stated != Stated::Mapping => {
            Some(unbindable_value(PIPELINES_DATA_FLOW_MODEL, stated, position, None))
        }
        // A mapping whose members all bind: the body reads as a pipeline set, unless the
        // reader could not get through the text at all, in which case its own complaint is
        // what the report carries.
        Some(_) => complaint.map(|complaint| format!("{STRUCTURE_INVALID}{complaint}")),
        None => Some(format!(
            "{STRUCTURE_INVALID}{}",
            complaint.unwrap_or_else(|| NO_DOCUMENT.to_string())
        )),
    }
}

/// How the service states that the reader could not bind what the document states at one node
/// to `type_name`: the type it was binding, the kind of value it found and the reader token
/// that value opens with, the position of that node in the submitted text, and — for a node
/// reached through a top-level member — the chain of the reading that got there.
fn unbindable_value(
    type_name: &str,
    stated: Stated,
    position: Position,
    member: Option<&str>,
) -> String {
    let (kind, token) = stated.named();
    let (line, column) = position;
    let chain = member.map_or_else(String::new, |member| {
        format!(" (through reference chain: {PIPELINES_DATA_FLOW_MODEL}[\"{member}\"])")
    });
    format!(
        "{STRUCTURE_INVALID}Cannot deserialize value of type `{type_name}` from {kind} value \
         (token `JsonToken.{token}`)\n at [Source: {SOURCE}; line: {line}, column: {column}]\
         {chain}"
    )
}

/// What one node of the document states, as far as binding it to a sub-pipeline is concerned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stated {
    /// A mapping, which is what a sub-pipeline and a pipeline set are both stated as.
    Mapping,
    /// A sequence.
    Sequence,
    /// An empty value.
    Null,
    /// The boolean true, and the boolean false.
    True,
    False,
    /// A whole number, and a fractional one.
    Integer,
    Float,
    /// Text.
    Text,
    /// A reference to an anchored node elsewhere in the document. What it states is the node
    /// it names, which this reading does not follow, so nothing is established about it.
    Reference,
}

impl Stated {
    /// Whether what this node states can be bound to a sub-pipeline.
    ///
    /// A sub-pipeline is a mapping, so a mapping binds. An EMPTY value binds too — it states
    /// no sub-pipeline, which is a question about what the sub-pipeline declares rather than
    /// about whether the document could be read. A reference binds because this reading
    /// establishes nothing about the node it names. Everything else is a value the reader has
    /// nothing to bind to a sub-pipeline.
    fn binds(self) -> bool {
        matches!(self, Self::Mapping | Self::Null | Self::Reference)
    }

    /// The kind of value this node states and the reader token it opens with, as a reading
    /// failure names both.
    fn named(self) -> (&'static str, &'static str) {
        match self {
            Self::Mapping | Self::Reference => ("Object", "START_OBJECT"),
            Self::Sequence => ("Array", "START_ARRAY"),
            Self::Null => ("Null", "VALUE_NULL"),
            Self::True => ("Boolean", "VALUE_TRUE"),
            Self::False => ("Boolean", "VALUE_FALSE"),
            Self::Integer => ("Integer", "VALUE_NUMBER_INT"),
            Self::Float => ("Floating-point", "VALUE_NUMBER_FLOAT"),
            Self::Text => ("String", "VALUE_STRING"),
        }
    }
}

/// What a PLAIN scalar whose text is `text` states.
///
/// An unquoted scalar is resolved by its text, and the resolution is the YAML reader's own
/// (`yaml_rust2`'s plain-scalar reading, which is also what the crate's one loading of a
/// document [`super::document_as_json`] resolves a scalar with), so the two readings of one
/// document cannot disagree about what a value is. A scalar the document QUOTED is text
/// whatever it spells, which is why the style decides whether this is asked at all.
fn plain_scalar(text: &str) -> Stated {
    match ::yaml_rust2::Yaml::from_str(text) {
        ::yaml_rust2::Yaml::Null => Stated::Null,
        ::yaml_rust2::Yaml::Boolean(true) => Stated::True,
        ::yaml_rust2::Yaml::Boolean(false) => Stated::False,
        ::yaml_rust2::Yaml::Integer(_) => Stated::Integer,
        ::yaml_rust2::Yaml::Real(_) => Stated::Float,
        _ => Stated::Text,
    }
}

/// The FIRST document of the submitted text as the reader streams it: what its root node
/// states and where it begins, and the first top-level member of it the reader cannot bind.
///
/// A reader that binds a document binds it as it reads, so this is what it had in hand at each
/// node — including the position, which is what lets a report name where in the submitted text
/// the reading stopped. Everything after that first document is left alone: a text stating a
/// second document states a pipeline set in its first one, and nothing past the member the
/// reader stopped at is kept, so what one body costs to read does not grow with how many
/// members it states.
#[derive(Debug, Default)]
struct DocumentReading {
    /// What the first document's root node states, and where it begins.
    root: Option<(Stated, Position)>,
    /// The FIRST top-level member of a root mapping whose value cannot be bound to a
    /// sub-pipeline: the name the document spells, what it states and where that value begins.
    unbindable: Option<(String, Stated, Position)>,
    /// How many collections are open at this event.
    depth: usize,
    /// Whether the first document has been read to its end, after which nothing is noted.
    done: bool,
    /// Whether the next node inside the root mapping is a key.
    expect_key: bool,
    /// The key the next value inside the root mapping belongs to.
    pending_key: String,
}

impl DocumentReading {
    /// Read `text`, answering what was read and the reader's own complaint where it could not
    /// get through the text.
    fn of(text: &str) -> (Self, Option<String>) {
        let mut reading = Self::default();
        // Several documents are not an error here: the reading is of the FIRST one, and this
        // keeps the reader going rather than refusing the stream for what follows it.
        let complaint = ::yaml_rust2::parser::Parser::new_from_str(text)
            .load(&mut reading, true)
            .err()
            .map(|failure| failure.to_string());
        (reading, complaint)
    }

    /// The first top-level member whose value the reader cannot bind to a sub-pipeline, or
    /// `None` where every one of them binds.
    fn unbindable_member(&self) -> Option<(&str, Stated, Position)> {
        self.unbindable
            .as_ref()
            .map(|(name, stated, position)| (name.as_str(), *stated, *position))
    }

    /// Note one node the reader reached: what it states, and where it begins.
    fn node(&mut self, stated: Stated, position: Position) {
        if self.done {
            return;
        }
        match self.depth {
            0 => {
                self.root = Some((stated, position));
                self.expect_key = stated == Stated::Mapping;
                // A document whose root is a scalar is read to its end at that one node.
                self.done = !matches!(stated, Stated::Mapping | Stated::Sequence);
            }
            // The members are the root MAPPING's, and they arrive key, value, key, value,
            // which is how a value's own position is told from its key's. A root sequence has
            // no members, so its entries are not noted.
            1 if matches!(self.root, Some((Stated::Mapping, _))) => {
                if self.expect_key {
                    self.expect_key = false;
                } else {
                    let name = ::std::mem::take(&mut self.pending_key);
                    // Only the member the reader STOPS at is kept, and `version` names the
                    // configuration version rather than a sub-pipeline, so what it states is
                    // never bound to one.
                    if self.unbindable.is_none() && name != VERSION_KEY && !stated.binds() {
                        self.unbindable = Some((name, stated, position));
                    }
                    self.expect_key = true;
                }
            }
            _ => {}
        }
    }

    /// Note the TEXT of a node that is about to be read as a key of the root mapping, so the
    /// value that follows it is noted under the name the document spells.
    fn note_key_text(&mut self, text: &str) {
        if !self.done && self.depth == 1 && self.expect_key {
            self.pending_key = text.to_string();
        }
    }
}

impl ::yaml_rust2::parser::MarkedEventReceiver for DocumentReading {
    fn on_event(
        &mut self,
        event: ::yaml_rust2::parser::Event,
        mark: ::yaml_rust2::scanner::Marker,
    ) {
        use ::yaml_rust2::parser::Event;
        use ::yaml_rust2::scanner::TScalarStyle;
        // The reader counts a column from zero and a line from one; a reported position counts
        // both from one.
        let position = (mark.line(), mark.col() + 1);
        match event {
            Event::MappingStart(..) => {
                self.node(Stated::Mapping, position);
                self.depth += 1;
            }
            Event::SequenceStart(..) => {
                self.node(Stated::Sequence, position);
                self.depth += 1;
            }
            Event::MappingEnd | Event::SequenceEnd => {
                self.depth = self.depth.saturating_sub(1);
                if self.depth == 0 {
                    self.done = true;
                }
            }
            Event::Scalar(ref text, style, _, ref tag) => {
                self.note_key_text(text);
                // A scalar the document quoted, or one carrying a tag of its own, is not
                // resolved by its text.
                let stated = if matches!(style, TScalarStyle::Plain) && tag.is_none() {
                    plain_scalar(text)
                } else {
                    Stated::Text
                };
                self.node(stated, position);
            }
            Event::Alias(_) => self.node(Stated::Reference, position),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: a body reads as a pipeline set exactly where it states a mapping whose members
    /// other than `version` each state a mapping, and a body that does not is reported with one
    /// message naming the type the reader was binding, the kind of value it found, where that
    /// node begins and the member it was reached through.
    ///
    /// The rows differ along what the rule generalises over: the KIND of value a top-level
    /// member states, the kind the whole document states, the surface syntax the document is
    /// written in (flow and block), which of several members is the offending one, where in the
    /// text the offending node sits, and the bodies that do read as a pipeline set.
    #[test]
    fn a_body_is_reported_where_it_does_not_read_as_a_pipeline_set() {
        struct Row {
            case: &'static str,
            body: &'static str,
            reported: Option<String>,
        }
        let rows = vec![
            Row {
                case: "a well-formed pipeline set",
                body: "version: \"2\"\nlog-pipeline:\n  source:\n    http:\n      path: \
                       \"/ingest\"\n  sink:\n    - s3:\n        bucket: \"records\"\n",
                reported: None,
            },
            Row {
                case: "the same set written in flow syntax",
                body: "{\"version\": \"2\", \"p\": {\"source\": {\"http\": {}}}}",
                reported: None,
            },
            Row {
                case: "a member stating no sub-pipeline at all, which still binds",
                body: "version: \"2\"\nlog-pipeline:\n",
                reported: None,
            },
            Row {
                // The recorded case: a top-level member whose value is a sequence. The node
                // begins at the `[` on the first line, which is column 17 of this text.
                case: "a top-level member whose value is a sequence",
                body: "not-a-pipeline: [\"one\", \"two\"]\n",
                reported: Some(unbindable_value(
                    PIPELINE_MODEL,
                    Stated::Sequence,
                    (1, 17),
                    Some("not-a-pipeline"),
                )),
            },
            Row {
                // The same shape with a nested mapping that repeats a key: a reader that binds
                // as it streams stops on the member, and never has to say anything about what
                // the sequence holds.
                case: "a sequence holding a mapping that repeats a key",
                body: "not-a-pipeline: [{\"a\": 1, \"a\": 2}]\n",
                reported: Some(unbindable_value(
                    PIPELINE_MODEL,
                    Stated::Sequence,
                    (1, 17),
                    Some("not-a-pipeline"),
                )),
            },
            Row {
                // Likewise a text that goes on to state a SECOND document: the reading is of
                // the first one.
                case: "a second document after the one that does not read as a pipeline set",
                body: "not-a-pipeline: [\"one\"]\n---\np:\n  source:\n    http:\n",
                reported: Some(unbindable_value(
                    PIPELINE_MODEL,
                    Stated::Sequence,
                    (1, 17),
                    Some("not-a-pipeline"),
                )),
            },
            Row {
                case: "a first document that DOES read as a pipeline set, followed by another",
                body: "p:\n  source:\n    http:\n---\nnot-a-pipeline: [\"one\"]\n",
                reported: None,
            },
            Row {
                case: "the same sequence written in block syntax on the following lines",
                body: "version: \"2\"\nnot-a-pipeline:\n  - one\n  - two\n",
                reported: Some(unbindable_value(
                    PIPELINE_MODEL,
                    Stated::Sequence,
                    (3, 3),
                    Some("not-a-pipeline"),
                )),
            },
            Row {
                case: "a top-level member whose value is a string",
                body: "version: \"2\"\nmine: \"a pipeline, honestly\"\n",
                reported: Some(unbindable_value(
                    PIPELINE_MODEL,
                    Stated::Text,
                    (2, 7),
                    Some("mine"),
                )),
            },
            Row {
                case: "a top-level member whose value is an unquoted word",
                body: "mine: honestly\n",
                reported: Some(unbindable_value(
                    PIPELINE_MODEL,
                    Stated::Text,
                    (1, 7),
                    Some("mine"),
                )),
            },
            Row {
                case: "a top-level member whose value is a whole number",
                body: "mine: 7\n",
                reported: Some(unbindable_value(
                    PIPELINE_MODEL,
                    Stated::Integer,
                    (1, 7),
                    Some("mine"),
                )),
            },
            Row {
                case: "a top-level member whose value is a fractional number",
                body: "mine: 7.5\n",
                reported: Some(unbindable_value(
                    PIPELINE_MODEL,
                    Stated::Float,
                    (1, 7),
                    Some("mine"),
                )),
            },
            Row {
                case: "a top-level member whose value is true",
                body: "mine: true\n",
                reported: Some(unbindable_value(
                    PIPELINE_MODEL,
                    Stated::True,
                    (1, 7),
                    Some("mine"),
                )),
            },
            Row {
                case: "a top-level member whose value is false",
                body: "mine: false\n",
                reported: Some(unbindable_value(
                    PIPELINE_MODEL,
                    Stated::False,
                    (1, 7),
                    Some("mine"),
                )),
            },
            Row {
                case: "the FIRST offending member of several is the one reported",
                body: "version: \"2\"\nfirst:\n  source:\n    http:\n  sink:\n    - s3:\n        \
                       bucket: \"records\"\nsecond: [1]\nthird: [2]\n",
                reported: Some(unbindable_value(
                    PIPELINE_MODEL,
                    Stated::Sequence,
                    (8, 9),
                    Some("second"),
                )),
            },
            Row {
                case: "a whole document that is a sequence rather than a mapping",
                body: "- one\n- two\n",
                reported: Some(unbindable_value(
                    PIPELINES_DATA_FLOW_MODEL,
                    Stated::Sequence,
                    (1, 1),
                    None,
                )),
            },
            Row {
                case: "a whole document that is a scalar",
                body: "just-a-string\n",
                reported: Some(unbindable_value(
                    PIPELINES_DATA_FLOW_MODEL,
                    Stated::Text,
                    (1, 1),
                    None,
                )),
            },
            Row {
                // `version` names the configuration version rather than a sub-pipeline, so
                // what it states is not bound to one and raises nothing here.
                case: "a version member stating a scalar, beside a bindable sub-pipeline",
                body: "version: \"2\"\np:\n  source:\n    http:\n",
                reported: None,
            },
        ];
        for Row {
            case,
            body,
            reported,
        } in rows
        {
            let read = structural_messages(body);
            let expected: Vec<String> = reported.into_iter().collect();
            assert_eq!(
                read, expected,
                "case {case:?}: expected {expected:?}, got {read:?}"
            );
        }
    }

    /// RULE: a text the reader cannot get through states no pipeline set either, so it is
    /// reported under the same envelope, carrying the reader's own account of what it could
    /// not read.
    #[test]
    fn a_text_the_reader_cannot_get_through_is_reported_too() {
        for (case, body) in [
            ("an unterminated flow sequence", "not: [a, pipeline\n"),
            ("text that is not YAML at all", "{{{\n"),
            ("a text holding no document at all", "# only a comment\n"),
            ("an empty body", " "),
        ] {
            let read = structural_messages(body);
            assert_eq!(
                read.len(),
                1,
                "case {case:?}: expected one structural message, got {read:?}"
            );
            assert!(
                read[0].starts_with(STRUCTURE_INVALID),
                "case {case:?}: the report opens with the member it is about, got {:?}",
                read[0]
            );
        }
    }

    /// RULE: a body past the nesting bound is not read at all, so nothing is established about
    /// its structure and nothing is reported.
    #[test]
    fn a_body_past_the_nesting_bound_is_not_read() {
        let bound = super::super::pipeline_configuration::MAX_CONFIGURATION_NESTING;
        let body = format!("deep: {}{}\n", "[".repeat(bound + 2), "]".repeat(bound + 2));
        let read = structural_messages(&body);
        assert!(
            read.is_empty(),
            "case \"a body nesting past the bound\": expected nothing, got {read:?}"
        );
    }

    /// RULE (the wording): the report names the type the reader was binding, the kind of value
    /// it found with the token that value opens with, the source and position of that node, and
    /// the chain the member was reached through.
    #[test]
    fn the_report_states_the_reading_that_failed() {
        let reported = structural_messages("not-a-pipeline: [\"one\", \"two\"]\n");
        assert_eq!(
            reported,
            vec![
                "pipelineConfigurationBody structure is invalid: Cannot deserialize value of \
                 type `org.opensearch.dataprepper.model.configuration.PipelineModel` from Array \
                 value (token `JsonToken.START_ARRAY`)\n at [Source: (StringReader); line: 1, \
                 column: 17] (through reference chain: \
                 org.opensearch.dataprepper.model.configuration.PipelinesDataFlowModel\
                 [\"not-a-pipeline\"])"
                    .to_string()
            ],
            "case \"a top-level member whose value is a sequence\": got {reported:?}"
        );
    }
}
