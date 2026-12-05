Issue-Source: trace-sweep-divergence
Issue-Trace: rds-create-db-instance-catalog-triple
Issue-Step: task#12
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: rds-create-db-instance-catalog-triple rds-db-cluster-aurora-mysql-provider-explicit-flags-one-writer-tags-and-not-found rds-db-instance-provider-explicit-defaults-parameter-group-switch-reboot-and-not-found rds-db-subnet-group-tags-third-zone-holds-an-instance-delete-refused-in-use-and-not-found rds-delete-groups-in-use-by-instance
Issue-Shape-Id: com.amazonaws.rds#AmazonRDSv19
Issue-Key: rds|CreateDBInstance|2xx->2xx|$.CreateDBInstanceResponse.CreateDBInstanceResult.DBInstance.HttpEndpointEnabled
Issue-Key: rds|DeleteDBInstance|2xx->2xx|$.DeleteDBInstanceResponse.DeleteDBInstanceResult.DBInstance.HttpEndpointEnabled
Issue-Key: rds|ModifyDBInstance|2xx->2xx|$.ModifyDBInstanceResponse.ModifyDBInstanceResult.DBInstance.HttpEndpointEnabled
Issue-Key: rds|RebootDBInstance|2xx->2xx|$.RebootDBInstanceResponse.RebootDBInstanceResult.DBInstance.HttpEndpointEnabled
Issue-Related: 20261111T091517Z-rds-db-instance-read-delete-envelopes-and-the.md
Issue-Related: 20261122T000359Z-rds-db-instance-envelopes-publish-the-emulator-s.md
Issue-Commit: 34b3534f05050f63bbe7bf08922dbda3b89b0e7d

# rds DB instance envelopes omit HttpEndpointEnabled and report the ephemeral listener port as Endpoint.Port

> _Note: this issue was identified against the code base at commit `34b3534f05050f63bbe7bf08922dbda3b89b0e7d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateDBInstance

## Description
Every DBInstance envelope the emulator serializes omits HttpEndpointEnabled, and on the paths that carry an Endpoint sub-structure the Endpoint.Port member is the emulator's OS-assigned data listener port instead of the instance's engine port. Four operations serialize the defect, which is 4 causes in this bundle.

Cause 1 of 4: CreateDBInstance.
AWS: recorded behavior only for the member itself — HttpEndpointEnabled is not present on the checked-in Smithy DBInstance shape, and the recording shows AWS emitting DBInstance.HttpEndpointEnabled='false' on the create response for an instance created without the RDS Data API HTTP endpoint. (Smithy does model the capability on the sibling shapes: OrderableDBInstanceOption$SupportsHttpEndpoint, 'Indicates whether a DB instance supports HTTP endpoints'.)
Emulator: CreateDBInstance answers 200 with DBInstance.HttpEndpointEnabled absent.
Why: a client that reads the flag to decide whether it may call the Data API against the instance sees an absent field, which it must treat as unknown rather than as 'not enabled', so the Data API eligibility decision cannot be made from the create response.
Fix: the CreateDBInstance handler's DBInstance envelope construction / the DBInstance serializer, populated from instance state.
Traces: rds-create-db-instance-catalog-triple#task#12 (5 steps in the cluster, also rds-db-cluster-aurora-mysql-provider-explicit-flags-one-writer-tags-and-not-found#task#7, rds-db-instance-provider-explicit-defaults-parameter-group-switch-reboot-and-not-found#task#7, rds-delete-groups-in-use-by-instance#task#8).

Cause 2 of 4: DeleteDBInstance additionally reports the wrong Endpoint.Port.
AWS: Smithy: DBInstance$Endpoint targets Endpoint, whose Port member is 'Specifies the port that the database engine is listening on'; CreateDBInstanceMessage$Port documents the engine defaults (3306 for MySQL/MariaDB, 5432 for PostgreSQL), so the endpoint port reported for an instance is the engine port it was created with, not a per-boot value. HttpEndpointEnabled as cause 1.
Emulator: DeleteDBInstance answers 200 with HttpEndpointEnabled absent and DBInstance.Endpoint.Port = the ephemeral listener port (recorded 33371 where 3306 was expected).
Why: a client that keeps the terminal envelope, or re-reads it to confirm the deleted instance's configuration, records a port the instance never served on.
Fix: the DBInstance endpoint serializer must render the stored engine port; the delete path must not re-synthesize it.
Traces: rds-create-db-instance-catalog-triple#task#15 (also rds-db-cluster-aurora-mysql-provider-explicit-flags-one-writer-tags-and-not-found#task#17, rds-db-instance-provider-explicit-defaults-parameter-group-switch-reboot-and-not-found#task#23, rds-db-subnet-group-tags-third-zone-holds-an-instance-delete-refused-in-use-and-not-found#task#20).

Cause 3 of 4: ModifyDBInstance.
AWS: as cause 2 — the modified instance's envelope keeps the engine port in Endpoint.Port and carries HttpEndpointEnabled.
Emulator: 200 with HttpEndpointEnabled absent and Endpoint.Port = the ephemeral listener port (recorded 44927 where 3306 was expected).
Why: the modify response is the one a client acts on to reconnect after a change, and the address it hands back is not an engine port.
Fix: the ModifyDBInstance handler's envelope construction, same serializer as causes 1-2.
Traces: rds-db-instance-provider-explicit-defaults-parameter-group-switch-reboot-and-not-found#task#17.

Cause 4 of 4: RebootDBInstance.
AWS: as cause 2 — a reboot does not change the engine port, and the envelope carries HttpEndpointEnabled.
Emulator: 200 with HttpEndpointEnabled absent and Endpoint.Port = the ephemeral listener port (recorded 44927 where 3306 was expected).
Why: a client that reboots and then reconnects using the returned endpoint dials a port no engine is listening on.
Fix: the RebootDBInstance handler's envelope construction, same serializer as causes 1-3.
Traces: rds-db-instance-provider-explicit-defaults-parameter-group-switch-reboot-and-not-found#task#19.

The open issue 20261126T074046Z-rds-db-cluster-envelopes-publish-an-ephemeral-listener.md covers the DB *cluster* envelope's port, not the DB instance envelope, and carries none of these four replay keys; no other open issue carries them either.

## Evidence
CreateDBInstance (rds-create-db-instance-catalog-triple#task#12): expected 200 / actual 200, but $.CreateDBInstanceResponse.CreateDBInstanceResult.DBInstance.HttpEndpointEnabled missing (expected 'false'). 5 steps affected.
DeleteDBInstance (rds-create-db-instance-catalog-triple#task#15): $.DeleteDBInstanceResponse.DeleteDBInstanceResult.DBInstance.HttpEndpointEnabled missing (expected 'false'); .DBInstance.Endpoint.Port expected '3306' got '33371'. 4 steps affected.
ModifyDBInstance (rds-db-instance-provider-explicit-defaults-parameter-group-switch-reboot-and-not-found#task#17): .HttpEndpointEnabled missing; .Endpoint.Port expected '3306' got '44927'.
RebootDBInstance (rds-db-instance-provider-explicit-defaults-parameter-group-switch-reboot-and-not-found#task#19): .HttpEndpointEnabled missing; .Endpoint.Port expected '3306' got '44927'.
The actual port values differ per instance and per boot while the expected value is the modeled engine default for the instance's engine, which is the signature of the local listener port being published instead of the engine port.

## Steps to Reproduce
1. Replay fixture rds-create-db-instance-catalog-triple step task#12 (CreateDBInstance) and check DBInstance.HttpEndpointEnabled is present and 'false'.
2. Replay rds-create-db-instance-catalog-triple step task#15 (DeleteDBInstance) and check both HttpEndpointEnabled and DBInstance.Endpoint.Port (expect 3306).
3. Replay rds-db-instance-provider-explicit-defaults-parameter-group-switch-reboot-and-not-found step task#17 (ModifyDBInstance) and step task#19 (RebootDBInstance) and check the same two members.
