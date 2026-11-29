Issue-Source: trace-sweep-divergence
Issue-Trace: elasticbeanstalk-catalog-list-platform-branches
Issue-Step: task#12
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: elasticbeanstalk-catalog-list-platform-branches
Issue-Shape-Id: com.amazonaws.elasticbeanstalk#AWSElasticBeanstalkService
Issue-Key: elasticbeanstalk|ListPlatformBranches|2xx->2xx|$.ListPlatformBranchesResponse.ListPlatformBranchesResult.PlatformBranchSummaryList.member[*]
Issue-Commit: 1aa0f142fcc01b0e354e6520426c02d260d3074c

# ListPlatformBranches platform-branch catalog diverges from AWS: Amazon Linux 2 Tomcat branches missing and BranchOrder values wrong

> _Note: this issue was identified against the code base at commit `1aa0f142fcc01b0e354e6520426c02d260d3074c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListPlatformBranches

## Description
1 cause.

Cause 1 of 1: ListPlatformBranches returns a platform-branch catalog whose Tomcat entries do not match the branches AWS publishes, so every member of PlatformBranchSummaryList from index 12 onward is a different branch than AWS returns at that position.

AWS: Smithy: ListPlatformBranches (input Filters: SearchFilters, MaxRecords: PlatformBranchMaxRecords @range min 1, NextToken: Token; output PlatformBranchSummaryList + NextToken; @paginated inputToken=NextToken outputToken=NextToken pageSize=MaxRecords; no modeled errors). Smithy: PlatformBranchSummary members PlatformName, BranchName, LifecycleState (PlatformBranchLifecycleState, documented values beta | supported | deprecated | retired), BranchOrder (integer, default 0) and SupportedTierList (documented values WebServer/Standard | Worker/SQS/HTTP). The model documents BranchOrder as "An ordinal number that designates the order in which platform branches have been added to a platform" and that "A larger BranchOrder value designates a newer platform branch within the platform" — so BranchOrder is a property of the branch itself, taken from the service's platform catalog, and is not free for an implementation to choose. The model does not fix the catalog's contents or its order; for the concrete branch set this is recorded behavior only: the recording shows the Tomcat platform publishing, in descending BranchOrder, the Amazon Linux 2 Corretto branches above the legacy Amazon Linux Java branches — e.g. {PlatformName=Tomcat, BranchName="Tomcat 7 with Corretto 11 running on 64bit Amazon Linux 2", LifecycleState=Retired, BranchOrder=11100, SupportedTierList=[WebServer/Standard, Worker/SQS/HTTP]}, then "Tomcat 7 with Corretto 8 running on 64bit Amazon Linux 2" at BranchOrder 11000, then "Tomcat 8.5 with Java 8 running on 64bit Amazon Linux" at BranchOrder 10000 and "Tomcat 8 with Java 8 running on 64bit Amazon Linux" at BranchOrder 9900. The response status is 200.

Emulator: answers 200 with a PlatformBranchSummaryList that carries no Corretto-on-Amazon-Linux-2 Tomcat branches at all, and assigns the legacy Amazon Linux Tomcat branches BranchOrder values that are not the catalog's: at index 12 it returns {PlatformName=Tomcat, BranchName="Tomcat 8.5 with Java 8 running on 64bit Amazon Linux", LifecycleState=Retired, BranchOrder=10200, ...} where AWS returns the Corretto 11 on Amazon Linux 2 branch at BranchOrder 11100, and at index 13 "Tomcat 8 with Java 8 running on 64bit Amazon Linux" at BranchOrder 10100 where AWS returns the Corretto 8 on Amazon Linux 2 branch at BranchOrder 11000. Because the missing branches shift the list, every position from index 12 through index 25 of PlatformBranchSummaryList disagrees with the recording (the same branch is reported both at a different index and with a different BranchOrder — e.g. "Tomcat 8.5 with Java 8 running on 64bit Amazon Linux" is BranchOrder 10000 at index 14 in AWS and BranchOrder 10200 at index 12 in the emulator).

Why: a client that enumerates platform branches to pick a solution stack or to render the branch list sees a catalog that is both incomplete and mis-ordered. Branches that exist in AWS (the Amazon Linux 2 Corretto Tomcat branches) cannot be discovered at all, so code that selects a branch by name, or that filters ListPlatformBranches by PlatformName and then picks the newest branch using BranchOrder, resolves to a different — older, Amazon-Linux-1 — branch than it would against AWS, and the BranchOrder ordinals it reads are not the service's, so any ordering or newest-branch comparison built on them is wrong. Paging with MaxRecords/NextToken also yields different pages, because the shift begins inside the first page.

Fix: the elasticbeanstalk platform catalog that backs ListPlatformBranches — the seeded branch set for the Tomcat platform (missing Amazon Linux 2 Corretto branches) and the BranchOrder ordinals recorded with each branch — plus the ListPlatformBranches handler's assembly/ordering of PlatformBranchSummaryList from that catalog. Only the catalog data and the order it is emitted in are at issue: the response status, the XML shape and the PlatformBranchSummary members are already correct.

Traces: elasticbeanstalk-catalog-list-platform-branches#task#12 (the replay cluster covers PlatformBranchSummaryList members [12] through [25] of this one step).

## Evidence
Fixture elasticbeanstalk-catalog-list-platform-branches, step task#12, operation ListPlatformBranches, verdict mismatch, expected HTTP 200 / actual HTTP 200 (body diverges).

Expected (recorded AWS) vs actual (emulator), $.ListPlatformBranchesResponse.ListPlatformBranchesResult.PlatformBranchSummaryList:
- member[12]: expected {PlatformName: Tomcat, BranchName: 'Tomcat 7 with Corretto 11 running on 64bit Amazon Linux 2', LifecycleState: Retired, BranchOrder: '11100', SupportedTierList: {member: ['WebServer/Standard','Worker/SQS/HTTP']}} — got {PlatformName: Tomcat, BranchName: 'Tomcat 8.5 with Java 8 running on 64bit Amazon Linux', LifecycleState: Retired, BranchOrder: '10200', SupportedTierList: {member: ['WebServer/Standard','Worker/SQS/HTTP']}}
- member[13]: expected {BranchName: 'Tomcat 7 with Corretto 8 running on 64bit Amazon Linux 2', BranchOrder: '11000', LifecycleState: Retired} — got {BranchName: 'Tomcat 8 with Java 8 running on 64bit Amazon Linux', BranchOrder: '10100', LifecycleState: Retired}
- member[14]: expected {BranchName: 'Tomcat 8.5 with Java 8 running on 64bit Amazon Linux', BranchOrder: '10000'} — got {BranchName: 'Tomcat 7 with Java 7 running on 64bit Amazon Linux', BranchOrder: '10000'}
- member[15]: expected {BranchName: 'Tomcat 8 with Java 8 running on 64bit Amazon Linux', BranchOrder: '9900'} — got a different branch at that position
The cluster's divergence key lists members [12] through [25] as diverging for the same reason (one shift), with no divergence at members [0]..[11].

No value in the evidence above is environment-specific (no host, port, id, timestamp or request id is involved): the diverging values are catalog branch names and BranchOrder ordinals.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the wire fixture corpus (trace set simparity-wire-aws-v1).
2. Replay fixture elasticbeanstalk-catalog-list-platform-branches, step task#12: POST the elasticbeanstalk query-protocol request Action=ListPlatformBranches (no filter narrowing the Tomcat platform away) to the emulator's data listener.
3. Parse $.ListPlatformBranchesResponse.ListPlatformBranchesResult.PlatformBranchSummaryList from the 200 response and compare it element-by-element with the recorded response.
4. Observe that members [12]..[25] do not match: no PlatformBranchSummary with BranchName 'Tomcat 7 with Corretto 11 running on 64bit Amazon Linux 2' (BranchOrder 11100) or 'Tomcat 7 with Corretto 8 running on 64bit Amazon Linux 2' (BranchOrder 11000) is present anywhere in the list, and the legacy Amazon Linux Tomcat branches carry BranchOrder 10200/10100 instead of the recorded 10000/9900.
5. Equivalently: filter the returned list to PlatformName=Tomcat and sort by BranchOrder descending — the newest branch the emulator reports is an Amazon Linux 1 Java 8 branch, where AWS reports an Amazon Linux 2 Corretto branch.
