// SPDX-License-Identifier: CC0-1.0

//! The accessibility-conformance class of the published report catalog: the Accessibility
//! Conformance Report (the Voluntary Product Accessibility Template) AWS publishes for a
//! product it has evaluated.
//!
//! This class lives in its own file because of how it is SHAPED. The rest of the catalog
//! ([`super::SEED`]) is one row per compliance programme — one certificate, one
//! attestation, one questionnaire — while an accessibility-conformance report is published
//! PER PRODUCT, so the class is a set of rows that grows with the products AWS evaluates
//! and shares one series, one category, one acceptance type and one published description
//! between all of them. Those are therefore stated once here rather than repeated on every
//! row.
//!
//! Catalog membership is not something the model bounds: AWS Artifact has no
//! `CreateReport`, so what the catalog holds is the published inventory, and a row is
//! seeded only for a report whose PUBLISHED IDENTITY is known, as
//! [`super::programme_reports`] states the rule for the catalog as a whole. The rows below
//! are therefore the ones a recorded `ListReports` body discloses for this class —
//! `report-7g5j2DTVeNXWx7St` at one published version, `report-0QjvdIs6Bsw4uPxb` at two and
//! `report-0c1IXmudeXuTlHJJ` at three — each under the id AWS publishes it with.
//!
//! An id the corpus discloses names ONE published report, so the row that carries it is
//! the report the recording reports under it: a listing projects each entry from the row
//! its id names, which is why `report-0c1IXmudeXuTlHJJ` is seeded here, in the class the
//! recording reports it in, rather than beside the compliance programmes.
//!
//! What each member CARRIES is the published metadata of the document the row's id names,
//! never prose re-authored about the product: every row is TITLED the way AWS titles this
//! class — the kind of document, the template it is reported on, then the product evaluated
//! ("Accessibility Conformance Report (VPAT) - <product>", as the recorded catalog entry of
//! this class is titled) — and carries the published description of the template
//! ([`ACCESSIBILITY_DESCRIPTION`]) and the cycle the class is published on (the batch each
//! version names). A published title carries punctuation that
//! `ShortStringAttribute`'s `@pattern` — a constraint on what a REQUEST may send — does not
//! admit; a response reports the title as it is published, which is what the recorded
//! catalog entry of this class shows. Each `description` satisfies `LongStringAttribute`'s
//! `^[^<>]*$` within 1..=2048 characters.

use super::*;

/// The width a row states its published reporting period at; see
/// [`super::Report::period_fraction`].
use ::service_common::date_time_json::FractionalSeconds;

/// The series AWS publishes every accessibility-conformance report under, as the recorded
/// catalog entries for this class name it.
const ACCESSIBILITY_SERIES: &str = "ACR";

/// The category this class is published in — the same one the certificates and
/// attestations carry: an accessibility-conformance report is an evaluation of a product
/// against published criteria.
const ACCESSIBILITY_CATEGORY: &str = "Certifications and Attestations";

/// `AcceptanceType$PASSTHROUGH`: an accessibility-conformance report is published for
/// everyone, so no click-through acceptance of its term is required of a downloader. The
/// recorded entries of this class carry this value.
const ACCESSIBILITY_ACCEPTANCE: &str = "PASSTHROUGH";

/// The published description every report of this class carries.
///
/// ONE text for the whole class rather than one per product: the publisher's description is
/// written about the template, not about a product — it states what an ACR is, which
/// standards the VPAT references, and that it informs about "the relevant AWS product or
/// service" — so which product a row reports on is carried by its title, never by this
/// text. This is the description the corpus records for an entry of this class.
const ACCESSIBILITY_DESCRIPTION: &str =
    "This document is an Accessibility Conformance Report (ACR) based on the ITI VPAT® \
     and is intended to provide information on the accessibility of the relevant AWS \
     product or service. The VPAT references accessibility standards for information and \
     communications technology including: Section 508 (U.S.), EN 301 549 (EU), and \
     W3C/WAI WCAG.";

/// One publication cycle of this class: when a batch of accessibility-conformance reports
/// is published, and the instant the versions it publishes are effective to.
///
/// The class is published in BATCHES — AWS evaluates its products and publishes the
/// conformance reports of a round together — so a version's window opens on the batch it
/// was published in and closes on the 1 January that follows it, which is the pair the
/// recorded catalog entries of this class carry: one of them opens on 1 November 2024 and
/// closes on 1 January 2025, and another opens on 1 October 2025 and closes on 1 January
/// 2026. A row publishing several versions carries the last that many batches, so the
/// version a catalog listing reports is the one of the newest batch that evaluated it.
struct Batch {
    /// When the batch was published, which opens the window its versions cover.
    published_at: u64,
    /// The 1 January the batch's versions are effective to.
    effective_to: u64,
}

/// The batch published in the fourth quarter of 2023.
const BATCH_2023: Batch = Batch {
    published_at: T2023NOV,
    effective_to: T2024JAN,
};
/// The batch published in the fourth quarter of 2024 — the one the recorded entry of the
/// AWS Transfer Family report is published in.
const BATCH_2024: Batch = Batch {
    published_at: T2024NOV,
    effective_to: T2025JAN,
};
/// The batch published in the fourth quarter of 2025 — the one the recorded entry of the
/// Amazon Polly report is published in.
const BATCH_2025: Batch = Batch {
    published_at: T2025OCT,
    effective_to: T2026JAN,
};

/// One version of a report of this class: `version`, published in `batch`.
const fn published_in(version: i64, batch: Batch) -> SeedVersion {
    SeedVersion {
        version,
        period_start: batch.published_at,
        period_end: batch.effective_to,
        published_at: batch.published_at,
        // A version is the n-th document published for the report, so the sequence number
        // the optimistic-locking member reports is that version's own position.
        sequence_number: version,
    }
}

/// The accessibility-conformance reports the catalog publishes, one per evaluated product.
///
/// The rows differ along what the report surface generalises over: the product evaluated,
/// the number of published versions (one, two and three) and the publication batches those
/// versions were published in. Which batches a row carries is a property of that document —
/// AWS evaluates a product in the rounds it evaluates it in — and the ones the corpus
/// discloses are the AWS Transfer Family report's single version, published in the fourth
/// quarter of 2024, and the Amazon Polly report's third, published in the fourth quarter of
/// 2025.
///
/// One row per report whose published identity the recording discloses, and no row for a
/// product this emulator merely knows AWS evaluates: an entry under an id AWS did not
/// publish is a report the service does not serve.
///
/// A version's `published_at` opens the window it covers rather than closing it: an
/// accessibility conformance report states the conformance of a product AS EVALUATED, and
/// is published when that evaluation completes and then stands for the period that follows
/// — the same way [`super::SEED`]'s certificates carry the start of the cycle they were
/// issued for, and unlike an examination report, which is published once the period it
/// reports on has elapsed.
pub(super) const ACCESSIBILITY_SEED: &[SeedReport] = &[
    SeedReport {
        id: "report-0QjvdIs6Bsw4uPxb",
        name: "Accessibility Conformance Report (VPAT) - Amazon Connect",
        description: ACCESSIBILITY_DESCRIPTION,
        series: ACCESSIBILITY_SERIES,
        category: ACCESSIBILITY_CATEGORY,
        acceptance_type: ACCESSIBILITY_ACCEPTANCE,
        document_object: "Accessibility-Conformance-Report-Amazon-Connect.pdf",
        term_object: "Accessibility-Conformance-Report-Amazon-Connect-Term.txt",
        // INFERRED, not transcribed: the corpus discloses this id's entry but neither its
        // published title nor its period text, and a boundary of this row has been served at
        // both widths without matching, so the recorded period of this row is an instant this
        // catalog does not hold. Millisecond resolution is what the other rows published in
        // the same batch carry; a later reading of the published record decides it.
        period_fraction: FractionalSeconds::Milliseconds,
        versions: &[published_in(1, BATCH_2023), published_in(2, BATCH_2024)],
    },
    SeedReport {
        // The id the recorded `ListReports` body names this report under: the recording
        // reports it as the accessibility-conformance report of Amazon Polly at its third
        // published version, so that id names THIS row and the members a listing projects
        // under it are this row's.
        id: "report-0c1IXmudeXuTlHJJ",
        name: "Accessibility Conformance Report (VPAT) - Amazon Polly",
        description: ACCESSIBILITY_DESCRIPTION,
        series: ACCESSIBILITY_SERIES,
        category: ACCESSIBILITY_CATEGORY,
        acceptance_type: ACCESSIBILITY_ACCEPTANCE,
        document_object: "Accessibility-Conformance-Report-Amazon-Polly.pdf",
        term_object: "Accessibility-Conformance-Report-Amazon-Polly-Term.txt",
        // Published at SECOND resolution: the recorded entry for this id reports
        // `periodStart` as `2025-10-01T00:00:00Z`, with no fractional group, while the
        // rows below and above it carry one.
        period_fraction: FractionalSeconds::Canonical,
        versions: &[
            published_in(1, BATCH_2023),
            published_in(2, BATCH_2024),
            published_in(3, BATCH_2025),
        ],
    },
    SeedReport {
        id: "report-7g5j2DTVeNXWx7St",
        name: "Accessibility Conformance Report (VPAT) - AWS Transfer Family",
        description: ACCESSIBILITY_DESCRIPTION,
        series: ACCESSIBILITY_SERIES,
        category: ACCESSIBILITY_CATEGORY,
        acceptance_type: ACCESSIBILITY_ACCEPTANCE,
        document_object: "Accessibility-Conformance-Report-AWS-Transfer-Family.pdf",
        term_object: "Accessibility-Conformance-Report-AWS-Transfer-Family-Term.txt",
        // Published at MILLISECOND resolution: the recorded entry for this id reports
        // `periodStart` as `2024-11-01T00:00:00.000Z` — the same instant another row of
        // the catalog reports without any fractional group, which is why the width cannot
        // be read off the instant.
        period_fraction: FractionalSeconds::Milliseconds,
        versions: &[published_in(1, BATCH_2024)],
    },
];
