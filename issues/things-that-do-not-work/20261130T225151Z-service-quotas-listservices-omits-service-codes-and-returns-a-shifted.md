Issue-Source: trace-sweep-divergence
Issue-Trace: service-quotas-catalog-list-services
Issue-Step: task#1
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: service-quotas-catalog-list-services
Issue-Shape-Id: com.amazonaws.servicequotas#ServiceQuotasV20190624
Issue-Key: service-quotas|ListServices|2xx->2xx|$.Services[*]
Issue-Commit: d720c64615b892beb52ef95a2ca2b3db7a379f20

# ListServices omits service codes and returns a shifted mislabelled Services catalog

> _Note: this issue was identified against the code base at commit `d720c64615b892beb52ef95a2ca2b3db7a379f20`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListServices

## Description
Cause 1 of 1: ListServices returns a Services catalog that is missing many of the service codes AWS publishes, so every entry after the first gap is shifted and the list no longer agrees with AWS at any position; one entry that IS present also carries the wrong ServiceName.

AWS: Smithy — ListServices takes only NextToken/MaxResults (@range 1..100) and returns `Services` : ServiceInfoListDefinition, a list of ServiceInfo{ServiceCode (@length 1..63, @pattern ^[a-zA-Z][a-zA-Z0-9-]{1,63}$), ServiceName}. ServiceCode is documented as the identifier to pass to ListServiceQuotas / ListAWSDefaultServiceQuotas, so the catalog ListServices publishes is exactly the set of ServiceCodes those operations accept. The recorded response contains the full AWS catalog in its published order, including the codes `scn` ("Amazon Connect Decisions"), `security-ir` ("Security Incident Response"), `securityagent` ("AWS Security Agent"), `snowball` ("AWS Snow Family"), `ssm-quicksetup` ("AWS Systems Manager - Quicksetup"), `supportauthz` ("AWS Support Authorization"), `ts` ("Diagnostic Tools"), `vmimportexport` ("EC2 VM Import/Export"), `waf-regional` ("AWS WAF Classic (Regional)"), `wisdom` ("Connect AI agent") and `workspaces-instances` ("Amazon WorkSpaces Managed Instances").

Emulator: HTTP 200 with a `Services` list from which those codes are absent. Because they are missing, every later index holds a different entry than AWS does — 49 `$.Services[i]` positions diverge (indices 40, 48, 50, 79, 80, 106, 127, 135, 142, 169, 170, 173, 194, 196, 197, 202, 203, 212, 219, 227, 230, 231, 234, 237, 243, 248, 251, 252, 256, 257, 262, 266, 268, 270, 274, 278, 279, 280, 281, 282, 284, 294, 296, 300, 301, 305, 306, 307, 309). Separately, the one entry for `security-ir` that the emulator does emit carries ServiceName "AWS Security Incident Response" where AWS publishes "Security Incident Response".

Why: ListServices is the discovery entry point for the whole Service Quotas API. A client that enumerates it and then calls ListServiceQuotas / ListAWSDefaultServiceQuotas per ServiceCode never visits the omitted services at all, so those quotas are invisible to quota inventories, limit audits and quota-increase tooling — and the omissions line up with ServiceCodes that also return empty quota lists, compounding the gap. Callers that key on ServiceName (display, mapping tables) mismatch on `security-ir`. Index-sensitive consumers and paging windows built with MaxResults also land on different entries than they would against AWS.

Fix: the service-quotas service catalog data/state that backs ListServices (and which must be the same catalog ListAWSDefaultServiceQuotas keys off), plus the ServiceName values in it. This is distinct from the already-open default-quota catalog issues, which are all about ListAWSDefaultServiceQuotas rows rather than the ListServices catalog itself.

Traces: service-quotas-catalog-list-services#task#1.

## Evidence
Replay verdict: mismatch, expected_status 200 / actual_status 200, operation ListServices, fixture service-quotas-catalog-list-services, step task#1. 49 `$.Services[i]` keys diverge.

Expected -> actual at sampled positions:
- $.Services[227]: {ServiceCode "scn", ServiceName "Amazon Connect Decisions"} -> {ServiceCode "rekognition", ServiceName "Amazon Rekognition"}
- $.Services[230]: {"security-ir", "Security Incident Response"} -> {"resource-explorer-2", "AWS Resource Explorer"}
- $.Services[231]: {"securityagent", "AWS Security Agent"} -> {"resource-groups", "AWS Resource Groups"}
- $.Services[243]: {"snowball", "AWS Snow Family"} -> {"s3-outposts", "AWS S3 Outposts"}
- $.Services[251]: {"ssm-quicksetup", "AWS Systems Manager - Quicksetup"} -> {"security-ir", "AWS Security Incident Response"}
- $.Services[257]: {"supportauthz", "AWS Support Authorization"} -> {"servicequotas", "Service Quotas"}
- $.Services[268]: {"ts", "Diagnostic Tools"} -> {"social-messaging", "AWS End User Messaging Social"}
- $.Services[270]: {"vmimportexport", "EC2 VM Import/Export"} -> {"ssm", "AWS Systems Manager"}
- $.Services[274]: {"waf-regional", "AWS WAF Classic (Regional)"} -> {"ssm-quicksetup", "AWS Systems Manager Quick Setup"}
- $.Services[278]: {"wisdom", "Connect AI agent"} -> {"storagegateway", "AWS Storage Gateway"}
- $.Services[280]: {"workspaces-instances", "Amazon WorkSpaces Managed Instances"} -> {"supp..."}

The ServiceCode/ServiceName pairs quoted are AWS's published catalog entries; the list positions are a consequence of the omissions, not themselves the requirement. The requirement is that the set of ServiceCodes returned equals AWS's published catalog and that each ServiceName matches AWS's wording (e.g. `security-ir` -> "Security Incident Response").

## Steps to Reproduce
1. Boot the emulator from this checkout and point an AWS client at the Service Quotas endpoint.
2. Call ListServices, paging to the end (`aws service-quotas list-services`).
3. Diff the returned ServiceCode set against AWS's published catalog: `scn`, `security-ir`, `securityagent`, `snowball`, `ssm-quicksetup`, `supportauthz`, `ts`, `vmimportexport`, `waf-regional`, `wisdom`, `workspaces-instances` and others are absent, and entries after the first omission sit at different indices than AWS returns.
4. Check the ServiceName of the `security-ir` entry that IS returned: it reads "AWS Security Incident Response" instead of "Security Incident Response".
5. Replay service-quotas-catalog-list-services#task#1 to confirm.
