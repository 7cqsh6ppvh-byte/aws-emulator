Issue-Source: trace-sweep-divergence
Issue-Trace: redshift-aqua-configuration-modify-transition
Issue-Step: task#3
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: redshift-aqua-configuration-modify-transition redshift-create-cluster-lifecycle redshift-catalog-describe-event-categories redshift-catalog-describe-reserved-node-offerings
Issue-Shape-Id: com.amazonaws.redshift#RedshiftServiceVersion20121201
Issue-Key: redshift|DescribeClusters|2xx->2xx|$.DescribeClustersResponse.DescribeClustersResult.Clusters.Cluster.Endpoint.Port
Issue-Key: redshift|DescribeEventCategories|2xx->2xx|$.DescribeEventCategoriesResponse.DescribeEventCategoriesResult.EventCategoriesMapList.EventCategoriesMap[*]
Issue-Key: redshift|DescribeReservedNodeOfferings|2xx->2xx|$.DescribeReservedNodeOfferingsResponse.DescribeReservedNodeOfferingsResult.ReservedNodeOfferings.ReservedNodeOffering[*]
Issue-Commit: 43ef65f94d27c4529a809fb5ae9571d4ae45a0aa

# redshift read paths publish emulator-synthesized values: cluster Endpoint.Port, the event catalog and the reserved-node offering catalog all diverge from AWS

> _Note: this issue was identified against the code base at commit `43ef65f94d27c4529a809fb5ae9571d4ae45a0aa`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeClusters

## Description
Three net-new root causes on the Redshift provisioned control plane, all of the same shape: a read reports a value the emulator SYNTHESIZED (from its own listener, its own reworded event text, its own price model) instead of the value Amazon Redshift publishes. All three steps answer HTTP 200, so a client sees a well-formed, authoritative-looking response carrying the wrong payload.

=== Cause 1 of 3: Cluster.Endpoint.Port is the emulator's ephemeral listener port, not the cluster's configured Redshift port ===

AWS: Smithy (com.amazonaws.redshift): Cluster$Endpoint -> Endpoint{Address: String "The DNS address of the Cluster", Port: Integer "The port that the database engine is listening on", VpcEndpoints}. CreateClusterMessage$Port is documented as "The port number on which the cluster accepts incoming connections ... Default: 5439", with valid ranges per node family (RA3/RG: 5431-5455 or 8191-8215; DC2: 1150-65535). The port a cluster publishes is therefore a REQUEST-DERIVED, modelled configuration value: the port CreateCluster/ModifyCluster asked for, or the documented default 5439 when the request named none. It is stable across reads and across runs, and it is the value DescribeClusters, the create/modify envelopes and CloudFormation's Fn::GetAtt <Cluster>.Endpoint.Port must all agree on.

Emulator: for a cluster created without an explicit Port, DescribeClusters reports $.DescribeClustersResponse.DescribeClustersResult.Clusters.Cluster.Endpoint.Port = 39463 where the recording has 5439 — i.e. whatever ephemeral port the core bound for that cluster's listener, a value outside every documented Redshift port range and different on every run. The same wrong port is reported by the AQUA modify transition's reads (task#3, task#5) and by the create-cluster lifecycle read (task#2), so it is the one shared endpoint derivation, not one read.

Why: anything that builds a JDBC/ODBC/psql connection string, records a warehouse's port in configuration, opens an ingress rule for the cluster's port, or round-trips a requested Port through DescribeClusters gets a value that is neither the port it asked for nor the documented default, and that changes every run.

Fix: the shared cluster-endpoint derivation in the Redshift crate's state (crate::state::cluster_endpoint / attach_cluster_endpoint, re-exported through src/state.rs and used by the create, modify and describe projections). The published Endpoint.Port must be the cluster's CONFIGURED port (CreateCluster$Port, defaulting to 5439) and must not be rewritten to whatever port the emulator's own listener was bound to; if the endpoint must stay dialable, the served listener has to be reached on (or mapped to) the published port instead.

Related, NOT covering: open behavioral issue 20261121T203056Z-cloudformation-iam-redshift-an-available-cluster-publishes-the.md describes this same port derivation, and 20261128T090000Z-redshift-the-cluster-endpoint-publishes-a-port-the-core-does-not-bind.md describes the opposite state of it. Neither carries this WIRE fixture step, so neither gates a re-replay of it; this cause is filed so the fixture binding exists.

=== Cause 2 of 3: DescribeEventCategories publishes a reworded, incomplete event catalog ===

AWS: Smithy: DescribeEventCategories -> EventCategoriesMessage{EventCategoriesMapList: list<EventCategoriesMap>}; EventCategoriesMap{SourceType, Events: list<EventInfoMap>}; EventInfoMap{EventId, EventCategories, EventDescription "The description of an Amazon Redshift event", Severity "Values: ERROR, INFO"}. The model fixes the shape but not the catalog's contents, so for the contents this is recorded behavior only: the recording shows one EventCategoriesMap per source type, each listing the events Amazon Redshift publishes for that type with the EXACT published description template — e.g. for SourceType 'cluster', EventId REDSHIFT-EVENT-2000 / INFO / category 'management' / "Cluster <cluster name> created at <time in UTC>.", REDSHIFT-EVENT-2001 "Cluster <cluster name> deleted at <time in UTC>.", REDSHIFT-EVENT-3015 / category 'pending' / "We have scheduled a reboot for your cluster <cluster name> for maintenance between <start time in UTC> and <end time in UTC>. Your cluster won't be accessible during this time. We recommend that you plan for the outage to avoid any setbacks.", REDSHIFT-EVENT-3016 / 'monitoring' / "Amazon Redshift will reboot cluster '<cluster name>' now.", REDSHIFT-EVENT-3000 "Cluster <cluster name> rebooted at <time in UTC>.", REDSHIFT-EVENT-3014 "Amazon Redshift rebooted cluster <cluster name> at <time in UTC>.", REDSHIFT-EVENT-3001 "Cluster <cluster name> node replaced at <time in UTC>. Cluster operating normally.", REDSHIFT-EVENT-4000 / 'security' / "Master credentials updated for cluster <cluster name> at <time in UTC>.", REDSHIFT-EVENT-4502 / ERROR / 'security'. In these templates the fixed text is the whole sentence and the only variable parts are the angle-bracket placeholders (<cluster name>, <time in UTC>, <start time in UTC>, <end time in UTC>, <snapshot name>) — the catalog read returns TEMPLATES, so no value is substituted.

Emulator: none of the EventCategoriesMap entries the recording publishes is matched — the replay reports every expected entry, indices [0] through [5] (one per source type), as diverging at $.DescribeEventCategoriesResponse.DescribeEventCategoriesResult.EventCategoriesMapList.EventCategoriesMap[N]. The catalog served instead is the emulator's own hand-written seed (crate::state::EVENT_CATALOG in src/state/events.rs, served by src/ops/describe_event_categories.rs from store.event_catalog): it REWORDS the published descriptions ("Your Amazon Redshift cluster <cluster name> was rebooted at <time in UTC>." for REDSHIFT-EVENT-3000 instead of "Cluster <cluster name> rebooted at <time in UTC>."; "Your Amazon Redshift cluster <cluster name> has a pending maintenance update scheduled between <start time> and <end time> UTC..." for REDSHIFT-EVENT-3015 instead of the "We have scheduled a reboot for your cluster..." text) and it OMITS events AWS publishes for the cluster source type (REDSHIFT-EVENT-3016, -3014, -3001, -4000, -4502 among them).

Why: DescribeEventCategories is how a client discovers which events exist, which category/severity each is published under, and the message text it must match on. A client that renders the catalog to a user, that filters an event stream by EventId, or that validates an EventSubscription's EventCategories against the events of a source type sees a catalog that neither matches AWS's event ids nor its message text, so event-driven automation built against the emulator does not work against AWS.

Fix: the seeded catalog crate::state::EVENT_CATALOG / published_event_catalog in src/state/events.rs (the data, not the DescribeEventCategories handler, which is a correct pure read of it). The entries, their EventIds, categories, severities and the exact EventDescription templates must be the published Amazon Redshift catalog, and the same entries must stay the ones the event LOG (DescribeEvents) renders from, so an EventId read off an event is one the catalog publishes.

=== Cause 3 of 3: DescribeReservedNodeOfferings publishes a synthesized price catalog instead of the published offerings ===

AWS: Smithy: DescribeReservedNodeOfferings -> ReservedNodeOfferingsMessage{Marker, ReservedNodeOfferings: list<ReservedNodeOffering>}; ReservedNodeOffering{ReservedNodeOfferingId "The offering identifier", NodeType, Duration (seconds), FixedPrice, UsagePrice, CurrencyCode, OfferingType, RecurringCharges, ReservedNodeOfferingType}. The model fixes no catalog, so the contents are recorded behavior only: the recording publishes the real Amazon Redshift offering catalog — offerings for the RG/RA3 families with 3-year terms (Duration 94608000) alongside 1-year ones, under 'All Upfront', 'Partial Upfront' and 'No Upfront', each with AWS's actual FixedPrice / UsagePrice / hourly RecurringCharge for that node type and term (e.g. a 3-year 'All Upfront' rg.large offering with FixedPrice 3743.6, UsagePrice 0.0 and a 0.0 hourly recurring charge; a 3-year 'No Upfront' rg.xlarge offering with FixedPrice 0.0 and a 0.33075 hourly recurring charge), in the catalog order AWS returns them.

Emulator: every expected offering diverges — the replay reports all 60 expected entries, $.DescribeReservedNodeOfferingsResponse.DescribeReservedNodeOfferingsResult.ReservedNodeOfferings.ReservedNodeOffering[0] through [59]. The emulator serves a catalog it COMPUTES instead (crate::state::published_reserved_node_offerings in src/state/reserved_nodes.rs, read by src/ops/describe_reserved_node_offerings.rs): a cross product of 10 invented hourly node rates (NODE_TYPE_HOURLY_RATE), 2 invented term shares (RESERVED_NODE_TERMS = [(31536000, 0.70), (94608000, 0.45)]) and 3 payment options (RESERVED_NODE_OFFERING_TYPES), with ReservedNodeOfferingId derived by hashing the offering's four dimensions. So where the recording's first offering is a 3-year All-Upfront rg.large at FixedPrice 3743.6, the emulator's is a 1-year No-Upfront dc2.large at FixedPrice 0.0 with a 0.175 hourly recurring charge: the catalog's ORDER, its node-type/term/payment coverage, its prices and its offering identifiers are all the emulator's invention.

Why: this read exists so a caller can choose an offering and pass its ReservedNodeOfferingId to PurchaseReservedNodeOffering. A client that filters offerings by term or payment option, that prices a reservation, or that pins a known offering id gets a list that matches nothing in AWS; cost tooling reports fabricated prices. The individual recorded id strings and price numbers are the AWS catalog's own stable values, not per-run artifacts of the recording — but the requirement being filed here is the catalog's COMPOSITION (which node types, terms and payment options are published, in what order) and that each offering's FixedPrice / UsagePrice / RecurringCharges be the published price for that combination, rather than one derived from a rate table the emulator chose.

Fix: the seeded offering catalog in src/state/reserved_nodes.rs (published_reserved_node_offerings and the NODE_TYPE_HOURLY_RATE / RESERVED_NODE_TERMS / RESERVED_NODE_OFFERING_TYPES tables it derives offerings from), plus the matching exchange-target catalog published_exchange_reserved_node_offerings so the two stay consistent; the handler's read, paging and ReservedNodeOfferingNotFoundFault path are correct and need no change.

Traces: cause 1 — redshift-aqua-configuration-modify-transition#task#3 (also task#5 and redshift-create-cluster-lifecycle#task#2 in the same cluster); cause 2 — redshift-catalog-describe-event-categories#task#1; cause 3 — redshift-catalog-describe-reserved-node-offerings#task#1.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator (emulator_up=true, 353 steps, 347 passed, 6 mismatched, score 98.3%). All three causes answered HTTP 200 where AWS answers HTTP 200 — the status matches and the payload does not.

Cause 1 — fixture redshift-aqua-configuration-modify-transition, step task#3 (DescribeClusters), expected 200 / actual 200:
  $.DescribeClustersResponse.DescribeClustersResult.Clusters.Cluster.Endpoint.Port: value_mismatch (expected '5439', got '39463')
  Cluster members: redshift-aqua-configuration-modify-transition#task#3, redshift-aqua-configuration-modify-transition#task#5, redshift-create-cluster-lifecycle#task#2.
  Requirement: the cluster's configured port (CreateCluster$Port, default 5439). The literal 39463 is this run's listener port and 5439 appears here only as the documented default for a request that named no Port; neither literal is a requirement by itself.

Cause 2 — fixture redshift-catalog-describe-event-categories, step task#1 (DescribeEventCategories), expected 200 / actual 200:
  $.DescribeEventCategoriesResponse.DescribeEventCategoriesResult.EventCategoriesMapList.EventCategoriesMap[0]: missing (expected {'SourceType': 'cluster', 'Events': {'EventInfoMap': [{'Severity': 'INFO', 'EventId': 'REDSHIFT-EVENT-2000', 'EventDescription': 'Cluster <cluster name> created at <time in UTC>.', 'EventCategories': {'EventCategory': 'management'}}, {'Severity': 'INFO', 'EventId': 'REDSHIFT-EVENT-2001', 'EventDescription': 'Cluster <cluster name> deleted at <time in UTC>.', 'EventCategories': {'EventCategory': 'management'}}, {'Severity': 'INFO', 'EventId': 'REDSHIFT-EVENT-3015', 'EventDescription': "We have scheduled a reboot for your cluster <cluster name> for maintenance between <start time in UTC> and <end time in UTC>. Your cluster won't be accessible during this time. We recommend that you plan for the outage to avoid any setbacks.", 'EventCategories': {'EventCategory': 'pending'}}, {'Severity': 'INFO', 'EventId': 'REDSHIFT-EVENT-3016', 'EventDescription': "Amazon Redshift will reboot cluster '<cluster name>' now.", 'EventCategories': {'EventCategory': 'monitoring'}}, {'Severity': 'INFO', 'EventId': 'REDSHIFT-EVENT-3000', 'EventDescription': 'Cluster <cluster name> rebooted at <time in UTC>.', ...}, {'Severity': 'INFO', 'EventId': 'REDSHIFT-EVENT-3014', 'EventDescription': 'Amazon Redshift rebooted cluster <cluster name> at <time in UTC>.', ...}, {'Severity': 'INFO', 'EventId': 'REDSHIFT-EVENT-3001', 'EventDescription': 'Cluster <cluster name> node replaced at <time in UTC>. Cluster operating normally.', ...}, {'Severity': 'INFO', 'EventId': 'REDSHIFT-EVENT-4000', 'EventDescription': 'Master credentials updated for cluster <cluster name> at <time in UTC>.', 'EventCategories': {'EventCategory': 'security'}}, {'Severity': 'ERROR', 'EventId': 'REDSHIFT-EVENT-4502', ...}]}})
  The divergence spans EventCategoriesMap[0] through [5] — every source type the catalog publishes.
  Requirement: the EventId / EventCategories / Severity / EventDescription of each published event. In each EventDescription the entire sentence is fixed text; only the <...> placeholders vary, and the catalog read substitutes nothing into them.

Cause 3 — fixture redshift-catalog-describe-reserved-node-offerings, step task#1 (DescribeReservedNodeOfferings), expected 200 / actual 200:
  $...ReservedNodeOfferings.ReservedNodeOffering[0]: expected {'Duration': '94608000', 'UsagePrice': '0.0', 'OfferingType': 'All Upfront', 'ReservedNodeOfferingType': 'Regular', 'RecurringCharges': {'RecurringCharge': {'RecurringChargeFrequency': 'Hourly', 'RecurringChargeAmount': '0.0'}}, 'NodeType': 'rg.large', 'CurrencyCode': 'USD', 'FixedPrice': '3743.6'}, got {'NodeType': 'dc2.large', 'Duration': '31536000', 'FixedPrice': '0.0', 'UsagePrice': '0.0', 'CurrencyCode': 'USD', 'OfferingType': 'No Upfront', 'RecurringCharges': {'RecurringCharge': {'RecurringChargeAmount': '0.175', 'RecurringChargeFrequency': 'Hourly'}}, 'ReservedNodeOfferingType': 'Regular'}
  $...ReservedNodeOffering[1]: expected a 3-year (94608000) 'No Upfront' rg.xlarge offering with FixedPrice 0.0 and hourly RecurringChargeAmount 0.33075, got a 1-year 'Partial Upfront' dc2.large offering with FixedPrice 766.5 and hourly RecurringChargeAmount 0.088.
  The divergence spans ReservedNodeOffering[0] through [59] — the whole catalog.
  Requirement: which (NodeType, Duration, OfferingType) offerings are published and in what order, and each offering's FixedPrice / UsagePrice / CurrencyCode / RecurringCharges. The emulator's 0.175 = 0.25 x 0.70 shows the prices are computed from its own invented rate table.

Not filed from this replay (deliberately): fixture redshift-redshift-idc-application-lifecycle#task#3 (CreateRedshiftIdcApplication) diverges on $.ErrorResponse.Error.Message only in the embedded 'Request ID: <uuid>', a per-run value; status 403, error code and the rest of the message text match.

## Steps to Reproduce
Cause 1 (DescribeClusters Endpoint.Port):
1. CreateCluster with a single-node cluster and NO Port parameter (as fixture redshift-create-cluster-lifecycle and redshift-aqua-configuration-modify-transition do).
2. Poll DescribeClusters(ClusterIdentifier=<id>) until ClusterStatus == 'available' (and again after ModifyClusterAquaConfiguration / ModifyCluster, as fixture steps task#3 and task#5 do).
3. Read Clusters[0].Endpoint.Port: it is the emulator's ephemeral listener port (39463 in this run) instead of the documented default 5439.
4. Repeat with CreateCluster Port set explicitly (e.g. 5439 or 8191): the published port still does not echo the requested one.
5. Re-replay redshift-aqua-configuration-modify-transition#task#3 (and task#5, redshift-create-cluster-lifecycle#task#2) to confirm.

Cause 2 (DescribeEventCategories):
1. Call DescribeEventCategories with no SourceType.
2. Compare EventCategoriesMapList against Amazon Redshift's published event catalog: the cluster entry is missing REDSHIFT-EVENT-3016, -3014, -3001, -4000 and -4502, and the descriptions of the events that are present are reworded (REDSHIFT-EVENT-3000, -3015).
3. Also call it with SourceType='cluster' — the filtered read serves the same diverging entries.
4. Re-replay redshift-catalog-describe-event-categories#task#1 to confirm.

Cause 3 (DescribeReservedNodeOfferings):
1. Call DescribeReservedNodeOfferings with no ReservedNodeOfferingId (and MaxRecords large enough for the whole catalog).
2. Compare ReservedNodeOfferings against the published catalog: the first entries are 1-year dc2.large offerings priced off the emulator's own rate table instead of the published 3-year rg.large/rg.xlarge offerings, and no published (NodeType, Duration, OfferingType) offering carries AWS's FixedPrice / RecurringCharges.
3. Take any ReservedNodeOfferingId from the recording and pass it to DescribeReservedNodeOfferings: it is refused with ReservedNodeOfferingNotFoundFault because the emulator hashes its own ids.
4. Re-replay redshift-catalog-describe-reserved-node-offerings#task#1 to confirm.
