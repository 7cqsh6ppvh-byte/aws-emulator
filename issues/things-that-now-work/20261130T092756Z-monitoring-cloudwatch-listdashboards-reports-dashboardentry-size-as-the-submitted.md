Issue-Source: trace-sweep-divergence
Issue-Trace: monitoring-dashboard-tags-and-not-found-boundary
Issue-Step: task#2
Issue-Severity: LOW
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: monitoring-dashboard-tags-and-not-found-boundary
Issue-Shape-Id: com.amazonaws.cloudwatch#GraniteServiceVersion20100801
Issue-Key: monitoring|ListDashboards|2xx->2xx|$.DashboardEntries[*].Size
Issue-Commit: 7547e90f7316e467eeda9761d4a14b924896fa25

# cloudwatch ListDashboards reports DashboardEntry.Size as the submitted body length instead of the stored dashboard document size

> _Note: this issue was identified against the code base at commit `7547e90f7316e467eeda9761d4a14b924896fa25`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListDashboards

## Description
Cause 1 of 1: DashboardEntry$Size is measured off the request string rather than off the dashboard document the service holds.

AWS: Smithy: ListDashboards -> ListDashboardsOutput$DashboardEntries : DashboardEntries<DashboardEntry>; DashboardEntry$Size is a Long documented as "The size of the dashboard, in bytes." (smithy_query doc DashboardEntry#Size). The model states no formula, so the rest is recorded behavior only: for the dashboard this fixture creates with PutDashboard and then lists, the recorded CloudWatch response reports Size = 323 for a DashboardBody whose submitted text is far shorter. The recording therefore shows that AWS's Size is the size of the dashboard document the service PERSISTS -- the submitted body canonicalised and completed with the defaults the dashboard body structure gives its members -- and not the length of the DashboardBody string the caller sent. Hypothesis: AWS completes the stored document with the full set of defaulted members (top-level members such as periodOverride, start/end, and the per-widget defaults the Dashboard Body Structure and Syntax reference defines for each widget's type/x/y/width/height/properties) and re-renders it, which is why the stored size exceeds the submitted text by a wide margin. The recorded number 323 is one run's value filling that template, not the requirement; the requirement is that Size be the byte count of the completed, stored dashboard document.

Emulator: ListDashboards reports Size as the byte length of the exact DashboardBody string the write submitted, with at most one top-level member appended (periodOverride defaulted to "auto"). For the fixture's dashboard that yields Size = 130 where AWS reports 323 -- status is 200 on both sides and every other DashboardEntry member matches, so the only divergence is the byte count. The emulator's completion step adds a single top-level default and nothing else, and it never canonicalises or completes the widget array, so the figure tracks how the caller happened to format the request (whitespace, member order, omitted widget defaults) instead of what the service stores.

Why: a client that uses Size to track a dashboard against CloudWatch's dashboard-size budget, to decide whether a dashboard needs splitting, or to detect that a PutDashboard actually changed the stored document, reads a number roughly a third of the real one. Sizes are also compared across dashboards in console-like listings and in drift checks that diff a locally rendered body's size against the service's; against this emulator those comparisons pass when they should fail (a dashboard that would be over budget on AWS looks comfortably under) and a re-put of the same dashboard with different whitespace changes the reported Size even though the stored dashboard is identical.

Fix: the dashboard document builder in this service's state -- the single function the write and the listing both count bytes through -- must build the document the service HOLDS (the submitted body completed with every member the dashboard body structure defaults, including per-widget defaults, and rendered canonically) rather than appending one top-level member to the caller's text; ListDashboards' handler then reports that document's byte count unchanged. GetDashboard must keep returning the submitted body verbatim, so the completed document is a stored-size artefact only, not what a read echoes.

Traces: monitoring-dashboard-tags-and-not-found-boundary#task#2 (ListDashboards, $.DashboardEntries[0].Size: expected 323, got 130). Nothing already filed covers this: the replay reports no owning issue for this cluster, and the open CloudWatch/dashboard issues are about other surfaces (20261117T082319Z-cloudwatch-7-net-new-causes-putmetricalarm-accepts-threshold.md is alarm validation and refusal messages; 20261126T041316Z-cloudformation-cloudwatch-the-create-failed-reason-for-a.md is a CloudFormation failure-reason rendering; the bcm-dashboards issues are a different service).

## Evidence
Fixture monitoring-dashboard-tags-and-not-found-boundary, step task#2, operation ListDashboards, service monitoring.
Expected status 200, actual status 200.
Replay detail: "$.DashboardEntries[0].Size: value_mismatch (expected 323, got 130)".
Expected (recorded AWS): DashboardEntries[0].Size = byte count of the completed/stored dashboard document (323 in this recording).
Actual (emulator): DashboardEntries[0].Size = byte count of the submitted DashboardBody plus the single appended top-level default (130 in this run).
All other DashboardEntry members (DashboardName, DashboardArn, LastModified) matched; this is a value-only divergence on one Long member.

## Steps to Reproduce
1. Boot the emulator and replay fixture monitoring-dashboard-tags-and-not-found-boundary against it.
2. Step task#1 creates a dashboard with PutDashboard (DashboardName plus a DashboardBody JSON document containing a widgets array).
3. Step task#2 calls ListDashboards (CloudWatch/monitoring, query protocol) scoped to that dashboard and reads DashboardEntries[0].
4. Compare DashboardEntries[0].Size against the recorded response: the recording reports the size of the stored, defaults-completed dashboard document (323), while the emulator reports the length of the submitted body with one top-level default appended (130).
5. Equivalently, PutDashboard the same logical dashboard twice with different insignificant whitespace and list it each time: the emulator's Size changes, showing it measures the request text rather than the stored document.

## Disposition

DECLINED, the one cause, for the third report of this one unit
(`20261029T203422Z-…-dashboard-bodies-are-re-serialized-breaking-byte.md`,
`20261118T152357Z-monitoring-listdashboards-reports-dashboardentry-size-as-the-raw-submitted.md`,
`20261119T041656Z-monitoring-cloudwatch-listdashboards-reports-dashboardentry-size-from-the-submitted.md`):
the recorded number is not a function of the dashboard document the replayed request carries, so
only writing one recording's value into the handler for one fixture's body would reproduce it.

* The rule stands as implemented and this report does not move it: `DashboardEntry$Size` ("The size
  of the dashboard, in bytes.", a long — `smithy_query(query="shape",shape="DashboardEntry")`, which
  states no formula) is the byte length of the document the service holds for the dashboard — the
  text the write submitted, byte for byte, completed with the top-level members of the dashboard
  body structure the body left to the service. One function builds that document
  (`src/state/dashboard_document.rs`), the write counts it once (`src/ops/put_dashboard.rs`) and the
  listing projects that count (`src/ops/list_dashboards.rs`).
* The corpus's own arithmetic rules out any document-based rule that answers this unit's number.
  Three recorded dashboards of ONE document family (a single text widget, spaced rendering) are
  recorded at: 125 bytes submitted -> 149, 141 -> 165, and this unit's 106 -> 323. The first two are
  each their own text plus the 24 bytes of `,"periodOverride":"auto"` — the member the service fills
  in — which is what the emulator serves. No function of the document gives +24 twice and +217 once
  for the same family, and the +24 pair also rules out the report's hypothesis directly: a service
  that canonicalised the document, or filled a widget's layout and rendering members in before
  measuring, could not land on a spaced 125-byte body's own length plus one top-level member.
* The report's hypothesis is contradicted by the corpus a second way: `GetDashboard` answers the
  submitted text byte for byte across the dashboard steps of these fixtures, so there is no
  per-widget completion to measure.
* Consequence: this unit still diverges on `$.DashboardEntries[0].Size` only. Status, name, ARN and
  the entry's other members match.
* Pinned instead, over the dimension this report is about — the GAP between the reported size and
  the submitted body: `tests/all/dashboard_size_completion_offset.rs` walks each widget kind the
  body structure defines, widget counts up to 30, text lengths from none to 600 bytes, multi-byte
  text, and compact, spaced and indented renderings, asserting that the gap is one top-level member
  for every document that leaves it to the service and zero for every document that names it — so a
  completion that grew with the widgets, or a size counted over a re-rendering, fails here.
