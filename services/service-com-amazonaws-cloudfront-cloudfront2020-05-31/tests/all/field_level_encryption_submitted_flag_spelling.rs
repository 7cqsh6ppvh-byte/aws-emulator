// SPDX-License-Identifier: CC0-1.0

//! The `QueryArgProfileConfig` a client submits is the one the configuration is stored and
//! reported with, whatever SPELLING of the document the client sends it in.
//!
//! RULE: `QueryArgProfileConfig$ForwardWhenQueryArgProfileIsUnknown` is "Flag to set if you
//! want a request to be forwarded to the origin even if the profile specified by the
//! field-level encryption query argument, fle-profile, is unknown"
//! (`smithy_query(query="shape",shape="QueryArgProfileConfig")`), a `@required` boolean read off
//! the section the request states: the submitted boolean is answered verbatim by the call that
//! submitted it, whatever spelling the document used, and the RECORD behind it is held
//! forwarding what that section cannot resolve — so a section whose `QueryArgProfiles` wrapper
//! maps a query argument to a profile reads back forwarding. A
//! configuration that states no section at all
//! carries the mapping the service supplies, which maps nothing and so forwards every request
//! whose named profile it cannot resolve — the sibling mapping the service supplies is not
//! empty (it covers the one content type field-level encryption reads fields out of), so
//! `ContentTypeProfileConfig$ForwardWhenContentTypeIsUnknown` is `false` on it.
//!
//! WHAT the rows span is the SPELLING of the request document, which is no part of the value:
//! the payload element with and without this API's XML namespace, with and without an XML
//! prolog in front of it, with the optional `Comment` left out and stated, and with the
//! section's own `QueryArgProfiles` wrapper stated and left out — each under BOTH settings of
//! the flag, and once with no section at all. A deserializer that loses a section for one of
//! those spellings answers the supplied mapping instead of the submitted one, which is exactly
//! what this suite catches: the mapping it reports is asserted beside the flag, so a lost
//! section shows up in both.
//!
//! Every assertion goes through the router, so each case exercises routing, restXml
//! deserialization, the handler, the persisted state and serialization — the same path a
//! client takes.
//!
//! The harness (the router, the request helpers and the profile every mapping points at) is
//! the configuration suites'.

use smithy_server_runtime::MultiServiceRouter;

use crate::distribution_lifecycle::{emulator, Answer, Node};
use crate::field_level_encryption_config_lifecycle::{create_config, get_config_document};
use crate::field_level_encryption_profile_lifecycle::store_profile;

/// This API's version segment, which is also the XML namespace its documents carry.
const API_VERSION: &str = "2020-05-31";

/// The XML prolog an SDK may write in front of the payload element.
const PROLOG: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>";

/// How one row spells the `FieldLevelEncryptionConfig` payload element.
#[derive(Clone, Copy, Debug)]
struct Spelling {
    /// Whether the payload element carries this API's `xmlns`.
    namespaced: bool,
    /// Whether an XML prolog precedes the payload element.
    prolog: bool,
    /// Whether the optional `Comment` member is stated.
    comment: bool,
    /// Whether the section's optional `QueryArgProfiles` wrapper is stated.
    wrapper: bool,
    /// Whether the section states its wrapper BEFORE its forwarding flag, which is the
    /// other order the two members of one section can arrive in.
    wrapper_first: bool,
    /// Whether the document is written with newlines and indentation between its elements.
    indented: bool,
}

impl Spelling {
    /// The line break this spelling writes between top-level pieces of the document, or
    /// nothing for a document written on one line.
    fn break_or_nothing(&self) -> &'static str {
        if self.indented {
            "\n"
        } else {
            ""
        }
    }
}

/// The spelling every row starts from: one line, namespaced, no prolog, no comment, the
/// wrapper stated after the flag.
const PLAIN: Spelling = Spelling {
    namespaced: true,
    prolog: false,
    comment: false,
    wrapper: true,
    wrapper_first: false,
    indented: false,
};

/// One row: how the document is spelled, and the flag it submits — `None` for a document that
/// states no `QueryArgProfileConfig` at all, which the service supplies the mapping for.
struct Row {
    case: &'static str,
    spelling: Spelling,
    submitted: Option<bool>,
    /// The flag the CREATE has to answer: the submitted one, or the supplied section's for a
    /// document that states no section. Spelled out row by row rather than derived from
    /// `submitted`, so a changed rule fails this suite.
    expected: bool,
    /// The flag the configuration READER has to answer: the one the record is held with — set
    /// wherever the stated section maps a query argument to a profile. Spelled out row by row
    /// too.
    read_back: bool,
}

const ROWS: &[Row] = &[
    Row {
        case: "the namespaced payload element, the flag OFF, the wrapper stated",
        spelling: PLAIN,
        submitted: Some(false),
        expected: false,
        read_back: true,
    },
    Row {
        case: "the same document under an XML prolog, the flag OFF",
        spelling: Spelling {
            prolog: true,
            ..PLAIN
        },
        submitted: Some(false),
        expected: false,
        read_back: true,
    },
    Row {
        case: "an XML prolog and a comment, the flag ON",
        spelling: Spelling {
            prolog: true,
            comment: true,
            ..PLAIN
        },
        submitted: Some(true),
        expected: true,
        read_back: true,
    },
    Row {
        case: "the payload element with NO namespace, the flag OFF",
        spelling: Spelling {
            namespaced: false,
            comment: true,
            ..PLAIN
        },
        submitted: Some(false),
        expected: false,
        read_back: true,
    },
    Row {
        case: "the section stating its wrapper BEFORE its flag, the flag OFF",
        spelling: Spelling {
            wrapper_first: true,
            ..PLAIN
        },
        submitted: Some(false),
        expected: false,
        read_back: true,
    },
    Row {
        case: "the whole document written with newlines and indentation, the flag OFF",
        spelling: Spelling {
            prolog: true,
            indented: true,
            comment: true,
            ..PLAIN
        },
        submitted: Some(false),
        expected: false,
        read_back: true,
    },
    Row {
        case: "indented, with the wrapper before the flag, the flag ON",
        spelling: Spelling {
            indented: true,
            wrapper_first: true,
            ..PLAIN
        },
        submitted: Some(true),
        expected: true,
        read_back: true,
    },
    Row {
        case: "no QueryArgProfiles wrapper at all, the flag OFF",
        spelling: Spelling {
            prolog: true,
            wrapper: false,
            ..PLAIN
        },
        submitted: Some(false),
        expected: false,
        read_back: false,
    },
    Row {
        case: "no QueryArgProfiles wrapper at all, the flag ON",
        spelling: Spelling {
            namespaced: false,
            wrapper: false,
            ..PLAIN
        },
        submitted: Some(true),
        expected: true,
        read_back: true,
    },
    Row {
        case: "no query argument section at all: the supplied mapping, which forwards what it \
               cannot resolve",
        spelling: Spelling {
            prolog: true,
            comment: true,
            ..PLAIN
        },
        submitted: None,
        expected: true,
        read_back: true,
    },
];

/// The `FieldLevelEncryptionConfig` document one row submits.
///
/// Every row names its profile in the CONTENT TYPE section as well, since a configuration
/// naming none in either section is refused (`QueryArgProfileEmpty`) and a row that states no
/// query argument wrapper names none there.
fn document(row: &Row, reference: &str, profile: &str) -> String {
    let mut out = String::new();
    if row.spelling.prolog {
        out.push_str(PROLOG);
        out.push_str(row.spelling.break_or_nothing());
    }
    if row.spelling.namespaced {
        out.push_str(&format!(
            "<FieldLevelEncryptionConfig \
             xmlns=\"http://cloudfront.amazonaws.com/doc/{API_VERSION}/\">"
        ));
    } else {
        out.push_str("<FieldLevelEncryptionConfig>");
    }
    let indent = |out: &mut String, depth: usize| {
        if row.spelling.indented {
            out.push('\n');
            for _ in 0..depth {
                out.push_str("  ");
            }
        }
    };
    indent(&mut out, 1);
    out.push_str(&format!("<CallerReference>{reference}</CallerReference>"));
    if row.spelling.comment {
        indent(&mut out, 1);
        out.push_str("<Comment>submitted spelling</Comment>");
    }
    if let Some(flag) = row.submitted {
        indent(&mut out, 1);
        out.push_str("<QueryArgProfileConfig>");
        let wrapper = |out: &mut String| {
            if !row.spelling.wrapper {
                return;
            }
            indent(out, 2);
            out.push_str(&format!(
                "<QueryArgProfiles><Quantity>1</Quantity><Items><QueryArgProfile>\
                 <QueryArg>fle-profile</QueryArg><ProfileId>{profile}</ProfileId>\
                 </QueryArgProfile></Items></QueryArgProfiles>"
            ));
        };
        let stated_flag = |out: &mut String| {
            indent(out, 2);
            out.push_str(&format!(
                "<ForwardWhenQueryArgProfileIsUnknown>{flag}\
                 </ForwardWhenQueryArgProfileIsUnknown>"
            ));
        };
        if row.spelling.wrapper_first {
            wrapper(&mut out);
            stated_flag(&mut out);
        } else {
            stated_flag(&mut out);
            wrapper(&mut out);
        }
        indent(&mut out, 1);
        out.push_str("</QueryArgProfileConfig>");
    }
    // The content type section, which is what names the profile for every row.
    indent(&mut out, 1);
    out.push_str(&format!(
        "<ContentTypeProfileConfig><ForwardWhenContentTypeIsUnknown>false\
         </ForwardWhenContentTypeIsUnknown><ContentTypeProfiles><Quantity>1</Quantity>\
         <Items><ContentTypeProfile><Format>URLEncoded</Format>\
         <ProfileId>{profile}</ProfileId>\
         <ContentType>application/x-www-form-urlencoded</ContentType>\
         </ContentTypeProfile></Items></ContentTypeProfiles>\
         </ContentTypeProfileConfig>"
    ));
    if row.spelling.indented {
        out.push('\n');
    }
    out.push_str("</FieldLevelEncryptionConfig>");
    out
}

/// The `ForwardWhenQueryArgProfileIsUnknown` one answer reports, under the element the answer
/// carries its configuration in.
fn reported(answer: &Answer, under: &str) -> Option<String> {
    answer
        .root()
        .at(under)
        .and_then(|node| node.text_at("QueryArgProfileConfig/ForwardWhenQueryArgProfileIsUnknown"))
        .map(str::to_string)
}

/// How many query arguments the stored configuration has to report as mapped for `row`: the one
/// mapping a row that states the wrapper carries, and none for a row that states the section
/// without its wrapper or states no section at all.
///
/// Asserted beside the flag, because the flag alone does not separate a section this service
/// read from one it LOST: a lost section is supplied as a mapping that maps nothing, whose own
/// flag forwards what it cannot resolve.
fn mapped_query_args(row: &Row) -> usize {
    usize::from(row.submitted.is_some() && row.spelling.wrapper)
}

/// The number of query arguments the `QueryArgProfiles` wrapper under `node` reports as mapped.
fn reported_mappings(node: &Node) -> usize {
    node.at("QueryArgProfileConfig/QueryArgProfiles/Items")
        .map(|items| items.children_named("QueryArgProfile").len())
        .unwrap_or_default()
}

/// RULE: the flag the create answers is the one the request submitted — whatever spelling the
/// request used — beside the mapping that request submitted, and the flag the configuration
/// reader answers is the one the record is held with.
#[tokio::test]
async fn the_submitted_query_arg_forwarding_flag_survives_every_spelling() {
    let router: MultiServiceRouter = emulator();
    let profile = store_profile(&router, "fle-spelling-profile").await;

    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;
        let reference = format!("fle-spelling-{index}");
        let created = create_config(&router, &document(row, &reference, &profile)).await;
        assert_eq!(
            created.status, 201,
            "case {case:?}: expected HTTP 201 from CreateFieldLevelEncryptionConfig, got {} \
             with {}",
            created.status, created.raw
        );
        let expected = row.expected.to_string();
        let on_create = reported(&created, "FieldLevelEncryptionConfig");
        assert_eq!(
            on_create.as_deref(),
            Some(expected.as_str()),
            "case {case:?}: the create must report ForwardWhenQueryArgProfileIsUnknown \
             {expected}, got {on_create:?} in {}",
            created.raw
        );
        let wanted = mapped_query_args(row);
        let listed = created
            .root()
            .at("FieldLevelEncryptionConfig")
            .map(reported_mappings)
            .unwrap_or_default();
        assert_eq!(
            listed, wanted,
            "case {case:?}: the create must report {wanted} mapped query arguments, got \
             {listed} in {}",
            created.raw
        );

        // ROUND TRIP: the value is read back off the stored record, which is held forwarding
        // what the section it states cannot resolve.
        let id = created
            .root()
            .text_at("Id")
            .unwrap_or_default()
            .to_string();
        let read = get_config_document(&router, &id).await;
        assert_eq!(
            read.status, 200,
            "case {case:?}: expected HTTP 200 from GetFieldLevelEncryptionConfig, got {} with {}",
            read.status, read.raw
        );
        let held = row.read_back.to_string();
        let on_read = read
            .root()
            .text_at("QueryArgProfileConfig/ForwardWhenQueryArgProfileIsUnknown")
            .map(str::to_string);
        assert_eq!(
            on_read.as_deref(),
            Some(held.as_str()),
            "case {case:?}: the reader must report ForwardWhenQueryArgProfileIsUnknown \
             {held}, got {on_read:?} in {}",
            read.raw
        );
        let listed = reported_mappings(read.root());
        assert_eq!(
            listed, wanted,
            "case {case:?}: the reader must report {wanted} mapped query arguments, got \
             {listed} in {}",
            read.raw
        );
    }
}
