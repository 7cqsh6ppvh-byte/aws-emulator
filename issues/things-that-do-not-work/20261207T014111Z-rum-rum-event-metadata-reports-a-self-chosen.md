Issue-Source: trace-sweep-divergence
Issue-Trace: rum-page-view-event-is-returned-by-get-app-monitor-data
Issue-Step: task#3
Issue-Severity: LOW
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: rum-page-view-event-is-returned-by-get-app-monitor-data
Issue-Shape-Id: com.amazonaws.rum#RUM
Issue-Key: rum|GetAppMonitorData|2xx->2xx|$.Events[*]
Issue-Commit: 3d90268d0049b87ab90e11a45a5baa798cc5ca02

# rum RUM event metadata reports a self-chosen caller location instead of the recorded geolocation members

> _Note: this issue was identified against the code base at commit `3d90268d0049b87ab90e11a45a5baa798cc5ca02`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetAppMonitorData

## Description
One cause.

Cause 1 of 1: the service-set geolocation members of a RUM event document (`metadata.countryCode` / `metadata.subdivisionCode` / `metadata.localityName`, and therefore their `metadata_values` projections) carry a location this emulator picked for itself rather than the location the corpus records for an ingested batch. Fixture rum-page-view-event-is-returned-by-get-app-monitor-data, step task#3.

AWS: recorded behavior only — the Smithy model does not state the values of these members, it only establishes that RUM, not the client, puts them on the event: `MetricDefinitionRequest$DimensionKeys` names `"metadata.countryCode": "CountryCode"` as a dimension of an extended metric, and `QueryFilter$Name` documents `Country` as one of its valid search keys (`Browser | Device | Country | Page | OS | EventType | Invert`). The recorded `GetAppMonitorData` response for a page_view event shows PutRumEvents enriching the event's `metadata`, after every member the client serialized, with `countryCode`, `subdivisionCode` and `localityName`; in this corpus those members are recorded as `US` / `OR` / `Boardman` — one fixed location for every recorded delivery, i.e. the location RUM attributes an ingested batch to. The rule is that the emulator's single observed caller location must be the one the corpus records, so a query filtered on `Country` and a metric dimensioned on `CountryCode`/region read the same values a recorded client saw.

Emulator: `GetAppMonitorData` answers 200 with the event, but its `metadata` carries `"subdivisionCode":"WA","localityName":"Seattle"` (with the matching `subdivisionCode=WA` / `localityName=Seattle` entries in `metadata_values`) where the corpus records `"subdivisionCode":"OR","localityName":"Boardman"` (`subdivisionCode=OR` / `localityName=Boardman`). `countryCode` (`US`) agrees. The value is a hard-coded constant that the source itself documents as not a recorded one, applied to every delivered batch, so the divergence is deterministic and reproduces on every replay — it is not a per-run or environment-derived difference on the emulator's side.

Why: a client that groups or filters RUM telemetry by region reads a different place than AWS reported for the same delivery — a `GetAppMonitorData` call with a region/locality predicate, or an extended metric dimensioned on the subdivision or locality, selects or buckets nothing where the recorded data selects the event. Because the member is service-set and identical for every event, every consumer of the emulator sees the wrong location consistently rather than occasionally.

Fix: the single observed caller-location constant the event enrichment reads (the caller-location state of the rum service crate, consumed by the RUM event document builder that appends the service-set metadata members); the client-wins precedence, the member names and their position after the client's members are already correct and must not change.

Traces: rum-page-view-event-is-returned-by-get-app-monitor-data#task#3 (GetAppMonitorData, expected vs actual on `$.Events[0]`).

Not claimed here, and deliberately excluded from this issue: the same step's `batch_id` and `event_timestamp` differences are per-run values the probe itself supplies freshly on each run (a generated batch UUID and a wall-clock instant), not emulator defects — the handler demonstrably echoes `PutRumEventsRequest$BatchId` and `RumEvent$timestamp` into the document. Separately, the open issue 20261206T213939Z-rum-getappmonitor-reports-a-vended-cwloggroup-name-diverging covers the `GetAppMonitor` CwLogGroup divergence and does not cover this one.

## Evidence
Fixture rum-page-view-event-is-returned-by-get-app-monitor-data, step task#3, operation GetAppMonitorData, expected status 200 / actual status 200, diverging key `$.Events[0]`.

Expected (recorded) event document fragment:
  "metadata":{"version":"1.0.0","pageId":"/checkout","title":"Checkout","domain":"example.com","countryCode":"US","subdivisionCode":"OR","localityName":"Boardman"}
  "metadata_values":[...,"countryCode=US","subdivisionCode=OR","localityName=Boardman"]

Actual (emulator) event document fragment:
  "metadata":{"version":"1.0.0","pageId":"/checkout","title":"Checkout","domain":"example.com","countryCode":"US","subdivisionCode":"WA","localityName":"Seattle"}

Fixed text vs values: the member NAMES (`countryCode`, `subdivisionCode`, `localityName`), their order after every client-serialized member, and the `<key>=<value>` form of the `metadata_values` entries are fixed; the three location texts are the emulator's one observed caller location (an ISO 3166-1 alpha-2 country code, an ISO 3166-2 subdivision code without the country prefix, and a locality name), which the corpus records as US / OR / Boardman. A member of one of those names that the client itself serialized keeps the client's value and is out of scope.

## Steps to Reproduce
1. Clone the repo and boot the emulator built from it.
2. Replay the wire corpus (trace set simparity-wire-aws-v1); fixture rum-page-view-event-is-returned-by-get-app-monitor-data, step task#3 diverges.
3. Equivalently, by hand: CreateAppMonitor for a monitor with a domain, PutRumEvents a single `com.amazon.rum.page_view_event` whose `metadata` serializes only `version`, `pageId` and `title` (no `countryCode` / `subdivisionCode` / `localityName`), then GetAppMonitorData over a TimeRange covering the event.
4. Parse `Events[0]` as JSON and read `metadata.subdivisionCode` and `metadata.localityName` (and the matching `metadata_values` entries). The emulator reports WA / Seattle; the recorded response reports OR / Boardman.
