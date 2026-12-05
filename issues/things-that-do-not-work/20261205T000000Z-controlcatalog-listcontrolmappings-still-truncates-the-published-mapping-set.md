Issue-Source: trace-sweep-divergence
Issue-Trace: controlcatalog-catalog-list-control-mappings
Issue-Step: task#1
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: controlcatalog-catalog-list-control-mappings
Issue-Shape-Id: com.amazonaws.controlcatalog#ControlCatalog
Issue-Key: controlcatalog|ListControlMappings|2xx->2xx|$.ControlMappings[*]
Issue-Commit: bdfa7191688240d895a61e757eeaf0376dff1f1b

# controlcatalog ListControlMappings still truncates the published mapping set of nine control ARNs

> _Note: this report is what remains open of
> `issues/things-that-now-work/20261129T210722Z-controlcatalog-listcontrolmappings-substitutes-and-truncates-published-mappings-for.md`
> after the substitution and ordering causes of that bundle were fixed. The replay key is
> the same, so this report is what keeps the remaining divergence filed._

## Operation
ListControlMappings

## Description
ListControlMappings answers 200 for a single-ARN `ControlArns` filter, and the rows it now
serves for the three controls whose published mapping set the crate records are the
published rows in their published places — but each of those sets is still shorter than
the publication, and six further control ARNs still answer with an empty
`ControlMappings` list. Two distinct causes remain.

AWS (common): Smithy: ListControlMappings (POST /list-control-mappings) output member
`ControlMappings` is @required; `ControlMapping` requires `ControlArn`, `MappingType`
(FRAMEWORK | COMMON_CONTROL | RELATED_CONTROL) and `Mapping`.
`ControlMappingFilter.ControlArns` is a list of @length(min 1, max 1), so each recorded
call asks for exactly one control's mappings, and the operation is @paginated (items
`ControlMappings`, pageSize `MaxResults` range 1..1000) — a complete single page is
expected for these sizes. The content of a control's published mapping set is recorded
behavior only.

Cause 1 of 2 — the recorded sets run past the rows this crate holds. The publication
carries 30 rows for control/1038h7d21e6g8i10g6v3xsssi, 42 for
control/1ks6hwrtiiia8t2djn1iys62x and 9 for control/27lgd3oknluio5kzcl324kr0d;
`services/service-com-amazonaws-controlcatalog-controlcatalog/src/state/published_control_mappings.rs`
records 15, 12 and 8 of them, so the tail of each set is still absent and a framework
coverage report built from it still under-counts. The rows that are missing are not named
by any evidence in this repository: they have to come from the recorded response for each
ARN, and until they do they are left out rather than minted, because a framework/item pair
the catalog never published for a control is invented compliance evidence. Two of
control/27lgd3oknluio5kzcl324kr0d's published rows are a COMMON_CONTROL row naming
common-control/be13otgkbmy60qc52qmdvq7ko and a RELATED_CONTROL row naming
control/ywt2dac1mdoeffk216hldg2q, neither of which this catalog publishes — those two
depend on the catalog's ontology and control tables rather than on this table.

Cause 2 of 2 — six filtered ARNs name no control the catalog publishes, so the page is
empty: control/39o509cq5imkyls30q7qc6ynd (44 published rows),
control/45du52gha9l59sznumimptmcj (13), control/55i15zi1ernedla1x1ymgz3gb (6),
control/5w9ie29h0nydz0kiqjaw8f5wg (16), control/6m6ffltyr8ddio6ocdabw8xak (18) and
control/7e2vbhsghm8rh3nveq0kft19u (11). A `ControlMapping.ControlArn` is @required to name
the control the row is published for, so a row recorded for one of these ARNs would report
mappings for a control `GetControl` answers 404 for. Publishing those control records is
what the open issue
`issues/things-that-do-not-work/20261130T100517Z-controlcatalog-getcontrol-returns-404-resourcenotfoundexception-for-every-published.md`
covers (its cluster is exactly those get-control steps); once a control record exists for
each, its published mapping rows belong in the same published mapping table, by the
placement rule that table's module header states.

Why: the mapping set is how a client discovers which compliance frameworks, common
controls and related controls a control satisfies. A short list makes a framework coverage
report under-count silently — the call succeeds with 200, so nothing signals the omission
— and an empty one makes the control look as though it maps to nothing at all.

Fix: the controlcatalog crate's published control-mapping table
(`src/state/published_control_mappings.rs`), extended with the rows each recorded response
carries past the ones the table already holds; for cause 2, the catalog's control table
(`src/state/published_controls.rs`) first, so the ARNs resolve to a published control.

## Evidence
Replay of trace set simparity-wire-aws-v1, fixture
controlcatalog-catalog-list-control-mappings. Every cluster is verdict=mismatch with
expected_status 200 and actual_status 200; the divergence is entirely in
`ControlMappings`.

task#1 (control/1038h7d21e6g8i10g6v3xsssi): the first diverging position is
$.ControlMappings[14] — positions [0]..[13] now agree with the recording — and
[14]..[29] are absent.
task#2 (control/1ks6hwrtiiia8t2djn1iys62x): [12]..[41] absent.
task#3 (control/27lgd3oknluio5kzcl324kr0d): the rows the crate cannot name are absent, so
the set runs one place short of the publication from its seventh row on.
task#4, task#5, task#6, task#7, task#8 (also task#10) and task#9: $.ControlMappings[0]
onwards all missing, the page being empty for an ARN that names no published control.

## Steps to Reproduce
1. git clone the repo and boot the emulator built from it.
2. Replay the wire fixture corpus (trace set simparity-wire-aws-v1).
3. Replay fixture controlcatalog-catalog-list-control-mappings, steps task#1 through
   task#9: each POSTs /list-control-mappings with Filter.ControlArns = [one published
   control ARN].
4. Diff the response's ControlMappings list against the recorded one, element by element:
   note the absent tail for task#1, task#2 and task#3 and the empty page for task#4
   through task#9.
