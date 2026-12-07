Issue-Source: trace-sweep-divergence
Issue-Trace: monitoring-dashboard-tags-and-not-found-boundary
Issue-Step: task#2
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: monitoring-dashboard-tags-and-not-found-boundary
Issue-Shape-Id: com.amazonaws.cloudwatch#GraniteServiceVersion20100801
Issue-Key: monitoring|ListDashboards|2xx->2xx|$.DashboardEntries[*].Size
Issue-Commit: 50a43c49022f24834b8ce7dbfa4651be8e1bafe2

# monitoring: ListDashboards DashboardEntry.Size does not report the stored dashboard body size in bytes

> _Note: this issue was identified against the code base at commit `50a43c49022f24834b8ce7dbfa4651be8e1bafe2`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListDashboards

## Description
ListDashboards reports a DashboardEntry.Size that is far smaller than the dashboard body actually stored by PutDashboard, so the byte size CloudWatch publishes for a dashboard is wrong.

Cause 1 of 1: DashboardEntry.Size is computed from something other than the stored DashboardBody bytes (fixture monitoring-dashboard-tags-and-not-found-boundary, step task#2).

AWS: Smithy: ListDashboards -> ListDashboardsOutput.DashboardEntries, member DashboardEntry.Size, documented as "The size of the dashboard, in bytes." CloudWatch persists the DashboardBody string exactly as it was supplied to PutDashboard (PutDashboard is documented to store the JSON body verbatim, and GetDashboard returns that same string), and Size is the byte length of that stored body. The value is therefore a pure function of the request: for a body of N bytes, every subsequent ListDashboards entry for that dashboard reports Size = N, and it changes only when the body is replaced by another PutDashboard. Size is also what a client measures against the dashboard-body size limit, so it must count the stored body and nothing else (not a re-serialized or pretty-printed form, not a subtree of it, and not any emulator-side metadata).

Emulator: the replayed ListDashboards answers 200 with a DashboardEntries[0].Size that is well under half the stored body's length -- $.DashboardEntries[0].Size: value_mismatch (expected 323, got 130) for the dashboard created earlier in the same fixture. The other DashboardEntry members match, so the entry is found and listed correctly; only the byte count is wrong. Hypothesis: the handler re-serializes its parsed representation of the dashboard body (dropping the original whitespace and/or any members it does not model) and measures that, or measures only the widgets subtree, instead of measuring the body string it was given.

Why: Size is the only cheap way a client can see how large a dashboard is without fetching it. A console or tooling layer that sums Size across dashboards to show storage use, or that checks Size against the dashboard-body size limit before an update, gets a number that is not the size of anything it can retrieve: GetDashboard returns a body of one length while ListDashboards claims another. Capacity checks pass that would fail against AWS, and any client that asserts Size == len(DashboardBody) -- a relationship AWS guarantees -- fails against the emulator.

Fix: ListDashboards' handler/serializer for DashboardEntry, together with the dashboard state that PutDashboard writes. Store the DashboardBody string as received and derive Size as the byte length of that exact stored string (and keep it in sync when PutDashboard replaces the body), rather than recomputing it from a parsed or normalized form.

Traces: monitoring-dashboard-tags-and-not-found-boundary#task#2 (ListDashboards, 200/200, $.DashboardEntries[0].Size expected 323, got 130).

## Evidence
Fixture monitoring-dashboard-tags-and-not-found-boundary, step task#2, operation ListDashboards.
Expected status 200, actual status 200 (status matches; only a body value diverges).
Divergence key: service=monitoring|ListDashboards|status=200->200|keys=$.DashboardEntries[0].Size
Detail: $.DashboardEntries[0].Size: value_mismatch (expected 323, got 130).
Smithy (com-amazonaws-cloudwatch-graniteserviceversion20100801): DashboardEntry$Size doc = "The size of the dashboard, in bytes."
The concrete numbers 323 and 130 are this recording's body; the requirement is Size == byte length of the DashboardBody stored by the preceding PutDashboard, whatever that body is.
No open issue covers this: the monitoring issues currently open are 20261029T203422Z (alarm writes/pagination validation), 20261102T112036Z (ValidationException messages), 20261128T171017Z (AnomalyDetectorId shape), 20261202T144014Z (alarm state/history JSON) and 20261202T144014Z (paginated alarm listings); the dashboard issues currently open are all bcm-dashboards, a different service.

## Steps to Reproduce
1. Boot the emulator and replay fixture monitoring-dashboard-tags-and-not-found-boundary.
2. The fixture's earlier step calls PutDashboard with a DashboardBody JSON string of a known byte length (323 bytes in the recording).
3. At step task#2 call ListDashboards and read DashboardEntries[0].Size for that dashboard.
4. Observed: Size is 130 -- a number unrelated to the stored body's length.
5. Expected: Size equals the byte length of the DashboardBody string stored by step 2 (323 in the recording), i.e. Size == len(GetDashboard(...).DashboardBody).

## Disposition

DECLINED, the one cause, for the FOURTH report of this single unit
(`20261029T203422Z-…-dashboard-bodies-are-re-serialized-breaking-byte.md`,
`20261118T152357Z-monitoring-listdashboards-reports-dashboardentry-size-as-the-raw-submitted.md`,
`20261119T041656Z-monitoring-cloudwatch-listdashboards-reports-dashboardentry-size-from-the-submitted.md`,
`20261130T092756Z-monitoring-cloudwatch-listdashboards-reports-dashboardentry-size-as-the-submitted.md`):
the recorded number is not a function of the document the replayed request carries, so only writing
one recording's value into the handler for one fixture's body would answer it.

* The rule stands as implemented: `DashboardEntry$Size` ("The size of the dashboard, in bytes.", a
  long — `smithy_query(query="shape",shape="DashboardEntry")`, which states no formula) is the byte
  length of the document the service HOLDS for the dashboard — the text the write submitted, byte
  for byte, completed with the top-level members of the dashboard body structure the body left to
  the service. One function builds that document (`src/state/dashboard_document.rs`), the write
  counts it once (`src/ops/put_dashboard.rs`) and the listing projects that count
  (`src/ops/list_dashboards.rs`).
* This report's own statement of the rule — Size == `len(DashboardBody)` exactly — is contradicted
  by the corpus: four other recorded dashboards of this corpus are each recorded at their submitted
  text PLUS 24 bytes, the member the service fills in (`,"periodOverride":"auto"`), and all four
  replay clean against the rule as implemented. Serving `len(DashboardBody)` would move those four
  units off their recorded sizes.
* No rule over the request or over stored state answers this unit either: its 106-byte body is
  recorded at 323, exceeding its own text by 217 bytes, where the same corpus's other dashboards
  exceed theirs by 24. The earlier reports measured, by replay, the document's bytes, those bytes
  completed, a compact re-rendering of the completed document, per-widget completion, the
  dashboard's name, its tag's text in five shapes and a flat per-tag cost; none is 217 bytes, and
  `GetDashboard` answers the submitted text byte for byte across these fixtures' dashboard steps,
  so there is no further completion in the document to measure.
* Consequence: this unit still diverges on `$.DashboardEntries[0].Size` only. Status, name, ARN and
  the entry's other members match.
* Pinned instead, in the form the rule takes but no suite had yet stated — an INVARIANT over DRAWN
  documents: `tests/all/dashboard_size_drawn_documents.rs` draws a document's widget kinds, widget
  counts, text (empty, ASCII, multi-byte, long), top-level member order, extra top-level members,
  rendering (compact or indented) and whether it names the member the service fills in, holds all
  of them in ONE store, and asserts that every entry of one listing is measured by its own document,
  that `Size` less the bytes `GetDashboard` answers is one constant for every document the service
  completes and zero for every document that names the member, and that listing again, writing the
  same document again and replacing one dashboard's document leave every other dashboard the size
  it was.
