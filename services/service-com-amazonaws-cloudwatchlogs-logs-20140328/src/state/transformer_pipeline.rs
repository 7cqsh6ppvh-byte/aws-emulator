// SPDX-License-Identifier: CC0-1.0

//! What a transformer's PIPELINE has to satisfy to be accepted, wherever one is configured.
//!
//! A `Processors` list is "an array of processors, where each processor applies one type of
//! transformation to the log events that are ingested", and the same array is accepted by
//! `PutTransformer`, which stores it on a log group, and by `TestTransformer`, which runs it
//! over the events a caller hands it. The rules a pipeline has to satisfy belong to the
//! pipeline rather than to either operation, so they are stated once here and both operations
//! judge a request by this one answer.
//!
//! None of them can be expressed as a modelled constraint — they are relations between the
//! elements of the list, and between a processor and the pattern library it names — so each is
//! refused with a sentence built from the request: the position and the processor kinds a bad
//! element named, the kind a rule was broken by, or the grok pattern a match pattern over-used.

use crate::ops::types::Processor;

/// The one thing wrong with `processors` as a transformer pipeline, as the refusal states it,
/// or `None` for a pipeline every rule holds for.
///
/// The rules, in the order a request is judged by them:
///
/// * every element names EXACTLY ONE processor — `Processor` is "the information about one
///   processor in a log transformer";
/// * a parser for an AWS-vended log format appears nowhere but first — "if you use this
///   processor, it must be the first processor in your transformer"
///   ([`super::LEADING_ONLY_PROCESSORS`]);
/// * a `grok` processor's match pattern names only patterns the grok library defines, each no
///   more often than it may ([`super::grok_patterns::check`]);
/// * the FIRST element is a parse-type processor — a transformer "must have at least one
///   parse-type processor", and a pipeline that begins with a mutation step structures nothing
///   for the rest of it to read ([`super::PARSE_TYPE_PROCESSORS`]).
pub fn problem(processors: &[Processor]) -> Option<String> {
    for (at, processor) in processors.iter().enumerate() {
        let named = super::processor_transformations(processor);
        if named.len() != 1 {
            let listed = if named.is_empty() {
                "none".to_string()
            } else {
                named.join(", ")
            };
            return Some(format!(
                "transformerConfig[{at}] must name exactly one processor, named {listed}"
            ));
        }
        let leading_only = named
            .first()
            .copied()
            .filter(|named| super::LEADING_ONLY_PROCESSORS.contains(named));
        if let Some(named) = leading_only.filter(|_| at > 0) {
            return Some(super::transformer_leading_only_message(named));
        }
        if let Some(grok) = processor.grok.as_ref() {
            if let Err(message) = super::grok_patterns::check(&grok.r#match) {
                return Some(message);
            }
        }
    }
    let leading = processors
        .first()
        .map(super::processor_transformations)
        .and_then(|named| named.first().copied())?;
    (!super::is_parse_type_processor(leading))
        .then(|| super::transformer_leading_parser_message(leading))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ops::types::{Grok, ParseJSON, ParseVPC, TrimString};

    /// A processor naming only `parseJSON`, the pipeline every case below begins with.
    fn parse_json() -> Processor {
        Processor {
            parse_json: Some(ParseJSON::default()),
            ..Processor::default()
        }
    }

    /// A `grok` processor matching `pattern`.
    fn grok(pattern: &str) -> Processor {
        Processor {
            grok: Some(Grok {
                source: None,
                r#match: pattern.to_string(),
            }),
            ..Processor::default()
        }
    }

    /// One row of the pipeline table: what it varies, the pipeline, and whether it is accepted.
    type PipelineCase = (&'static str, Vec<Processor>, bool);

    #[test]
    fn a_pipeline_is_judged_by_every_rule_it_has_to_satisfy() {
        let cases: Vec<PipelineCase> = vec![
            ("a parser alone", vec![parse_json()], true),
            (
                "a parser then a grok naming defined patterns",
                vec![parse_json(), grok("%{IP:client} %{WORD:verb}")],
                true,
            ),
            ("an element naming no processor", vec![Processor::default()], false),
            (
                "an element naming two processors",
                vec![Processor {
                    parse_json: Some(ParseJSON::default()),
                    trim_string: Some(TrimString::default()),
                    ..Processor::default()
                }],
                false,
            ),
            (
                "a vended parser at a later position",
                vec![
                    parse_json(),
                    Processor {
                        parse_vpc: Some(ParseVPC::default()),
                        ..Processor::default()
                    },
                ],
                false,
            ),
            (
                "a pipeline beginning with a mutation step",
                vec![Processor {
                    trim_string: Some(TrimString::default()),
                    ..Processor::default()
                }],
                false,
            ),
            (
                "a grok naming a pattern the library does not define",
                vec![grok("%{NOT_A_PATTERN:field}")],
                false,
            ),
        ];
        for (case, pipeline, accepted) in cases {
            let found = problem(&pipeline);
            assert_eq!(
                found.is_none(),
                accepted,
                "case {case}: expected accepted={accepted}, got {found:?}"
            );
        }
    }
}
