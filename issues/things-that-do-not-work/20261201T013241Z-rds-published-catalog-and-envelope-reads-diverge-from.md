Issue-Source: trace-sweep-divergence
Issue-Trace: rds-catalog-describe-reserved-db-instances-offerings
Issue-Step: task#1
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: rds-catalog-describe-reserved-db-instances-offerings rds-db-parameters-pagination rds-db-proxy-lifecycle rds-describe-db-instances-by-arn
Issue-Shape-Id: com.amazonaws.rds#AmazonRDSv19
Issue-Key: rds|DescribeReservedDBInstancesOfferings|2xx->2xx|$.DescribeReservedDBInstancesOfferingsResponse.DescribeReservedDBInstancesOfferingsResult.ReservedDBInstancesOfferings.ReservedDBInstancesOffering[*]
Issue-Key: rds|DescribeDBParameters|2xx->2xx|$.DescribeDBParametersResponse.DescribeDBParametersResult.Parameters.Parameter[*].Description
Issue-Key: rds|DeleteDBProxyEndpoint|2xx->2xx|$.DeleteDBProxyEndpointResponse.DeleteDBProxyEndpointResult.DBProxyEndpoint.EndpointType
Issue-Key: rds|DescribeDBInstances|4xx->4xx|$.ErrorResponse.Error.Message
Issue-Commit: a862da0840766aad2ef4f3d69b30ff1a36642539

# rds published-catalog and envelope reads diverge from AWS: synthetic reserved-offering rows, paraphrased parameter descriptions, a dropped DBProxyEndpoint member and an identifier-echoing not-found message

> _Note: this issue was identified against the code base at commit `a862da0840766aad2ef4f3d69b30ff1a36642539`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeReservedDBInstancesOfferings

## Description
Five net-new wire divergences on the RDS read path: two reference catalogs are synthesized by the emulator instead of being served as AWS publishes them, one response envelope drops a member the recording carries, and one not-found refusal rewrites the identifier the caller supplied. 5 causes in this bundle.

Cause 1 of 5: DescribeReservedDBInstancesOfferings serves locally minted offering rows instead of AWS's published offering catalog.
AWS: Smithy: DescribeReservedDBInstancesOfferings -> ReservedDBInstancesOfferingMessage$ReservedDBInstancesOfferings of ReservedDBInstancesOffering {ReservedDBInstancesOfferingId (String, 'The offering identifier'), DBInstanceClass, Duration (Integer, 'The duration of the offering in seconds'), FixedPrice (Double, 'The fixed price charged for this offering'), UsagePrice, CurrencyCode, ProductDescription ('The database engine used by the offering'), OfferingType, MultiAZ, RecurringCharges}. The offering catalog itself is reference data AWS publishes, so beyond the model this is recorded behavior: for a given ProductDescription/DBInstanceClass/OfferingType the recording shows stable, engine-specific offering identifiers and prices (e.g. for aurora-mysql/db.r5.large/'Partial Upfront'/1-year an offering with a fixed ReservedDBInstancesOfferingId, FixedPrice and an Hourly RecurringCharge belonging to that engine), and a caller may hand any returned ReservedDBInstancesOfferingId straight to PurchaseReservedDBInstancesOffering.
Emulator: every row is generated at request time. The ReservedDBInstancesOfferingId is a freshly minted value that matches no published offering, and FixedPrice / RecurringCharges.RecurringCharge.RecurringChargeAmount come from one fixed internal template that does not vary with ProductDescription at all — the same FixedPrice and RecurringChargeAmount pair is served for aurora-mysql and for mariadb, where AWS prices them differently. Every element of the ReservedDBInstancesOfferings list diverges on the replayed requests.
Why: a client that reads an offering id and purchases it is holding an id AWS never issued, so the purchase leg cannot be modelled; a client that compares or budgets on FixedPrice/UsagePrice/RecurringChargeAmount gets numbers unrelated to the engine it asked about, and an engine-by-engine price comparison returns identical prices for different engines.
Fix: the DescribeReservedDBInstancesOfferings handler's catalog source — the offerings must come from a static, per-(engine, instance class, duration, offering type) published catalog with stable offering identifiers and per-engine prices, not from a per-request generator.
Traces: rds-catalog-describe-reserved-db-instances-offerings#task#1 (also #task#2, #task#6, #task#7).

Cause 2 of 5: the same catalog offers only the 1-year term, so no 3-year offering is ever returned.
AWS: recorded behavior only — the recording shows the offerings list containing offerings with Duration 31536000 (1 year) and Duration 94608000 (3 years) for the same engine and instance class, each with its own ReservedDBInstancesOfferingId and FixedPrice; Duration is modelled as an Integer count of seconds (Smithy: ReservedDBInstancesOffering$Duration).
Emulator: every generated row carries Duration 31536000; the rows that should be the 3-year offerings are served as 1-year rows with the same templated price. A request that filters or scans for the 3-year term finds none.
Why: reserved-instance tooling that chooses a term (1-year vs 3-year) can never select or price a 3-year reservation, and a Duration-filtered request returns rows whose Duration contradicts the filter.
Fix: same component as cause 1 — the offering catalog behind DescribeReservedDBInstancesOfferings must enumerate every published term per engine/instance class, and the Duration filter must select among them.
Traces: rds-catalog-describe-reserved-db-instances-offerings#task#3 (also #task#4, #task#5).

Cause 3 of 5: DescribeDBParameters paraphrases the engine parameter descriptions AWS publishes.
AWS: Smithy: DescribeDBParameters -> DBParameterGroupDetails$Parameters of Parameter, whose Description member is 'Provides a description of the parameter'. The description text per parameter is published reference data, so this is recorded behavior only: AWS serves the engine's own documented sentence verbatim for each ParameterName, including its exact punctuation and spacing.
Emulator: serves its own paraphrase of that sentence for several parameters in the page. The divergence is in Parameter[].Description only; the parameter names, values and flags around it match.
Why: a client that surfaces or diffs parameter documentation (a console view, a drift report comparing a parameter group against the engine defaults, a doc-text assertion) sees text AWS never serves, and a paraphrase that drops part of the published sentence loses the operational caveat it carried.
Fix: the DescribeDBParameters handler's parameter catalog (the Description field of the stored per-engine-family parameter table) must carry the published description string per parameter rather than an emulator-authored summary.
Traces: rds-db-parameters-pagination#task#4.

Cause 4 of 5: DeleteDBProxyEndpoint's response envelope omits EndpointType.
AWS: recorded behavior only — the on-disk Smithy slice for DBProxyEndpoint lists DBProxyEndpointName, DBProxyEndpointArn, DBProxyName, Status, VpcId, VpcSecurityGroupIds, VpcSubnetIds, Endpoint, CreatedDate, TargetRole, IsDefault and EndpointNetworkType and does not declare EndpointType, but the recording shows AWS serializing DeleteDBProxyEndpointResponse/DeleteDBProxyEndpointResult/DBProxyEndpoint/EndpointType for a non-default (customer-created) proxy endpoint, naming the endpoint's kind. The value is derived from the endpoint being deleted, not a constant.
Emulator: the member is absent from the DeleteDBProxyEndpoint response; every other member of the returned DBProxyEndpoint matches.
Why: a client that reads the deleted endpoint's kind out of the delete response (to decide whether a default endpoint was just removed, or to log which endpoint class went away) finds the member missing and must treat a successful delete as having returned an incomplete record.
Fix: the DeleteDBProxyEndpoint serializer / the DBProxyEndpoint projection it shares with DescribeDBProxyEndpoints — the endpoint's type must be carried on the stored endpoint and serialized on every DBProxyEndpoint envelope.
Traces: rds-db-proxy-lifecycle#task#14.

Cause 5 of 5: the DescribeDBInstances not-found message replaces the caller's identifier with the bare instance name.
AWS: Smithy: DescribeDBInstances error DBInstanceNotFoundFault, errorKind client, httpError 404, awsQueryError code 'DBInstanceNotFound', doc "DBInstanceIdentifier doesn't refer to an existing DB instance"; DescribeDBInstancesMessage$DBInstanceIdentifier accepts either the user-supplied identifier or the DB instance's ARN. The recording shows the message's fixed text as 'DBInstance ' ... ' not found.' with a single variable part: the DBInstanceIdentifier exactly as supplied in the request — so when the request passes an ARN, the ARN appears in the message.
Emulator: answers the correct 404 and the correct error code, but normalizes the supplied ARN down to the resource name before formatting, emitting 'DBInstance <bare identifier> not found.' where AWS emits 'DBInstance <identifier as supplied> not found.'. The fixed text is right; the variable part is rewritten.
Why: a client that only ever held an ARN cannot match the rejected identifier back to what it asked about, and any log-scrape or message assertion keyed on the identifier it passed fails. The open issue 20261129T033020Z-rds-resolves-a-resource-arn-wrongly-describedbinstances-by.md covers ARN *resolution* of an existing instance (step task#2 of this fixture) and ApplyPendingMaintenanceAction's refusal class; it carries neither this step's replay key nor this message defect, so it does not cover this cause.
Fix: the DescribeDBInstances handler's DBInstanceNotFoundFault construction must interpolate the request's DBInstanceIdentifier verbatim instead of the normalized resource name.
Traces: rds-describe-db-instances-by-arn#task#3.

The resolved issues 20261126T074046Z-rds-reserved-offering-and-db-parameter-catalog-reads.md and 20261117T174147Z-rds-7-net-new-causes-reserved-offering-and.md touched the same two catalogs but are closed, so they cover none of the failures above; causes 1-3 are still reproducible on this replay.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout; all five clusters are verdict=mismatch with no owning open issue and no blocking stub.

Cause 1 — DescribeReservedDBInstancesOfferings, rds-catalog-describe-reserved-db-instances-offerings#task#1 (cluster also covers #task#2, #task#6, #task#7), expected status 200, got 200. Every $.DescribeReservedDBInstancesOfferingsResponse.DescribeReservedDBInstancesOfferingsResult.ReservedDBInstancesOfferings.ReservedDBInstancesOffering[N] element diverges. Element [0] (ProductDescription aurora-mysql, DBInstanceClass db.r5.large, OfferingType 'Partial Upfront'): expected ReservedDBInstancesOfferingId '059c43ef-0c5d-4d1c-b35b-818cc1639929', FixedPrice '707.0', RecurringCharges.RecurringCharge.RecurringChargeAmount '0.081'; got ReservedDBInstancesOfferingId '4a9ff21e-6a6d-5554-40ad-0d675d13bcba', FixedPrice '353.2', RecurringChargeAmount '0.04032'. Element [1] ('All Upfront'): expected id '2f2dc729-cdb0-4071-9edf-f9931fbc4803', FixedPrice '1385.0'; got id 'ecca10e5-d7ba-5d39-f6c7-e19a00be96b9', FixedPrice '676.97'. (These literal ids and prices are this recording's values; the requirement is that the ids are the published catalog's stable ids and the prices are the engine's published prices, not that these exact strings appear.) The same got-values '353.2' / '0.04032' and '676.97' are served for ProductDescription mariadb in the sibling cluster, which is what shows the rows come from one engine-independent template.

Cause 2 — DescribeReservedDBInstancesOfferings, rds-catalog-describe-reserved-db-instances-offerings#task#3 (cluster also covers #task#4, #task#5), expected 200, got 200. ReservedDBInstancesOffering[1] (ProductDescription mariadb): expected Duration '94608000' with FixedPrice '2287.0'; got Duration '31536000' with FixedPrice '676.97' — the 3-year offering is served as a 1-year row.

Cause 3 — DescribeDBParameters, rds-db-parameters-pagination#task#4, expected 200, got 200. $...Parameters.Parameter[6].Description: expected 'The number of seconds that the MySQLd  server waits for a connect packet before responding with Bad handshake.', got 'The number of seconds that the mysqld server waits for a connect packet before responding with Bad handshake.'. Parameter[11].Description: expected 'Frees up resources and synchronize unflushed data to disk. Recommended only on systems with minimal resources.', got 'If this is set to a nonzero value, all tables are closed every flush_time seconds to free up resources and synchronize unflushed data to disk.'. Parameter[12].Description: expected 'This option specifies the period of time in seconds that a Group Replication group member waits after creating a suspicion, before expelling from the group the member suspected of having failed.', got 'The period of time in seconds that a Group Replication group member waits before expelling from the group a member suspected of having failed.'.

Cause 4 — DeleteDBProxyEndpoint, rds-db-proxy-lifecycle#task#14, expected 200, got 200. $.DeleteDBProxyEndpointResponse.DeleteDBProxyEndpointResult.DBProxyEndpoint.EndpointType: missing (expected 'CUSTOM', got None) — the member is absent, not merely differently valued.

Cause 5 — DescribeDBInstances, rds-describe-db-instances-by-arn#task#3, expected status 404, got 404; error code DBInstanceNotFound matches. $.ErrorResponse.Error.Message: expected 'DBInstance arn:aws:rds:us-west-2:000000000000:db:sim2real-probe-rds-arn-a56069ac-missing not found.', got 'DBInstance sim2real-probe-rds-arn-a56069ac-missing not found.'. Fixed text: 'DBInstance ' and ' not found.'; the variable part is the request's DBInstanceIdentifier verbatim (the ARN above is this recording's value, not part of the template).

## Steps to Reproduce
1. Clone the repo and boot the emulator built from it, then replay the wire fixture corpus simparity-wire-aws-v1.
2. Cause 1: replay rds-catalog-describe-reserved-db-instances-offerings step task#1 (and task#2/#6/#7) — call DescribeReservedDBInstancesOfferings filtered to an engine/instance class (e.g. ProductDescription aurora-mysql, DBInstanceClass db.r5.large). Expect the published offering rows with stable per-engine ReservedDBInstancesOfferingId, FixedPrice and RecurringChargeAmount; the emulator returns freshly minted ids and one engine-independent price template.
3. Cause 2: replay the same fixture's step task#3 (and task#4/#5) for a second engine (mariadb) — expect both 1-year (Duration 31536000) and 3-year (Duration 94608000) offerings; the emulator returns only Duration 31536000 rows, and the prices match those served for aurora-mysql.
4. Cause 3: replay rds-db-parameters-pagination step task#4 — call DescribeDBParameters on the MySQL-family parameter group and compare Parameter[].Description against the engine's published text for connect_timeout, flush_time and the Group Replication expel-timeout parameter; the emulator serves paraphrases.
5. Cause 4: replay rds-db-proxy-lifecycle step task#14 — create a DB proxy and a non-default proxy endpoint, then call DeleteDBProxyEndpoint on it and read DBProxyEndpoint.EndpointType in the response; the member is absent.
6. Cause 5: replay rds-describe-db-instances-by-arn step task#3 — call DescribeDBInstances with DBInstanceIdentifier set to a well-formed DB-instance ARN naming no existing instance. Expect 404 / DBInstanceNotFound / 'DBInstance <the ARN exactly as supplied> not found.'; the emulator answers the same status and code with the ARN replaced by the bare instance name.
