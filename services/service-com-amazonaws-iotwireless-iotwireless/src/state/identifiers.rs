// SPDX-License-Identifier: CC0-1.0

//! The FORM an identifier this service mints has, and the refusal of a request that
//! addresses a resource by one that is not in it.
//!
//! Part of [`crate::state`] — the records themselves live there, and this module holds the
//! question every id-addressed operation asks BEFORE it looks an id up: is this an
//! identifier at all? A request whose id is malformed is refused as bad input rather than
//! as an absent resource, so the two negative classes a caller branches on — "the id is
//! wrong" and "the account does not hold this one" — stay apart.
//!
//! Nothing here reads or writes the store, allocates from a request value, or can panic on
//! one: the check walks a borrowed string and the refusal carries one fixed sentence.

use super::*;

/// The sentence this service refuses a request whose path identifier is not in the form
/// this service mints with: one wholly fixed text, interpolating neither the id nor the
/// member name, because the refusal is of the REQUEST rather than of a value the service
/// resolved.
///
/// RECORDED: a multicast-group session call addressing a group by a well-formed id with
/// its dashes stripped — still inside the member's `@length 0..256`, so the modelled
/// constraints admit it — is answered 400 `ValidationException` with exactly this text,
/// while the same call on an id that IS in the minted form but names no group the account
/// holds is answered 404 ([`multicast_group_not_found`]).
pub const MALFORMED_IDENTIFIER_MESSAGE: &str = "Bad Request";

/// Whether `id` is in the form every identifier this service mints has: the CANONICAL
/// hyphenated form of a uuid, which is the form this service's minter draws.
///
/// The `uuid` crate parses the id — the emulator hand-writes no uuid syntax — and the
/// comparison against the parsed value's canonical rendering is what narrows that parser
/// to the one form: the other forms it also admits (the 32-digit form with the hyphens
/// stripped, the brace- and urn-wrapped ones) render differently and so are not
/// identifiers here, which is what the recorded refusal of the hyphen-stripped form says.
/// The rendering is lower case and the comparison ignores case, so an id a caller
/// upper-cased is still an identifier — one the account does not hold, rather than a
/// malformed request.
#[must_use]
pub fn is_minted_identifier(id: &str) -> bool {
    ::uuid::Uuid::try_parse(id).is_ok_and(|parsed| {
        let mut buffer = ::uuid::Uuid::encode_buffer();
        parsed
            .hyphenated()
            .encode_lower(&mut buffer)
            .eq_ignore_ascii_case(id)
    })
}

/// The `ValidationException` body an operation addressing a MULTICAST GROUP by an `Id`
/// that is not in the minted form must refuse with, and `None` for an id whose form leaves
/// it to the store to resolve.
///
/// One function, so every operation that addresses a multicast group by that `@httpLabel`
/// — its reader, its update, its delete, the three session operations, the two association
/// operations and its downlink send — orders the same form gate ahead of its own lookup
/// and words the refusal identically, the way they all already word the absent-resource
/// refusal through [`multicast_group_not_found`].
#[must_use]
pub fn malformed_multicast_group_id(id: &str) -> Option<ValidationException> {
    (!is_minted_identifier(id)).then(|| ValidationException {
        message: Some(MALFORMED_IDENTIFIER_MESSAGE.to_string()),
    })
}
