Issue-Source: trace-sweep-divergence
Issue-Trace: wellarchitected-catalog-list-lenses
Issue-Step: task#1
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: wellarchitected-catalog-list-lenses
Issue-Shape-Id: com.amazonaws.wellarchitected#WellArchitectedApiServiceLambda
Issue-Key: wellarchitected|ListLenses|2xx->2xx|$.LensSummaries[*]
Issue-Commit: 6ee419f5596e55ab939665f00fb206420dccd441

# wellarchitected ListLenses reports wrong catalog metadata for AWS-official lenses

> _Note: this issue was identified against the code base at commit `6ee419f5596e55ab939665f00fb206420dccd441`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Resolution and remaining residue (read this first)

Both causes are closed as catalog DATA, in `services/service-com-amazonaws-wellarchitected-wellarchitectedapiservicelambda/src/state/official_lenses.rs`:

* Cause 1 (instants synthesised from the version day): the `dataanalytics` row now states the instant AWS's lens catalog publishes for the lens, and the `devops` row its own, so neither is read off `midnight_utc(version)` any more. Replay confirms `$.LensSummaries[3]` (the cited Data Analytics row) no longer diverges.
* Cause 2 (the DevOps row described with the catalog's short form): the row carries the whole published paragraph, beside the version AWS publishes the lens at. Replay confirms `$.LensSummaries[4]` no longer diverges either.

RESIDUE, for whoever picks the key up next: `$.LensSummaries[5]`..`[15]` still differ. Two reasons, neither reachable from here. (1) The published instants of the remaining rows (`serverless`, `softwareasaservice`, `iot`, `machinelearning`, `financialservices`, `sap`, `migration`, `genai`, `healthcareindustry`, `games`) are quoted neither in this report nor by the replay, which withholds recorded values for a wire step, so those rows keep the day-start fallback the module documents and labels per row rather than an invented instant. (2) The recorded catalog holds SIXTEEN published lenses where this catalog holds fifteen: the sixteenth is the `mergersandacquisitions` alias `AWS_OFFICIAL_LENS_ALIASES` publishes and the content catalog deliberately carries no row for (the same residue the earlier report `20261116T124849Z-wellarchitected-aws-official-lens-content-diverges-from-aws-framework.md` recorded).

## Operation
ListLenses

## Description
ListLenses answers HTTP 200 with the right number of LensSummaries in the right order, but the CONTENT of the AWS-official rows diverges from AWS: 13 of the 16 summaries in the replayed page (LensSummaries[3] through LensSummaries[15]) do not match the recorded response. Two distinct causes in one response, both in the emulator's static AWS-official lens catalog. Both are grounded in the same fixture step (wellarchitected-catalog-list-lenses#task#1), which a fixer must re-replay once BOTH are closed.

Cause 1 of 2 — CreatedAt/UpdatedAt of an AWS-official lens are synthesised from the LensVersion day instead of being the lens's published instants.
AWS: Smithy: ListLenses -> ListLensesOutput$LensSummaries (list of LensSummary); LensSummary$CreatedAt (Timestamp, "The date and time when the lens was created") and LensSummary$UpdatedAt (Timestamp, "The date and time when the lens was last updated"). The model fixes no values, so: recorded behavior only. The recording shows that for an AWS-PUBLISHED lens these are the instants AWS's lens catalog publishes for that lens — an instant inside a day, not the start of a day — and that they are independent of the LensVersion string: the Data Analytics Lens row carries LensVersion '2024-03-26' with CreatedAt = UpdatedAt = 1711460006 (2024-03-26T13:33:26Z). These are fixed catalog data about a lens AWS publishes: the same value for every account, Region and run, not a per-run clock value.
Emulator: every catalog row that carries no published instant falls back to midnight UTC of the day its LensVersion names, so the Data Analytics Lens is reported with CreatedAt = UpdatedAt = 1711411200 (2024-03-26T00:00:00Z) instead of 1711460006, and the same substitution is made for every other row without instants (the framework lens's own UpdatedAt also diverges). Only three of the sixteen summaries matched.
Why: a client that keys a cache, a diff or a "has this lens been revised since I last read it?" decision on the CreatedAt/UpdatedAt pair sees an instant AWS never published, and sees CreatedAt == UpdatedAt == midnight for lenses AWS reports as created and revised at different instants — so it concludes a revised lens was never revised, and a re-read against real AWS invalidates everything it cached.
Fix: the AWS-official lens catalog data this operation projects (the per-row published/revised instants the summary projection reads), not the handler's paging or filtering, which replay shows correct.
Traces: wellarchitected-catalog-list-lenses#task#1 — $.LensSummaries[3] CreatedAt/UpdatedAt expected 1711460006, got 1711411200; the same cluster covers $.LensSummaries[3]..[15]. Catalog rows with no published instant: services/service-com-amazonaws-wellarchitected-wellarchitectedapiservicelambda/src/state/official_lenses.rs lines 591-790; the fallback that substitutes the version day: OfficialLens::created_at / OfficialLens::updated_at lines 387-403 with midnight_utc line 468; the projection: OfficialLens::summary line 412.

Cause 2 of 2 — an AWS-official lens whose catalog entry AWS publishes as a paragraph is described with the catalog's short form instead.
AWS: Smithy: LensSummary$Description targets LensDescription (@length min 1, max 1024); the model fixes no text, so: recorded behavior only. The recording shows each AWS-official lens carries its OWN published catalog description, and that the form is a property of the lens: some are the short 'Best practices for <subject> workload' form, others the whole paragraph that lens's documentation opens with. For the DevOps Lens the recorded Description is 'The DevOps Lens for the AWS Well-Architected Framework follows the AWS DevOps Sagas as featured in the Well-Architected DevOps Guidance whitepaper. This lens provides a focused approach to integrating DevOps principles and practices into your organization and AWS workloads.' — fixed published text with no part taken from the request or from state.
Emulator: the DevOps row is described with the short form 'Best practices for DevOps workload', so $.LensSummaries[4].Description diverges on top of its timestamps.
Why: a console or catalog client renders a one-line stub where AWS serves the lens's published description, so the lens the user is asked to choose is described by text AWS does not publish for it; a client that matches or searches on the published description finds nothing.
Fix: the same AWS-official lens catalog data — the DevOps row's Description (and any other row whose published description is a paragraph rather than the short form).
Traces: wellarchitected-catalog-list-lenses#task#1 — $.LensSummaries[4] Description expected the published DevOps paragraph above, got 'Best practices for DevOps workload'. Row: services/service-com-amazonaws-wellarchitected-wellarchitectedapiservicelambda/src/state/official_lenses.rs lines 765-777.

No existing open issue covers ListLenses (searched 'listlenses' and 'lens'; the only 'lens' hits are an ecs/FireLens issue and a connect-contact-lens issue, neither of which is this service).

## Evidence
Fixture wellarchitected-catalog-list-lenses, step task#1, ListLenses: expected HTTP 200, actual HTTP 200 — status and list length/order agree, 13 of 16 members diverge.

Divergence key: service=wellarchitected|ListLenses|status=200->200|keys=$.LensSummaries[3],$.LensSummaries[4],$.LensSummaries[5],$.LensSummaries[6],$.LensSummaries[7],$.LensSummaries[8],$.LensSummaries[9],$.LensSummaries[10],$.LensSummaries[11],$.LensSummaries[12],$.LensSummaries[13],$.LensSummaries[14],$.LensSummaries[15]

$.LensSummaries[3] (Data Analytics Lens, LensVersion 2024-03-26)
  expected: CreatedAt 1711460006, UpdatedAt 1711460006
  actual:   CreatedAt 1711411200, UpdatedAt 1711411200   (= midnight UTC of 2024-03-26, the day LensVersion names)
  LensArn / LensName / LensType / Description / LensVersion / Owner / LensStatus all agree.

$.LensSummaries[4] (DevOps Lens)
  expected Description: 'The DevOps Lens for the AWS Well-Architected Framework follows the AWS DevOps Sagas as featured in the Well-Architected DevOps Guidance whitepaper. This lens provides a focused approach to integrating DevOps principles and practices into your organization and AWS workloads.'
  actual Description:   'Best practices for DevOps workload'
  expected CreatedAt/UpdatedAt 1711049123; actual CreatedAt/UpdatedAt 1711411200.

LensSummaries[0..2] matched exactly, which is why this is read as per-row catalog data and not as a paging, ordering or serialization fault.

Source of the substitution (checkout): OfficialLens::created_at/updated_at fall back to midnight_utc(version) whenever a row's published_at/revised_at are None (src/state/official_lenses.rs:387-403, :468), and most rows in OFFICIAL_LENS_CATALOG carry None (:591-790). The DevOps row's description is the short form at :774.

## Steps to Reproduce
1. Boot the emulator from this checkout.
2. Replay fixture wellarchitected-catalog-list-lenses, step task#1: GET /lenses (ListLenses) with no filters, signed for the emulator's account.
3. Compare the LensSummaries list against the recorded response: LensSummaries[3] (Data Analytics Lens) reports CreatedAt/UpdatedAt 1711411200 instead of 1711460006, and LensSummaries[4] (DevOps Lens) reports Description 'Best practices for DevOps workload' instead of the published DevOps paragraph. 13 of the 16 summaries diverge on CreatedAt/UpdatedAt and/or Description; status is 200 on both sides.
4. Equivalent single-row check: GET /lenses?LensName=DevOps%20Lens and GET /lenses?LensName=Data%20Analytics%20Lens return the same diverging summaries.
