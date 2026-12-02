// SPDX-License-Identifier: CC0-1.0

//! How a field of an integration's request NAMES a member of the invoked operation: the
//! spellings each integration family writes a member in, and the reading of one field
//! against the members an operation admits.
//!
//! One concern, kept apart from the tables stating WHICH members each operation admits
//! ([`super::admitted_parameters`]) so that the facts read off the invoked models are
//! read apart from the rule applied to them. The names stay reachable unqualified from
//! [`super`] and from the rest of this module's tree, as every other part of it is.
//!
//! A `Task` state's integration parameters are written in the integration's OWN
//! convention — PascalCase, whatever the invoked API spells its members in
//! ([`super::MemberCase`]) — while the AWS SDK family's parameters are an SDK request a
//! client wrote, which an SDK renders in its own spelling. So which spellings of a member
//! a request may use is a fact of the FAMILY that named the call rather than of the
//! operation it calls, and that is what [`Spelling`] states. Both halves of the
//! member rule read it from here — which members an operation ADMITS
//! ([`AdmittedParameters::spellings`]) and which ones its call cannot be made without
//! ([`RequiredParameters::carried`]) — so a field cannot be admitted under one spelling
//! and owed under another.

use super::*;

/// Which SPELLINGS of a member the integration FAMILY that named a call writes it in, and
/// so which of them a field of that call's request may use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Spelling {
    /// The OPTIMIZED family (`<namespace>:<action>`): the member as the invoked model
    /// spells it, and the integration's own PascalCase rendering of it. A member of a
    /// model that already spells it that way therefore has ONE admitted spelling, and the
    /// same name in the other case names no member of the request.
    Integration,
    /// The AWS SDK family (`aws-sdk:<service>:<action>`): those two, and the SDK's own
    /// lowerCamel rendering beside them, because such a request is an SDK request a
    /// client wrote.
    AwsSdk,
}

impl AdmittedParameters {
    /// Whether `field` names one of the members this operation admits, under a spelling
    /// the family that named the call writes a member in ([`Spelling`]).
    ///
    /// A member written for EVALUATION carries the `.$` suffix the JSONPath half of the
    /// language marks such a field with, so the suffix is dropped before the name is
    /// judged: what the field builds is still that member of the request.
    #[must_use]
    pub fn admits(&self, field: &str, spelling: Spelling) -> bool {
        let written = field.strip_suffix(".$").unwrap_or(field);
        self.spellings(spelling)
            .iter()
            .any(|member| member == written)
    }

    /// Every spelling of every member this operation admits for `spelling`, in the order
    /// the invoked model declares those members — which is also the set and the order a
    /// misspelling is suggested out of.
    #[must_use]
    pub fn spellings(&self, spelling: Spelling) -> Vec<String> {
        let mut spelled: Vec<String> = Vec::new();
        for member in self.members {
            for written in member_spellings(member, spelling) {
                if !spelled.contains(&written) {
                    spelled.push(written);
                }
            }
        }
        spelled
    }
}

/// Every spelling of `member` the integration FAMILY that named a call writes it in, and
/// so every field name a request of that family may carry that member under — the one
/// reading of a spelling this module has, read for the members an operation ADMITS
/// ([`AdmittedParameters::spellings`]) and for the members its call cannot be made
/// without ([`RequiredParameters::carried`]) alike, so neither half of the rule can judge
/// a field by a spelling the other half does not.
///
/// A spelling two conventions agree on — a model that already spells the member the way
/// the integration renders it — is listed once, and the order is the model's own spelling
/// first.
#[must_use]
pub fn member_spellings(member: &str, spelling: Spelling) -> Vec<String> {
    let mut written = vec![member.to_string(), MemberCase::Pascal.spell(member)];
    if spelling == Spelling::AwsSdk {
        written.push(MemberCase::LowerCamel.spell(member));
    }
    let mut spelled: Vec<String> = Vec::new();
    for written in written {
        if !spelled.contains(&written) {
            spelled.push(written);
        }
    }
    spelled
}

/// The spellings a `Resource` of `family` writes its request's members in.
#[must_use]
pub fn spelling_of(family: Family) -> Spelling {
    match family {
        Family::AwsSdk => Spelling::AwsSdk,
        Family::Optimized => Spelling::Integration,
    }
}
