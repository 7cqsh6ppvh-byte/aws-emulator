// SPDX-License-Identifier: CC0-1.0

//! What the CLASS comparison is of: a figure and the letter it is cut from, over the bank's
//! own cuts rather than off a page.
//!
//! A face cuts its figures and its letters from one set of letterforms, so some of them are
//! the same ink but for a bowl a hair narrower or a terminal that stops a stroke short — and
//! at the size a page is drawn at, or once it has been enlarged to be legible, that detail is
//! spread over the cells beside it. The recogniser therefore keeps BOTH: the reading it gives,
//! and the figure and the letter the ink left undecided between ([`super::Alike`]), which the
//! word the mark stands in settles ([`crate::state::ocr::settle_stems`]).
//!
//! What this pins is that the figure is never LOST on the way: measured against the bank, a
//! face's own cut of a figure either reads as that figure or holds it as what the ink could
//! be. The rows are every cut of every figure the bank holds, which is every face in it.
//!
//! The same rule over real pixels is `super::receipts`, and over the service's own wire
//! `tests/all/receipt_lines_read_as_drawn.rs`.

use super::*;

/// Every cut of every FIGURE the bank holds, read as a mark of a page: the reading is that
/// figure, or the class comparison holds that figure as the figure the ink could be.
#[test]
fn a_cut_of_a_figure_is_read_as_that_figure_or_holds_it_as_the_figure_it_could_be() {
    for held in bank().iter().filter(|held| held.ch.is_ascii_digit()) {
        for cut in &held.faces {
            let named = name_mark(&cut.ink).unwrap_or_else(|| {
                panic!(
                    "case {:?} in face {}: a cut of the bank must name something",
                    held.ch, cut.face
                )
            });
            let figure = named.alike.both().map(|(figure, _)| figure);
            assert!(
                named.ch == held.ch || figure == Some(held.ch),
                "case {:?} in face {}: the cut must be read as that figure or hold it as the \
                 figure the ink could be, got {:?} with {:?}",
                held.ch,
                cut.face,
                named.ch,
                named.alike.both()
            );
        }
    }
}
