// SPDX-License-Identifier: CC0-1.0

//! A field-level encryption configuration's two mapping sections are read by member NAME, in
//! whatever order the request document states them — end to end over HTTP.
//!
//! RULE: restXml binds a structure's members by element name, so the order a request document
//! states `FieldLevelEncryptionConfig`'s members in is no part of the values it submits
//! (`smithy_query(query="shape",shape="FieldLevelEncryptionConfig")` declares
//! `CallerReference`, `Comment`, `QueryArgProfileConfig` and `ContentTypeProfileConfig`, none of
//! them order-sensitive): the stored configuration carries each section's own `@required`
//! forwarding flag and its own mappings, whichever section the document happens to state first.
//!
//! This is what separates a configuration READ from one whose sections were matched by
//! position: the rows below state the two sections in both orders and submit the two flags at
//! OPPOSITE settings, so a positional match would report each section carrying the other's
//! flag and fail here.
//!
//! The harness (the router, the request helper and the profile the mappings point at) is the
//! configuration suites', reused rather than copied.

use crate::distribution_lifecycle::{call, emulator, Answer, API_VERSION};
use crate::field_level_encryption_profile_lifecycle::store_profile;

/// The content type the mapping covers: the one body layout field-level encryption reads
/// fields out of.
const FORM_CONTENT_TYPE: &str = "application/x-www-form-urlencoded";

/// The `QueryArgProfileConfig` every row submits: the flag OFF beside one mapping.
fn query_arg_section(profile: &str) -> String {
    format!(
        "<QueryArgProfileConfig><ForwardWhenQueryArgProfileIsUnknown>false\
         </ForwardWhenQueryArgProfileIsUnknown><QueryArgProfiles><Quantity>1</Quantity>\
         <Items><QueryArgProfile><QueryArg>fle-profile</QueryArg><ProfileId>{profile}</ProfileId>\
         </QueryArgProfile></Items></QueryArgProfiles></QueryArgProfileConfig>"
    )
}

/// The `ContentTypeProfileConfig` every row submits: the flag ON — the OPPOSITE setting of the
/// section beside it — over one mapping naming the same profile.
fn content_type_section(profile: &str) -> String {
    format!(
        "<ContentTypeProfileConfig><ForwardWhenContentTypeIsUnknown>true\
         </ForwardWhenContentTypeIsUnknown><ContentTypeProfiles><Quantity>1</Quantity>\
         <Items><ContentTypeProfile><Format>URLEncoded</Format><ProfileId>{profile}</ProfileId>\
         <ContentType>{FORM_CONTENT_TYPE}</ContentType></ContentTypeProfile>\
         </Items></ContentTypeProfiles></ContentTypeProfileConfig>"
    )
}

/// The `FieldLevelEncryptionConfig` document one row submits, with its two sections in the
/// order `sections` states them.
fn document(reference: &str, sections: &str) -> String {
    format!(
        "<FieldLevelEncryptionConfig \
         xmlns=\"http://cloudfront.amazonaws.com/doc/{API_VERSION}/\">\
         <CallerReference>{reference}</CallerReference><Comment>section order</Comment>\
         {sections}</FieldLevelEncryptionConfig>"
    )
}

/// Assert that the configuration `answer` reports carries each section's own submitted flag.
fn assert_flags(answer: &Answer, case: &str) {
    assert_eq!(
        answer.status, 201,
        "case {case:?}: expected HTTP 201 from CreateFieldLevelEncryptionConfig, got {} with {}",
        answer.status, answer.raw
    );
    let config = answer
        .root()
        .descendant("FieldLevelEncryptionConfig")
        .unwrap_or_else(|| panic!("case {case:?}: expected a configuration in {}", answer.raw));
    for (member, expected) in [
        ("QueryArgProfileConfig/ForwardWhenQueryArgProfileIsUnknown", "false"),
        ("ContentTypeProfileConfig/ForwardWhenContentTypeIsUnknown", "true"),
    ] {
        let actual = config.text_at(member);
        assert_eq!(
            actual,
            Some(expected),
            "case {case:?}: expected {member} {expected}, got {actual:?} in {}",
            answer.raw
        );
    }
    // The mappings travel beside the flags, so a document whose sections were matched by
    // position would also report the wrong wrapper under each section.
    for (member, expected) in [
        ("QueryArgProfileConfig/QueryArgProfiles/Items/QueryArgProfile/QueryArg", "fle-profile"),
        (
            "ContentTypeProfileConfig/ContentTypeProfiles/Items/ContentTypeProfile/ContentType",
            FORM_CONTENT_TYPE,
        ),
    ] {
        let actual = config.text_at(member);
        assert_eq!(
            actual,
            Some(expected),
            "case {case:?}: expected {member} {expected:?}, got {actual:?} in {}",
            answer.raw
        );
    }
}

/// RULE: whichever order the two sections arrive in, each is stored with its own submitted
/// flag and its own mappings.
#[tokio::test]
async fn mapping_sections_are_read_by_name_whatever_order_the_document_states_them_in() {
    let router = emulator();
    let profile = store_profile(&router, "fle-section-order-profile").await;
    let query_arg = query_arg_section(&profile);
    let content_type = content_type_section(&profile);

    for (case, reference, sections) in [
        (
            "the sections in the model's declaration order",
            "fle-section-order-declared",
            format!("{query_arg}{content_type}"),
        ),
        (
            "the content type section stated BEFORE the query argument section",
            "fle-section-order-swapped",
            format!("{content_type}{query_arg}"),
        ),
    ] {
        let answer = call(
            &router,
            "POST",
            &format!("/{API_VERSION}/field-level-encryption"),
            Some(&document(reference, &sections)),
            None,
        )
        .await;
        assert_flags(&answer, case);
    }
}
