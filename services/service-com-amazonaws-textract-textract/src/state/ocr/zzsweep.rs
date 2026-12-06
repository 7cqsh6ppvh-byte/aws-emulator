// SPDX-License-Identifier: CC0-1.0

//! The same rows as [`super::separated_words`], for a page set in a face the recogniser
//! holds NO template of.
//!
//! Where a page separates its words is a property of the FACE it was set in, so the rule has
//! to hold for a face whose letterforms and side bearings are not the ones the separation is
//! measured against ([`super::spacing`]): another sans-serif cuts a wider `R`, a narrower
//! `i` and a different space advance, and a reading that took its own reference face for the
//! page's own would read those differences as word breaks.
//!
//! The rows are split from the reference face's for the reason `tests/all/typefaces.rs`
//! splits its own: reading a page is the work of reading its every mark, so a test that read
//! both families' tables would hold up every build it runs in for as long as all of those
//! pages take.
//!
//! TODO: this file belongs at `src/state/ocr/separated_words_of_another_face.rs`, which is
//! the module it is declared as; it is reached through a `#[path]` override only because the
//! tooling that added it could create a file but not rename one. Rename it and drop the
//! override on the next touch of this module.

use super::separated_words::each_page_is_separated_into_the_words_it_was_set_with;

/// The face: DejaVu Sans, which the bank holds no cut of at all.
fn face() -> &'static [u8] {
    dejavu::sans::regular()
}

/// The smallest size a page is set at, in a face no template is a copy of.
#[test]
fn a_page_of_another_face_at_ten_pixels_is_separated_into_the_words_it_was_set_with() {
    each_page_is_separated_into_the_words_it_was_set_with("another sans-serif", face(), 10.0);
}

/// The same a size up.
#[test]
fn a_page_of_another_face_at_eleven_pixels_is_separated_into_the_words_it_was_set_with() {
    each_page_is_separated_into_the_words_it_was_set_with("another sans-serif", face(), 11.0);
}

/// The same again, at the size a small document is most often set at.
#[test]
fn a_page_of_another_face_at_twelve_pixels_is_separated_into_the_words_it_was_set_with() {
    each_page_is_separated_into_the_words_it_was_set_with("another sans-serif", face(), 12.0);
}
