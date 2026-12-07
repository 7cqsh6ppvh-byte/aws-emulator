// SPDX-License-Identifier: CC0-1.0

//! The compliance-programme class of the published report catalog: one row per compliance
//! programme AWS publishes a document for — an assessment, an FAQ, a certificate.
//!
//! This class lives in its own file beside [`super::accessibility_reports`] for the same
//! reason that one does: the two classes of the catalog are shaped differently, a programme
//! publishing one document of its own while the accessibility-conformance class publishes
//! one per evaluated product.
//!
//! # What may be in the catalog
//!
//! AWS Artifact has no `CreateReport`, so no caller brings a report into being and nothing
//! in a request decides what the catalog holds: every entry is a document AWS itself
//! publishes, under the `ReportId` AWS assigned it. A row is therefore seeded only for a
//! report whose PUBLISHED IDENTITY is known — the id AWS publishes it under, together with
//! the title, description and reporting periods published for that id — because an entry
//! keyed by anything else is a report AWS does not publish: a client that lists the catalog
//! and then names such an id to `GetReportMetadata`, `GetTermForReport` or `GetReport` is
//! handed a document the service it emulates has never served. An id that merely satisfies
//! `ReportId`'s `^report-[a-zA-Z0-9]{16}$` is not a published identity, and a title written
//! about a programme is not the title AWS publishes.
//!
//! Which reports those are is not something the model states (it fixes the shape of an
//! entry, never the catalog's content), so the rows below are the ones a recording of a
//! live `ListReports` discloses for this class: `report-073F0fUCdVVNKJrF` and
//! `report-5eevElBv6MyRmQsD`, each carrying the id, title and description AWS publishes it
//! under. The reports of the accessibility-conformance class the same recording discloses
//! are seeded in [`super::accessibility_reports`], the class that recording reports them
//! in.
//!
//! The catalog is therefore smaller than AWS's own, and that is the point: what it holds is
//! published reports and nothing else, so every entry `ListReports` enumerates resolves to a
//! report that really is published, and an id outside it is refused rather than answered
//! with an invented document.

use super::*;

/// The width a row states its published reporting period at; see
/// [`super::Report::period_fraction`].
use ::service_common::date_time_json::FractionalSeconds;

/// The compliance-programme rows of the catalog this emulator serves.
///
/// Each report publishes its OWN term document, so a term grant minted for one report
/// covers every version of that report and no other report here. (Nothing in the rule
/// requires that: were two reports to share a term document, one acceptance would cover
/// both, which is what makes the grant a receipt for the TERM.)
///
/// The rows differ along what the report surface generalises over: the series and category
/// a report is published under, and how many versions it publishes (three and seven) — a
/// published title carries punctuation that `ShortStringAttribute`'s `@pattern` (a bound on
/// what a REQUEST may send) does not admit, and a response reports the title as published.
pub(super) const SEED: &[SeedReport] = &[
    SeedReport {
        id: "report-073F0fUCdVVNKJrF",
        name: "AWS Outposts Rack Information Security FAQ",
        description: "The AWS Outposts Information Security FAQ document is designed to help \
                      customer teams responsible for information security evaluate the \
                      service against their organizational requirements. The document is \
                      aligned to common questions relating to people, process, and \
                      technology that this audience often ask. This document is reviewed \
                      and updated regularly with the latest information.",
        series: "AWS Services",
        category: "Alignment Documents",
        acceptance_type: ACCEPTANCE_TYPE_PASSTHROUGH,
        document_object: "AWS-Outposts-Rack-Information-Security-FAQ.pdf",
        term_object: "AWS-Outposts-Rack-Information-Security-FAQ-Term.txt",
        // INFERRED, not transcribed: the corpus discloses this id's entry but not its period
        // text, and a boundary of this row has been served at both widths without matching, so
        // the recorded period of this row is an instant this catalog does not hold. Second
        // resolution is what the rest of this class carries; a later reading of the published
        // record decides it.
        period_fraction: FractionalSeconds::Canonical,
        versions: &[
            SeedVersion {
                version: 1,
                period_start: T2022NOV,
                period_end: T2023OCT31,
                published_at: T2022NOV,
                sequence_number: 1,
            },
            SeedVersion {
                version: 2,
                period_start: T2023NOV,
                period_end: T2024OCT31,
                published_at: T2023NOV,
                sequence_number: 2,
            },
            SeedVersion {
                version: 3,
                period_start: T2024NOV,
                period_end: T2025OCT31,
                published_at: T2024NOV,
                sequence_number: 3,
            },
        ],
    },
    SeedReport {
        id: "report-5eevElBv6MyRmQsD",
        // The title AWS publishes this assessment under, as the recorded catalog entry for
        // this id carries it: the jurisdiction, the regulation assessed against and the
        // kind of document, spelled in full. A published title is reported as published —
        // an abbreviation of it names a document the publisher does not publish.
        name: "United Arab Emirates (UAE) Information Assurance Regulation (IAR) \
               Compliance Assessment Report",
        // The description AWS publishes for this document, as the corpus records it: one
        // sentence naming the assessment and the regulation it was made against. A
        // published description is as long as its publisher wrote it, so nothing here pads
        // it out.
        description: "Independent compliance assessment against the United Arab Emirates \
                      (UAE) Information Assurance Regulation (IAR).",
        series: "UAE TDRA IAR",
        category: "Certifications and Attestations",
        // `PASSTHROUGH`, as the recorded catalog entry for this report carries it: no
        // click-through acceptance of its term is required of a downloader.
        acceptance_type: ACCEPTANCE_TYPE_PASSTHROUGH,
        document_object: "UAE-TDRA-IAR.pdf",
        term_object: "UAE-TDRA-IAR-Term.txt",
        // Published at SECOND resolution, as the recorded entry for this id reports its
        // period (`2024-11-01T00:00:00Z` / `2025-10-31T00:00:00Z`, no fractional group).
        period_fraction: FractionalSeconds::Canonical,
        // This assessment is published on the ANNUAL November cycle: a version covers 1
        // November to 31 October of the following year, which is the window the recorded
        // catalog entry carries for the version it reports, and its earlier versions carry
        // the preceding years' windows of the same cycle. An assessment report is published
        // once the period it reports on has elapsed, so a version's `published_at` closes
        // its window.
        versions: &[
            SeedVersion {
                version: 1,
                period_start: T2018NOV,
                period_end: T2019OCT31,
                published_at: T2019OCT31,
                sequence_number: 1,
            },
            SeedVersion {
                version: 2,
                period_start: T2019NOV,
                period_end: T2020OCT31,
                published_at: T2020OCT31,
                sequence_number: 2,
            },
            SeedVersion {
                version: 3,
                period_start: T2020NOV,
                period_end: T2021OCT31,
                published_at: T2021OCT31,
                sequence_number: 3,
            },
            SeedVersion {
                version: 4,
                period_start: T2021NOV,
                period_end: T2022OCT31,
                published_at: T2022OCT31,
                sequence_number: 4,
            },
            SeedVersion {
                version: 5,
                period_start: T2022NOV,
                period_end: T2023OCT31,
                published_at: T2023OCT31,
                sequence_number: 5,
            },
            SeedVersion {
                version: 6,
                period_start: T2023NOV,
                period_end: T2024OCT31,
                published_at: T2024OCT31,
                sequence_number: 6,
            },
            SeedVersion {
                version: 7,
                period_start: T2024NOV,
                period_end: T2025OCT31,
                published_at: T2025OCT31,
                sequence_number: 7,
            },
        ],
    },
];
