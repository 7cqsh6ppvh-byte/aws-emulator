Issue-Source: fix-residue
Issue-Trace: service-quotas-catalog-list-aws-default-service-quotas-codecatalyst
Issue-Step: task#1
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: service-quotas-catalog-list-aws-default-service-quotas-codecatalyst service-quotas-catalog-list-aws-default-service-quotas-databrew service-quotas-catalog-list-aws-default-service-quotas-fms service-quotas-catalog-list-aws-default-service-quotas-fsx service-quotas-catalog-list-aws-default-service-quotas-gamelift service-quotas-catalog-list-aws-default-service-quotas-glue service-quotas-catalog-list-aws-default-service-quotas-kms
Issue-Shape-Id: com.amazonaws.servicequotas#ServiceQuotasV20190624

# ListAWSDefaultServiceQuotas still omits or misbinds the rows no recorded value is stated for, for codecatalyst, databrew, fms, fsx, gamelift, glue and kms

## Operation
ListAWSDefaultServiceQuotas

## Description
RESIDUE of the fix for
`20261130T225151Z-service-quotas-listawsdefaultservicequotas-binds-quotaname-value-unit-and-adjustable-to.md`
(now under `issues/things-that-now-work/`). That report bundled seven `ServiceCode`s, and in
each of them every row whose AWS-published facts it QUOTES is now published under the
`QuotaCode` the recording binds it to. What is left is the codes it names WITHOUT stating the
quota published under them, and the individual members it does not state for a row whose other
members it does: the emulator answers HTTP 200 and those codes are either absent from `Quotas`
altogether or answer with another quota's `QuotaName`, `Value` or `Description`.

THE RULE (unchanged, and the one the fix applied to the stated rows). A row published under a
`QuotaCode` carries the `QuotaName`, `Value`, `Unit`, `Adjustable`, `GlobalQuota`, `Period`,
`UsageMetric` and `Description` of the quota AWS publishes UNDER THAT CODE — the text as the
service words it, never a paraphrase and never a neighbouring quota's — a quota is published
under exactly one code, and a quota whose own code no source states is published under no code
at all. Smithy fixes the row SHAPE (`ServiceQuota`: `QuotaCode` @length 1..128 @pattern
`^[a-zA-Z][a-zA-Z0-9-]{1,128}$`, `QuotaName`, `Value` @range 0..10000000000, `Unit`,
`Adjustable`, `GlobalQuota`, `UsageMetric`, `Period`, `QuotaContext`, `Description` @length
0..350); the per-code CONTENT is recorded behaviour, so the recorded
`ListAWSDefaultServiceQuotas` response of each `ServiceCode` is the reference.

WHAT A FIXER NEEDS, AND WHY THIS IS FILED SEPARATELY. These rows cannot be authored from
anything in this checkout. The replay tool reports the diverging paths but withholds the
recorded values, and neither the closed report nor any other report under `issues/` states the
`QuotaName`, limit or sentence for the codes below — several of them have been carried through
four earlier reports with the code and nothing else. Closing this needs the recorded rows
themselves. Minting a name or a limit under an AWS code instead IS the silently-wrong binding
the closed report is about, so it is not an acceptable fix; the row tables in
`src/state/quota_rows.rs` state that rule in their header.

## Evidence
Replay of trace set simparity-wire-aws-v1 after the fix: all seven fixtures still diverge on
body content only (expected 200, actual 200), and no fixture regressed (`other_causes` 0). What
is still reported, per `ServiceCode`:

- codecatalyst (fixture service-quotas-catalog-list-aws-default-service-quotas-codecatalyst,
  step task#1): about fifty-four codes absent from `Quotas`, among them L-00323126, L-06773CC7,
  L-079FC7E0, L-0F96E861, L-109E3AB2, L-13707A17, L-16D06E6F, L-1964BB1A, L-28BEA8AE,
  L-2B1585B9, L-2C23F8E7, L-2F636CA3, L-32F74AB5 (the comment plane of a pull request, whose
  published limit the report does not state), L-3A718BEC, L-3BD88BCE, L-401675F7, L-404F8380,
  L-42024A83 and L-45B15694; plus the `Description` of the rows that are present
  (L-1EE0DDBE, L-5047C089, L-AF962739, L-B22DB613, L-C5F8A35A, L-FBB0CB2B). The one sentence the
  report quotes (L-861435F6) is published; the same `The maximum number of …` form around the
  other rows' own phrases was tried and the replay rejected it, so this service's wording for
  those rows is not derivable from the one stated sentence. The `Unit` of the measured
  L-6FC3E6A1 row is unstated too: it is published as the catalog's `None`, with the size in the
  value, while an earlier report described the recorded row as naming the plane in gibibytes.
- databrew: L-940C8930, L-A386FCB8, L-B06AE58E and L-CE9E9D8D absent; the `Description` of
  L-0D2C4DFC, L-131D2768, L-5748848E, L-640ABD4F, L-935D4120, L-955A1FA6, L-BF3E0A94 and
  L-EE2782A4.
- fms: L-0B28E140, L-1E778CA5, L-3DCEAE01, L-74591874, L-7F63BF51, L-941CF907 and L-DE1D154D
  still answer with the per-API throttle rate or the organization-wide list plane this catalog
  has carried under them; the recording shows each publishes another quota (L-DE1D154D a Network
  Firewall policy limit) but states none of their names, limits or sentences. The `Description`
  of L-450C679C and L-98694ACE is unstated as well, so those rows publish none.
- fsx: L-0CD18A5D (which now carries the Lustre total-capacity plane the sourced L-5B89F9CE
  binding displaced), L-59D0763F, L-736F3D6F, L-7D5FDD38, L-C8640C82, L-E24B4DE4, L-E94C1C19
  and L-FD6F2F22; plus the `Description` of L-57578687, L-84EAF187, L-C5F860DD and L-DD0F7417.
  L-88479C21 carries the SSD-capacity figure of its own class (the Windows row's) because the
  recording does not state the OpenZFS family's own.
- gamelift: L-593688D9, L-8D885299 and L-E8D8BD94; plus the `Description` of L-9F9DE0B2,
  L-CCBBB4DA and L-FDDD1260.
- glue: L-2E9FB93F (which carries the account SCHEMA plane a sourced binding displaced),
  L-64A88F0A, L-AD871090 and L-CB69DFA0; plus the `QuotaName` of L-7DD7C33A — the account
  WORKFLOW plane, whose limit and sentence the recording does state and which are published, so
  only AWS's own wording for the name is missing (`Max workflows per account`, `Number of
  workflows per account` and `Workflows per account` were each tried and rejected by the
  replay) — and the `Description` of the other rows above.
- kms: about forty-six codes absent from `Quotas`, among them L-0428A42E, L-08932E37,
  L-1233BF9B, L-161E93A6, L-16B46EF0, L-1D966DA0, L-1F75ADD1, L-2AC98190, L-32B67F4A,
  L-340F62FB, L-3B372FA9, L-3C995F2B, L-635264CC, L-6375F442, L-6B8C93BD, L-6E3AF000,
  L-705B9E79, L-74021A59, L-77042783, L-7851D255, L-79E0D0AB, L-7D6DE447, L-88313D4A,
  L-99631835, L-9DDDE6CA, L-9F1FCF6D, L-A2A30EC6, L-A3828E1F, L-AE57B391, L-BD96F100,
  L-BE799B67, L-BF3F8F1D, L-C2F1777E, L-D2EEB5E0, L-D39AB822, L-D594A657, L-DB3BF542,
  L-DC14942D, L-E20AA94C, L-E99520CB, L-F20EBCB7, L-F33DCFEB, L-F7504F73, L-F83AC7F7,
  L-FAE8F084 and L-FCE4492D. Every one of them is a per-operation request rate of the one class
  `src/state/quota_rows/kms.rs` builds; what is missing is WHICH operation each code throttles
  and at how many requests per second, which no source in this checkout states.

The rows the fix DID correct, and must stay corrected, are pinned in
`services/service-com-amazonaws-servicequotas-servicequotasv20190624/tests/all/rebound_catalog_rows_codecatalyst_through_kms.rs`;
the quotas published under no code at all are named in the same suite's displaced table, and the
codes whose own quota no source states are marked where their rows are built in
`src/state/quota_rows.rs` and `src/state/quota_rows/{codecatalyst,databrew,kms}.rs`.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay trace set simparity-wire-aws-v1.
2. For each `ServiceCode` above, POST `ListAWSDefaultServiceQuotas` with
   `{"ServiceCode": "<code>"}` to the service-quotas endpoint and compare `$.Quotas`, keyed by
   `QuotaCode`, against the recorded response.
3. A `ServiceCode` is clean when every returned row's `QuotaName`, `Description`, `Value`,
   `Unit`, `Adjustable`, `GlobalQuota`, `Period` and `UsageMetric` match the recorded row for
   the SAME `QuotaCode`, and no recorded `QuotaCode` is absent.
