// SPDX-License-Identifier: CC0-1.0

//! What an identifier bound to the request PATH has to be before the operation it addresses
//! can resolve it at all.
//!
//! An identifier CloudFront issues names the kind of resource it was issued for, so an
//! operation addressed by one can report a value it cannot resolve either as the resource that
//! is ABSENT or as an identifier it cannot READ ([`super::id_format_invalid_message`]) — the
//! same not-found code and status under two different sentences. HOW MUCH of the submitted
//! value a route reads before it goes near the store is that resource kind's own recorded
//! contract, and the members that carry one are plain `string` `@httpLabel`s in the model (no
//! `@pattern`, no `@length`), so no route may invent a format constraint of its own:
//!
//! * the DISTRIBUTION reads the ALPHABET and nothing more
//!   ([`super::unresolved_distribution_id`]). Every operation addressed by a distribution
//!   identifier — the distribution's own reads and mutations, the invalidations held under one,
//!   the monitoring subscription — carries a value written in the alphabet an entity
//!   identifier is written in ([`super::is_entity_id_form`]) straight through to the store and
//!   reports the distribution ABSENT ([`super::no_such_distribution`]) for every one it holds
//!   no distribution under, because the width this emulator MINTS a distribution identifier at
//!   is one width CloudFront writes one in, never the only width, and WHICH identifier of that
//!   alphabet was ever issued is a property of the STORE alone — while a value written outside
//!   that alphabet is the identifier the route reports it cannot READ;
//! * the field-level encryption CONFIGURATION DOCUMENT routes and every route addressed by a
//!   field-level encryption PROFILE id read the ALPHABET and nothing more
//!   ([`super::unresolved_field_level_encryption_config`],
//!   [`super::unresolved_field_level_encryption_profile`]), the way the distribution does and
//!   for the same reason: a value written in that alphabet is written as an identifier of this
//!   mint, at any width and under any leading letter, and WHICH identifier was ever issued is a
//!   property of the STORE, so one no stored record answers to is the record reported ABSENT,
//!   while a value written outside that alphabet was issued for nothing at all and is the
//!   identifier the route reports it cannot READ; that configuration's resource read reads no
//!   form at all and reports every id it cannot resolve as the configuration that is absent
//!   ([`super::no_such_field_level_encryption_config`]);
//! * the PUBLIC KEY routes read ONE of those two things: an identifier ISSUED FOR ANOTHER KIND
//!   is the identifier they report they cannot read, and every other value — in any characters,
//!   at any width — is carried through to the store ([`unresolved_public_key`]);
//! * the ANYCAST STATIC IP LIST reads whether the value is written in ANY form CloudFront
//!   writes an identifier in — under a namespace label ([`super::is_namespaced_resource_id`])
//!   or in the alphabet an entity identifier is written in ([`super::is_entity_id_form`]) —
//!   and carries every such value through to the store
//!   ([`anycast_ip_list_id_is_resolvable`]), because the recorded answers of its routes report
//!   an identifier of either form that no stored list carries as the list that is ABSENT;
//! * the ORIGIN ACCESS CONTROL reads the ALPHABET, and then whether the value NAMES a record
//!   of another kind
//!   ([`ComAmazonawsCloudfrontCloudfront20200531State::unresolved_origin_access_control_id`]):
//!   a value written outside the alphabet an entity identifier is written in
//!   ([`super::is_entity_id_form`]) was never an identifier of this service, so it is the
//!   identifier the route reports it cannot READ, the way the distribution's own routes report
//!   one. Its identifiers come from the namespace its kind SHARES with the distributions, the
//!   streaming distributions and the origin access identities, so within that alphabet neither
//!   the letter a value opens with nor the width of its body says which kind issued it — only
//!   the records do: a value this account really holds a record of ANOTHER kind of the same
//!   mint under NAMES that record and could never have named a control, and every other value
//!   of the alphabet the account holds no control under is the control reported ABSENT.
//!
//! The same split, for the kinds whose identifier form IS decided by the value alone, is made
//! by the free functions beside the refusals they answer with:
//! [`super::unresolved_distribution_id`],
//! [`super::unresolved_key_group_id`], the public key's
//! and the two field-level encryption records'. A kind whose recorded contract
//! makes NO such split reads nothing of the value at all and reports the absent resource for
//! every identifier it cannot resolve, which is what the field-level encryption
//! configuration's RESOURCE read does
//! ([`super::no_such_field_level_encryption_config`]).
//!
//! Nothing here echoes the submitted value: both sentences are fixed text.

use super::*;

/// The model's name for the member every operation of the `E`-form family addresses its
/// resource by, except the ones that address a resource held UNDER a distribution
/// (`CreateInvalidation$DistributionId`).
pub const ADDRESSED_BY_ID: &str = "Id";

/// The modelled `NoSuchPublicKey` (HTTP 404) an operation ADDRESSED by a public key `Id` in its
/// path answers an `Id` it cannot resolve.
///
/// These operations model this one not-found code and no argument error
/// (`smithy_query(query="operation",operation="GetPublicKey,GetPublicKeyConfig,UpdatePublicKey,\
/// DeletePublicKey")` reports `AccessDenied` and `NoSuchPublicKey` as the only errors covering an
/// `Id` they cannot resolve), so one code and one status cover two conditions and the MESSAGE is
/// what tells them apart — decided from the value alone, and therefore before the store is
/// consulted. These routes read ONE thing of the value, which their recorded answers are what
/// settles: whether it IS an identifier CloudFront issued for another kind of this service
/// ([`is_issued_for_another_kind`]) — the id alphabet at the issued width under another kind's
/// namespace letter — in which case it names that other kind's record and the route reports the
/// identifier it cannot READ ([`id_format_invalid_message`]).
///
/// EVERY other value is carried through to the store, however it is spelled: `Id` is a plain
/// `string` `@httpLabel` the model constrains no further (no `@pattern`, no `@length`), WHICH
/// identifier of this kind was ever issued is a property of the STORE rather than of the value,
/// and the widths and alphabets this service MINTS in are one form CloudFront writes an
/// identifier in rather than the only one — so a value of the alphabet at another width, a value
/// under a letter no kind issues under, a value carrying lower case or a separator and a value
/// of no identifier shape at all are each resolved against the store, and the key it holds none
/// under is the key that is simply ABSENT. This is what the recorded answers of these routes
/// report: a probe written in lower case around separators, and one of the alphabet written
/// wider than a key's identifier is issued, are each answered with the absent-key sentence.
///
/// Only an identifier that ADDRESSES the operation is judged this way: a public key id borne by a
/// submitted DOCUMENT (a key group's `Items` member, a field-level encryption profile's
/// `PublicKeyId`) addresses nothing, so it is resolved against the store alone and reports the
/// absent key whatever its shape ([`no_such_public_key`]).
pub fn unresolved_public_key(id: &str) -> crate::ops::types::NoSuchPublicKey {
    if is_issued_for_another_kind(PUBLIC_KEY_ID_PREFIX, id) {
        crate::ops::types::NoSuchPublicKey {
            message: Some(id_format_invalid_message(ADDRESSED_BY_ID)),
        }
    } else {
        no_such_public_key()
    }
}

impl ComAmazonawsCloudfrontCloudfront20200531State {
    /// The modelled `NoSuchOriginAccessControl` (HTTP 404) an operation ADDRESSED by an origin
    /// access control `Id` in its path answers an `Id` it cannot resolve.
    ///
    /// These operations model this one not-found code and no argument error
    /// (`smithy_query(query="operation",operation="GetOriginAccessControl,GetOriginAccessControlConfig,UpdateOriginAccessControl,DeleteOriginAccessControl")`
    /// reports `AccessDenied` and `NoSuchOriginAccessControl` as the only errors covering an
    /// `Id` they cannot resolve), so one code and one status cover two conditions and the
    /// MESSAGE is what tells them apart.
    ///
    /// `Id` is a plain `string` `@httpLabel` the model constrains no further — no `@pattern`,
    /// no `@length` — so the route refuses no value for breaking a modelled constraint, and
    /// the two things it reads are the ones that say a control could NEVER have answered to
    /// the value:
    ///
    /// * the ALPHABET the value is written in, read BEFORE the store is consulted, exactly as
    ///   the distribution's own routes read it ([`super::unresolved_distribution_id`]): a value
    ///   written in the characters CloudFront writes an entity identifier in
    ///   ([`is_entity_id_form`]) is an identifier of that mint and is carried through to the
    ///   store, while a value written OUTSIDE it — in lower case, around a separator, as a
    ///   UUID, as a word or as a domain name — was never an identifier of this service at all
    ///   and is the identifier the route reports it cannot READ
    ///   ([`id_format_invalid_message`]);
    /// * whether this account really holds a record of ANOTHER kind of the same mint under it
    ///   ([`Self::names_another_kinds_minted_record`]), which NAMES that record — the one
    ///   thing the store adds, because this kind's identifiers come from the namespace it
    ///   SHARES with the distributions, the streaming distributions and the origin access
    ///   identities, so the namespace letter alone cannot say which kind issued the value.
    ///
    /// EVERY other value the store holds no control under is the control reported ABSENT
    /// ([`no_such_origin_access_control`]) — whatever width or namespace letter it carries
    /// within that alphabet, because the widths this service mints at are one form CloudFront
    /// writes an identifier in rather than the only one, and WHICH identifier of the alphabet
    /// was ever issued is a property of the store.
    ///
    /// Only an identifier that ADDRESSES the operation is judged this way: a control id borne by
    /// a submitted distribution configuration (`Origin$OriginAccessControlId`) addresses nothing
    /// here, so it is resolved against the store alone and refused as that configuration's own
    /// unusable reference ([`invalid_origin_access_control`]).
    ///
    /// Reporting either condition reads the store and writes nothing.
    pub fn unresolved_origin_access_control_id(&self, id: &str) -> NoSuchOriginAccessControl {
        if !is_entity_id_form(id) || self.names_another_kinds_minted_record(id) {
            return NoSuchOriginAccessControl {
                message: Some(id_format_invalid_message(ADDRESSED_BY_ID)),
            };
        }
        no_such_origin_access_control()
    }

    /// Whether this account really holds a record of a kind OTHER than the origin access
    /// control under `id`, among the kinds whose identifiers are drawn from the SAME mint a
    /// control's is — a namespace letter over a body of the identifier alphabet: a distribution,
    /// a streaming distribution, an origin access identity, a public key, a field-level
    /// encryption profile and a field-level encryption configuration.
    ///
    /// An identifier this service issued names exactly one record, so a route addressed by a
    /// resource of one kind can tell a value that was issued for a DIFFERENT kind from a value
    /// that names nothing at all, which is the whole of what separates the two sentences the one
    /// not-found code carries on the routes whose kind shares its namespace letter. The origin
    /// access control's own records are deliberately NOT among the kinds read here: a control's
    /// own identifier resolves through the control's own read.
    pub fn names_another_kinds_minted_record(&self, id: &str) -> bool {
        !id.is_empty()
            && (self.distribution(id).is_some()
                || self.streaming_distribution(id).is_some()
                || self.origin_access_identity(id).is_some()
                || self.public_key(id).is_some()
                || self.field_level_encryption_profile(id).is_some()
                || self.field_level_encryption_config(id).is_some())
    }
}

/// The model's name for the member the operations addressed by the distribution a resource is
/// held under carry that distribution's identifier in — the invalidations of a distribution
/// and its monitoring subscription (`CreateInvalidation$DistributionId`,
/// `GetMonitoringSubscription$DistributionId`), which is the member such a route names when
/// it reports an identifier it cannot read ([`super::unresolved_distribution_id`]).
pub const ADDRESSED_BY_DISTRIBUTION_ID: &str = "DistributionId";

/// Whether an Anycast static IP list `Id` bound to the request path is resolved against the
/// store, rather than refused unread as an argument the operation cannot read
/// ([`id_format_invalid_message`]).
///
/// `GetAnycastIpList$Id` and `UpdateAnycastIpList$Id` are plain `string` `@httpLabel`s the
/// model constrains no further
/// (`smithy_query(query="operation",operation="GetAnycastIpList,UpdateAnycastIpList")` — no
/// `@pattern`, no `@length`), so neither a namespace label, nor the width of a body, nor its
/// alphabet is a constraint these routes may refuse a value on: the only thing the REQUEST
/// alone settles is whether the value is written in a form CloudFront writes an identifier in
/// AT ALL. Two forms are, and this kind's recorded answers resolve both: a value under a
/// namespace label ([`is_namespaced_resource_id`] — whatever label, separator, body width and
/// body alphabet it carries) and a value written in the alphabet an entity identifier is
/// written in ([`is_entity_id_form`] — decimal digits and uppercase ASCII, carrying no
/// separator). WHICH identifier of either form was ever issued is a property of the STORE, so
/// one no stored list answers to is the list reported ABSENT
/// ([`anycast_ip_list_not_found`]), before the `If-Match` precondition and before anything the
/// body submits is read. A value of NEITHER form — a bare word, a name, a UUID, a namespace
/// label with its separator dropped, a run of identifier characters with one of another case
/// or of another alphabet among them — was never an identifier of any CloudFront resource, so
/// no stored list could answer to it and the route reports the identifier it cannot READ.
///
/// The ONE reading both routes of this surface share, so the read and the mutation cannot
/// disagree about what an identifier is.
pub fn anycast_ip_list_id_is_resolvable(id: &str) -> bool {
    is_namespaced_resource_id(id) || is_entity_id_form(id)
}
