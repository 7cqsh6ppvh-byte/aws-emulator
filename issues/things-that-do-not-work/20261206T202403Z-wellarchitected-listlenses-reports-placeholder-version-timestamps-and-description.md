Issue-Source: trace-sweep-divergence
Issue-Trace: wellarchitected-catalog-list-lenses
Issue-Step: task#1
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: wellarchitected-catalog-list-lenses
Issue-Shape-Id: com.amazonaws.wellarchitected#WellArchitectedApiServiceLambda
Issue-Key: wellarchitected|ListLenses|2xx->2xx|$.LensSummaries[*]
Issue-Commit: 89a67d5b95257d16d02afffc319f4e0ac65dbefc

# wellarchitected ListLenses reports placeholder version, timestamps and description for most AWS-official lenses

> _Note: this issue was identified against the code base at commit `89a67d5b95257d16d02afffc319f4e0ac65dbefc`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListLenses

## Description
ListLenses returns 200 with the right shape, but the LensSummary rows the emulator publishes for the AWS-official lens catalog diverge from the catalog AWS actually serves from the sixth entry onward: a whole class of rows carries catalog-wide placeholder metadata instead of each lens's own published data, and the set/order of entries after index 4 therefore does not line up with AWS's.

Cause 1 of 1: AWS-official LensSummary metadata is a per-catalog placeholder instead of per-lens published data (fixture wellarchitected-catalog-list-lenses, step task#1).

AWS: ListLenses (GET /lenses, 200, paginated NextToken/MaxResults) returns LensSummaries, a list of LensSummary whose LensVersion (@length 1..32), Description (@length 1..1024), CreatedAt and UpdatedAt are per-lens values — Smithy: ListLenses output LensSummaries -> LensSummary{LensArn, LensAlias, LensName, LensType, Description, CreatedAt, UpdatedAt, LensVersion, Owner, LensStatus}; 'CreatedAt: The date and time when the lens was created', 'LensVersion: The version of the lens'. The model does not enumerate the published catalog, so the catalog CONTENT here is recorded behavior only: the recorded AWS response gives the Financial Services Industry Lens (arn:aws:wellarchitected::aws:lens/financialservices) LensVersion '2024-06-27', CreatedAt = UpdatedAt = 1719497854 and the full published paragraph beginning 'The Financial Services Industry Lens identifies best practices for security, data privacy, and resiliency...', and the Generative AI Lens (arn:aws:wellarchitected::aws:lens/genai) LensVersion '2025-04-17', CreatedAt = UpdatedAt = 1744825668, Description 'Best practices for developing generative AI workloads on AWS'. In the recording the Generative AI Lens occupies LensSummaries[6], i.e. AWS does not place the specialised lenses in the order the emulator does. In every case the version string, the two instants and the description are properties of the individual lens: each row states its own, and the instants are not the start of the day the version names.

Emulator: every official-catalog row for which this emulator did not carry AWS's published data reports the catalog-wide placeholder instead — LensVersion '2025-01-15' (the catalog's own authored-content revision), CreatedAt = UpdatedAt = 1736899200 (the start of that same day, shared by all such rows) and a Description spelled from the lens name in the short form 'Best practices for <subject> workload'. Replay reports LensSummaries[5] expected {LensName 'Financial Services Industry Lens', LensVersion '2024-06-27', CreatedAt/UpdatedAt 1719497854, the published paragraph} but got {LensName 'Financial Services Industry Lens', LensVersion '2025-01-15', CreatedAt/UpdatedAt 1736899200, Description 'Best practices for Financial Services Industry workload'}, and LensSummaries[6] expected the Generative AI Lens (version '2025-04-17') but got the Games Industry Lens (version '2025-01-15', CreatedAt/UpdatedAt 1736899200). Eleven entries diverge in total — LensSummaries[5] through LensSummaries[15] — while LensSummaries[0..4] (the rows that do carry AWS's published version, instants and description) match exactly, which is what identifies the placeholder rows as the fault rather than the response envelope.

Why: ListLenses is the lens-discovery call. A client that reads LensVersion to decide whether a workload's lens review is out of date (the input to UpgradeLensReview / ListNotifications) sees one shared version date for most of the catalog, so a review pinned at the lens's real published version looks current — or stale — incorrectly; a client that displays or caches CreatedAt/UpdatedAt sees every specialised lens created and revised at the same instant; and a client that renders the catalog shows a one-line description where AWS publishes the lens's own paragraph. Because position shifts too, a client that indexes or diffs the catalog page against AWS's gets a different lens at the same offset (Games Industry where AWS serves Generative AI).

Fix: the official lens catalog this service's state ships — the per-row published metadata (version, created/revised instants, description) read by the handler that serves ListLenses and projected into LensSummary — must carry each lens's own published version, instants and description rather than falling back to a single authored revision, its day-start timestamp and a description spelled from the lens name; the catalog order the handler pages over must match the recorded catalog order as well. The fault is in the catalog data and its summary projection, not in the operation's serializer: the shape, status and paging of the response already match.

Traces: wellarchitected-catalog-list-lenses#task#1 (ListLenses, 200 vs 200, keys $.LensSummaries[5] through $.LensSummaries[15]). Catalog and projection cited for orientation only: services/service-com-amazonaws-wellarchitected-wellarchitectedapiservicelambda/src/state/official_lenses.rs (AUTHORED_CONTENT_REVISION at line 238; OFFICIAL_LENS_CATALOG from line 589, e.g. the financialservices row at lines 665-677 and the genai row at lines 704-716) and src/ops/list_lenses.rs.

Not covered by any open issue: the two other wellarchitected divergences in this replay (ListAnswers PillarId validation message, ListAnswers NextToken form) are owned by open issues 20261120T200450Z-wellarchitected-listanswers-refuses-an-undefined-pillarid-with-a-constant.md and 20261206T164031Z-wellarchitected-listanswers-hands-out-a-nexttoken-whose-form-diverges.md; neither touches the lens catalog.

## Evidence
Fixture wellarchitected-catalog-list-lenses, step task#1, operation ListLenses, verdict mismatch, expected status 200 / actual status 200.

Diverging keys (11): $.LensSummaries[5], [6], [7], [8], [9], [10], [11], [12], [13], [14], [15]. $.LensSummaries[0..4] matched.

$.LensSummaries[5]:
  expected {'LensName': 'Financial Services Industry Lens', 'LensArn': 'arn:aws:wellarchitected::aws:lens/financialservices', 'Description': 'The Financial Services Industry Lens identifies best practices for security, data privacy, and resiliency that are intended to address the requirements of financial institutions ...', 'LensVersion': '2024-06-27', 'Owner': 'AWS', 'LensStatus': 'PUBLISHED', 'CreatedAt': 1719497854, 'UpdatedAt': 1719497854, 'LensType': 'AWS_OFFICIAL'}
  got      {'LensArn': 'arn:aws:wellarchitected::aws:lens/financialservices', 'LensAlias': 'financialservices', 'LensName': 'Financial Services Industry Lens', 'LensType': 'AWS_OFFICIAL', 'Description': 'Best practices for Financial Services Industry workload', 'CreatedAt': 1736899200, 'UpdatedAt': 1736899200, 'LensVersion': '2025-01-15', 'Owner': 'AWS', 'LensStatus': 'PUBLISHED'}

$.LensSummaries[6]:
  expected {'LensName': 'Generative AI Lens', 'LensArn': 'arn:aws:wellarchitected::aws:lens/genai', 'Description': 'Best practices for developing generative AI workloads on AWS', 'LensVersion': '2025-04-17', 'Owner': 'AWS', 'LensStatus': 'PUBLISHED', 'CreatedAt': 1744825668, 'UpdatedAt': 1744825668, 'LensType': 'AWS_OFFICIAL'}
  got      {'LensArn': 'arn:aws:wellarchitected::aws:lens/games', 'LensAlias': 'games', 'LensName': 'Games Industry Lens', 'LensType': 'AWS_OFFICIAL', 'Description': 'Best practices for Games Industry workload', 'CreatedAt': 1736899200, 'UpdatedAt': 1736899200, 'LensVersion': '2025-01-15', 'Owner': 'AWS', 'LensStatus': 'PUBLISHED'}

The placeholder values are structural, not per-run: '2025-01-15' is the catalog's single authored-content revision and 1736899200 is 2025-01-15T00:00:00Z, repeated identically across every affected row. The fixed text of the short description is 'Best practices for ' + <subject> + ' workload', with the subject taken from the row's LensName; AWS instead publishes that lens's own description text (a short form for some lenses, a full paragraph for others).

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the wire corpus (trace set simparity-wire-aws-v1).
2. Fixture wellarchitected-catalog-list-lenses, step task#1: GET /lenses (ListLenses) with no filters, signed for the fixture's Region.
3. Compare the LensSummaries list element by element against the recorded AWS response: entries 0-4 match; entries 5-15 diverge.
4. Observe that the diverging entries all report LensVersion '2025-01-15' with CreatedAt = UpdatedAt = 1736899200 and a 'Best practices for <subject> workload' description, where AWS reports each lens's own version and instants (financialservices '2024-06-27' / 1719497854; genai '2025-04-17' / 1744825668) and its own published description, and that the lens at index 6 is the Games Industry Lens where AWS serves the Generative AI Lens.
