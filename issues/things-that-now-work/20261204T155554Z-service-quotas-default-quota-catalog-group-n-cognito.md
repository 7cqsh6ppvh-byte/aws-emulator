Issue-Source: trace-sweep-divergence
Issue-Resolution: PARTIAL
Issue-Resolution-Note: Every member of these ten catalogs that a source available in this
 checkout states is now published under the QuotaCode AWS publishes it under. Cause 5
 (dynamodb L-2A593B99) is closed and its fixture replays green. Causes 1-4 and 6-9 are closed
 for the codes and members the report states facts for (cognito-idp L-026ADBA3 and
 L-74D3DD04; comprehend L-0B530363, L-13A0494F, L-243FFDDD and L-C5F124CF.Description;
 directconnect L-3024BDA6, L-7B428EA3, L-59AD3548.Description and L-71C3BCCF.Description; dms
 L-27B24FAD, L-9A47CA81, L-D12045C2 and L-C2341CDC.Description; ebs L-651D1834, L-9CF3C2EB,
 L-1D4D9345, L-C125AE42.Value and L-94D7AB7D.Description; ecr L-241DEEBA, L-CB63E564 and
 L-CFEB8E8D; elasticfilesystem L-03A6A61D, L-29770CF9 and L-BFB6FB19.Description;
 elasticloadbalancing L-EBC0C08B, L-A012D4E8, L-B22855CB and L-7C45F98A) and remain OPEN for
 the rest: the codes those fixtures report whose quota name, limit or published sentence no
 source available here states, which would have to be invented to publish. Cause 10 (glue
 L-2E9FB93F) is untouched for the same reason. See
 services/service-com-amazonaws-servicequotas-servicequotasv20190624/tests/all/catalog_group_n_bindings.rs
 for the rows this fix pins.
Issue-Trace: service-quotas-catalog-list-aws-default-service-quotas-cognito-idp
Issue-Step: task#1
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: service-quotas-catalog-list-aws-default-service-quotas-cognito-idp service-quotas-catalog-list-aws-default-service-quotas-comprehend service-quotas-catalog-list-aws-default-service-quotas-directconnect service-quotas-catalog-list-aws-default-service-quotas-dms service-quotas-catalog-list-aws-default-service-quotas-dynamodb service-quotas-catalog-list-aws-default-service-quotas-ebs service-quotas-catalog-list-aws-default-service-quotas-ecr service-quotas-catalog-list-aws-default-service-quotas-elasticfilesystem service-quotas-catalog-list-aws-default-service-quotas-elasticloadbalancing service-quotas-catalog-list-aws-default-service-quotas-glue
Issue-Shape-Id: com.amazonaws.servicequotas#ServiceQuotasV20190624
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-026ADBA3"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-04F7DFB8"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-181E40D0"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-1B44D826"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-2D4120F0"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-3F0DE77D"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-55545DC8"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-5EAB0605"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-6621E65D"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-681BB884"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-71267F98"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-74D3DD04"].Adjustable
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-74D3DD04"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-770A44F8"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-A01C9633"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-A412573D"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-A585C375"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-BB3E7CCF"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-BC27731B"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-CFFBE34A"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-F122EFFD"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-F21F8BB4"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-0B530363"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-0C094DCD"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-0ED4C5C8"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-0F06FE42"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-10AEC0BE"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-13861BA2"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-13A0494F"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-1666A7DF"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-1EEF8E8F"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-223FEB32"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-230B53F3"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-243FFDDD"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-2A73DEBC"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-32ABBB12"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-358FBC4F"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-370FF492"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-3E342F88"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-3FD9ACEB"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-40A899B3"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-428EEE9B"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-438FD9AD"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-471B41D6"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-4BDB4A9D"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-4CF72A70"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-4D712CC8"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-4DD99000"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-5454BD4C"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-5674A323"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-5BADD54F"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-60ABC79C"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-67D99149"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-6823DD44"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-68C199F3"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-6ECBDFF6"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-70EC2949"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-7820536E"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-7AC96081"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-7B91C94D"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-7CC66BB8"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-8532F92C"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-8DD67684"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-8F55B05C"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-91446453"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-94042C4D"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-9E526A5F"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-A1AF2FE3"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-A1F7E693"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-A207C175"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-A9C48D71"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-BFFD1421"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-C220288F"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-C39735E0"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-C5F124CF"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-CA1326CD"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-D11AB353"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-D4C039C8"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-D88E2B98"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-DFE056B4"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-E0EFA344"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-E1D53C9F"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-E65FE76A"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-E9B0ABA2"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-E9F2B1B1"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-F2BED405"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-F48BA15E"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-F67A0803"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-F7FB6495"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-F91E977B"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-FBEC67FF"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-FD6FC352"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-FD8F4873"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-3024BDA6"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-42DEC0EF"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-53A26B6D"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-59AD3548"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-62B7491E"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-65FD60CB"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-71C3BCCF"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-7B428EA3"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-7F59CBF8"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-9BCB4CD9"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-A2659207"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-233F27C4"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-27B24FAD"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-4182EDE9"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-49123F1B"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-6FA8C1C1"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-70AA6054"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-7FD3593B"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-8D962DAE"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-9A47CA81"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-BBDCBDC8"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-C2341CDC"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-D12045C2"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-2A593B99"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-028ACFB9"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-028ACFB9"].QuotaName
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-028ACFB9"].Value
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-17AF77E8"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-17AF77E8"].QuotaName
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-1D4D9345"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-1D4D9345"].QuotaName
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-1D4D9345"].UsageMetric.MetricDimensions.Resource
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-1D4D9345"].UsageMetric.MetricDimensions.Service
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-1D4D9345"].Value
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-35B31D98"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-35B31D98"].QuotaName
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-35B31D98"].Value
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-3A0E616D"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-3A0E616D"].QuotaName
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-3A0E616D"].Value
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-631ECBD3"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-631ECBD3"].QuotaName
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-631ECBD3"].Value
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-651D1834"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-651D1834"].QuotaName
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-651D1834"].Value
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-750405C3"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-750405C3"].QuotaName
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-750405C3"].Value
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-82ACEF56"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-82ACEF56"].QuotaName
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-82ACEF56"].Value
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-835364B2"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-835364B2"].QuotaName
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-835364B2"].Value
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-8656991D"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-8656991D"].QuotaName
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-8656991D"].Value
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-8D977E7E"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-8D977E7E"].QuotaName
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-8D977E7E"].Value
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-915A3DBB"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-915A3DBB"].QuotaName
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-915A3DBB"].Value
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-94D7AB7D"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-9CF3C2EB"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-9CF3C2EB"].QuotaName
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-9F6E7C4E"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-9F6E7C4E"].QuotaName
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-9F6E7C4E"].Value
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-AFAE1BE8"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-AFAE1BE8"].QuotaName
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-AFAE1BE8"].Value
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-AFEBDF7A"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-AFEBDF7A"].QuotaName
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-AFEBDF7A"].UsageMetric.MetricDimensions.Resource
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-AFEBDF7A"].UsageMetric.MetricDimensions.Service
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-AFEBDF7A"].Value
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-B9F7C487"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-B9F7C487"].QuotaName
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-B9F7C487"].Value
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-C125AE42"].Value
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-D0291BE3"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-D0291BE3"].QuotaName
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-D8F37C68"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-D8F37C68"].QuotaName
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-D8F37C68"].Value
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-DB70D580"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-DB70D580"].QuotaName
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-DB70D580"].Value
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-E20676C1"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-03A36CE1"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-03A36CE1"].QuotaName
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-03A36CE1"].Value
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-0A556EFC"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-1165B4AE"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-1165B4AE"].QuotaName
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-1165B4AE"].Value
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-241DEEBA"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-241DEEBA"].QuotaName
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-241DEEBA"].Unit
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-241DEEBA"].Value
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-24725E9A"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-24725E9A"].QuotaName
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-24725E9A"].Value
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-343F3D94"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-343F3D94"].QuotaName
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-343F3D94"].Unit
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-343F3D94"].Value
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-8BE1781E"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-8BE1781E"].QuotaName
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-8BE1781E"].Value
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-9B60BFFB"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-9B60BFFB"].QuotaName
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-9C9D5A08"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-9C9D5A08"].QuotaName
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-9C9D5A08"].Value
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-A1670B10"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-A71EAF5A"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-A71EAF5A"].QuotaName
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-A71EAF5A"].Value
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-C0B33BA1"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-C0B33BA1"].QuotaName
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-C0B33BA1"].Value
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-CB63E564"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-CB63E564"].QuotaName
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-CB63E564"].Value
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-CFEB8E8D"]
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-EF8F6F4E"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-EF8F6F4E"].QuotaName
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-EF8F6F4E"].Value
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-03A6A61D"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-03A6A61D"].QuotaName
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-03A6A61D"].Value
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-1E30FF38"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-29770CF9"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-29770CF9"].QuotaName
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-29770CF9"].Value
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-336A920F"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-3D348029"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-3D348029"].QuotaName
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-3D348029"].Value
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-48B15094"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-48B15094"].QuotaName
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-48B15094"].Unit
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-48B15094"].Value
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-509A1582"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-509A1582"].QuotaName
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-509A1582"].Value
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-6D380DD0"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-6D380DD0"].QuotaName
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-6D380DD0"].Value
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-7FEABCD7"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-7FEABCD7"].QuotaName
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-7FEABCD7"].Unit
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-7FEABCD7"].Value
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-A139E5A7"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-A139E5A7"].QuotaName
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-A139E5A7"].Value
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-BFB6FB19"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-C8C0D2A0"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-C8C0D2A0"].QuotaName
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-C8C0D2A0"].Value
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-CDCE244F"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-CDCE244F"].QuotaName
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-CDCE244F"].Unit
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-CDCE244F"].Value
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-D6548EE7"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-D6548EE7"].QuotaName
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-D6548EE7"].Unit
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-D6548EE7"].Value
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-F3C5D9EF"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-F3C5D9EF"].QuotaName
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-F3C5D9EF"].Value
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-057ECE54"].Adjustable
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-057ECE54"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-057ECE54"].QuotaName
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-057ECE54"].UsageMetric.MetricDimensions.Resource
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-057ECE54"].Value
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-0BB7B635"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-0BB7B635"].QuotaName
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-0BB7B635"].Value
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-53DA6B97"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-53DA6B97"].QuotaName
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-53DA6B97"].UsageMetric.MetricDimensions.Resource
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-57A373D6"].Adjustable
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-57A373D6"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-57A373D6"].QuotaName
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-57A373D6"].UsageMetric.MetricDimensions.Resource
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-57A373D6"].Value
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-69A177A2"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-69A177A2"].QuotaName
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-69A177A2"].UsageMetric.MetricDimensions.Resource
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-69A177A2"].Value
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-7A15E3C5"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-7A15E3C5"].QuotaName
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-7A15E3C5"].Value
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-7C45F98A"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-7C45F98A"].QuotaName
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-7C45F98A"].Value
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-9E6F9012"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-9E6F9012"].QuotaName
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-9E6F9012"].Value
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-A012D4E8"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-A012D4E8"].Value
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-A0D0B863"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-A0D0B863"].QuotaName
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-A0D0B863"].UsageMetric.MetricDimensions.Resource
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-A8F7060B"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-A8F7060B"].QuotaName
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-A8F7060B"].Value
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-B22855CB"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-B22855CB"].QuotaName
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-B22855CB"].UsageMetric.MetricDimensions.Resource
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-B22855CB"].Value
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-CE3125E5"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-CE3125E5"].QuotaName
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-CE3125E5"].UsageMetric.MetricDimensions.Resource
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-CE3125E5"].Value
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-EBC0C08B"].Adjustable
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-EBC0C08B"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-F31E307C"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-F31E307C"].QuotaName
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-F31E307C"].Value
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-2E9FB93F"].Description
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-2E9FB93F"].QuotaName
Issue-Key: service-quotas|ListAWSDefaultServiceQuotas|2xx->2xx|$.Quotas[QuotaCode="L-2E9FB93F"].Value
Issue-Related: 20261130T225151Z-service-quotas-listawsdefaultservicequotas-binds-quotaname-value-unit-and-adjustable-to.md
Issue-Commit: 5979e6301b54de590540d847394df81d8ceee15f

# service-quotas default-quota catalog group N: cognito-idp comprehend directconnect dms dynamodb ebs ecr elasticfilesystem elasticloadbalancing glue rows missing or misbound

> _Note: this issue was identified against the code base at commit `5979e6301b54de590540d847394df81d8ceee15f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListAWSDefaultServiceQuotas

## Description
TEN causes, all one fault family: the emulator's seeded default-quota catalog for ListAWSDefaultServiceQuotas is incomplete and mis-keyed for ten more ServiceCodes. Every step answered HTTP 200 with a well-formed ListAWSDefaultServiceQuotasResponse, so the divergence is purely in the Quotas rows: rows AWS returns are absent, ServiceQuota.Description is omitted or carries another quota's prose, and for several codes the row bound to a QuotaCode is a DIFFERENT quota (QuotaName/Value/Unit/Adjustable/UsageMetric all belong to the neighbouring entry). Each cause below is one ServiceCode and must be closed on its own fixture.

Shared model grounding (Smithy, com.amazonaws.servicequotas#ServiceQuotas, ListAWSDefaultServiceQuotas): input ServiceCode is required; output is {Quotas: ServiceQuotaListDefinition, NextToken}; the operation is @paginated(items="Quotas", pageSize="MaxResults"). Shape ServiceQuota members: ServiceCode, ServiceName, QuotaArn, QuotaCode, QuotaName, Value (double, range 0..10000000000), Unit, Adjustable (boolean, default false), GlobalQuota (boolean, default false), UsageMetric (MetricInfo), Period (QuotaPeriod), QuotaContext (QuotaContextInfo), Description (@length max 350). Nothing in the model fixes the per-ServiceCode CONTENT of the catalog, so for every row the requirement is "recorded behavior only": the recorded AWS response for that ServiceCode is the specification, and the rule is that the row returned for a QuotaCode must be THAT quota's row (QuotaCode is the identity: a client looks a quota up by code, per the QuotaCode doc), with every member AWS populates present — including Description, UsageMetric, Period and QuotaContext.

Cause 1 of 10 — ServiceCode cognito-idp.
AWS: recorded behavior only. The catalog contains ~22 more rows than the emulator serves, including L-026ADBA3 (QuotaName 'Rate of UserAuthentication requests', Value 120.0, Unit 'None', Adjustable true, Period {SECOND,1}, UsageMetric CallCount/AWS/Usage with MetricDimensions Resource 'UserAuthentication', Service 'Cognito User Pool', Type 'API', QuotaArn arn:aws:servicequotas:<region>::cognito-idp/L-026ADBA3) plus L-A412573D, L-04F7DFB8, L-181E40D0, L-1B44D826, L-2D4120F0, L-3F0DE77D, L-55545DC8, L-5EAB0605, L-6621E65D, L-681BB884, L-71267F98, L-770A44F8, L-A01C9633, L-A585C375, L-BB3E7CCF, L-BC27731B, L-CFFBE34A, L-F122EFFD, L-F21F8BB4. For L-74D3DD04 AWS reports Adjustable false and the Description 'The maximum combined call rate (requests per second) for all API operations in the ClientAuthentication category. All operations within a category share the same quota. For the list of included operations, see <docs url>'.
Emulator: those rows are absent (got None); L-74D3DD04 is served with Adjustable true and the adjustable-variant Description '...you can request for all API operations in the ClientAuthentication category. Provision your rate limit within this quota from the Amazon Cognito console or APIs...'.
Why: a client enumerating Cognito user-pool quotas sees roughly half the catalog and is told a fixed category quota is adjustable, so quota-aware code (pre-flight capacity checks, RequestServiceQuotaIncrease flows) targets quotas that do not exist here and offers increases on a non-adjustable quota.
Fix: the seeded default-quota catalog rows for ServiceCode cognito-idp, read by the ListAWSDefaultServiceQuotas handler.
Traces: service-quotas-catalog-list-aws-default-service-quotas-cognito-idp#task#1.

Cause 2 of 10 — ServiceCode comprehend.
AWS: recorded behavior only. ~70 divergent keys: the catalog includes rows the emulator never emits, e.g. L-13A0494F (QuotaName 'DescribeTopicsDetectionJob throttle limit in transactions per second', Value 10.0, Adjustable false), L-243FFDDD ('CreateDocumentClassifier throttle limit in transactions per second', Value 1.0), L-0B530363 ('StopEntitiesDetectionJob throttle limit in transactions per second', Value 1.0), L-DFE056B4 (BatchDetectKeyPhrases, Adjustable true) and ~65 further codes; and L-C5F124CF carries Description 'The maximum number of flywheel iterations that you can run concurrently per account, in the current Region'.
Emulator: all those rows are missing (got None) and L-C5F124CF.Description is absent.
Why: the Comprehend throttle-rate catalog is effectively empty, so a client that reads per-API TPS quotas gets nothing to rate-limit against.
Fix: the seeded default-quota catalog rows for ServiceCode comprehend.
Traces: service-quotas-catalog-list-aws-default-service-quotas-comprehend#task#1.

Cause 3 of 10 — ServiceCode directconnect.
AWS: recorded behavior only. Rows L-3024BDA6 ('Routes per BGP session on private or transit virtual interfaces', Value 100.0, QuotaContext {ContextScope 'RESOURCE', ContextScopeType 'AWS::DirectConnect::PrivateAndTransitVirtualInterfaces'}), L-7B428EA3 ('Transit virtual interfaces per dedicated connection', Value 4.0, Period {MINUTE,5}, QuotaContext AWS::DirectConnect::Connections, UsageMetric ResourceCount), L-65FD60CB, L-42DEC0EF, L-53A26B6D, L-62B7491E, L-7F59CBF8, L-9BCB4CD9, L-A2659207 are returned, and L-59AD3548 / L-71C3BCCF carry Descriptions ('The maximum number of virtual interfaces for each Link Aggregation Group (LAG)' / '...per AWS Direct Connect gateway.').
Emulator: those rows are missing and the two Descriptions are absent — note the missing rows are exactly the ones carrying QuotaContext/Period, i.e. the resource-scoped quotas are not modelled at all.
Why: a client cannot discover resource-scoped Direct Connect quotas or their ContextScope, so per-connection/per-LAG capacity logic has no data.
Fix: the seeded default-quota catalog rows for ServiceCode directconnect, including the QuotaContext and Period members on them.
Traces: service-quotas-catalog-list-aws-default-service-quotas-directconnect#task#1.

Cause 4 of 10 — ServiceCode dms.
AWS: recorded behavior only. Descriptions are present on L-C2341CDC ('The maximum number of replication instances allowed in this account in the current Region.'), L-BBDCBDC8, L-7FD3593B, L-4182EDE9; rows L-D12045C2 ('Number of Instance Profiles', 60.0), L-27B24FAD ('Subnet groups', 60.0), L-9A47CA81 ('Number of Data Providers', 1000.0), L-8D962DAE, L-233F27C4, L-49123F1B, L-6FA8C1C1, L-70AA6054 are returned.
Emulator: those four Descriptions are absent and the eight rows are missing.
Why: half the DMS quota catalog is unreachable and the rows that do appear have no human-readable Description, which consoles and quota reports render.
Fix: the seeded default-quota catalog rows for ServiceCode dms.
Traces: service-quotas-catalog-list-aws-default-service-quotas-dms#task#1.

Cause 5 of 10 — ServiceCode dynamodb.
AWS: recorded behavior only. L-2A593B99.Description is 'Maximum limit on size of in flight incremental export requests. For more information, see <docs url>'.
Emulator: serves 'Maximum limit on concurrent data size of in flight incremental export requests. For more information, see <docs url>' — the fixed text differs ('size of' vs 'concurrent data size of'); the trailing docs URL is part of the fixed text and matches.
Why: the description text is a requirement for this error-free read path too — a client that surfaces or asserts on quota descriptions sees wording AWS never emits.
Fix: the seeded default-quota catalog row for dynamodb L-2A593B99.
Traces: service-quotas-catalog-list-aws-default-service-quotas-dynamodb#task#1.

Cause 6 of 10 — ServiceCode ebs.
AWS: recorded behavior only, and this one is a MISBINDING, not an omission: each QuotaCode must carry its own row. AWS returns L-651D1834 = 'Storage modifications for Cold HDD (sc1) volumes, in TiB' (Value 500.0), L-1D4D9345 = 'CompleteSnapshot requests per account' (UsageMetric.MetricDimensions.Resource 'CompleteSnapshot'), L-9CF3C2EB = 'Storage for Magnetic (standard) volumes, in TiB', L-C125AE42.Value 5000.0, L-94D7AB7D.Description 'The maximum number of pending snapshots per account that can be created using the StartSnapshot API.'
Emulator: L-651D1834 is served as 'Rate of DetachVolume requests' (Value 100.0), L-1D4D9345 as 'Rate of CreateVolume requests' (Resource 'CreateVolume'), L-9CF3C2EB as 'Storage for Cold HDD (sc1) volumes, in TiB', L-C125AE42.Value 1000.0, and L-94D7AB7D.Description as 'The maximum number of StartSnapshot pending snapshots per account.' — ~25 codes are shifted by one catalog position, so QuotaName, Value, Unit and UsageMetric all belong to the neighbouring quota.
Why: worse than a missing row — a client looking up an EBS quota by code gets a confident wrong number (500 TiB read as 100), so capacity and alarm thresholds are computed from another quota entirely.
Fix: the row lookup/ordering in the ListAWSDefaultServiceQuotas handler for ServiceCode ebs — rows must be keyed by QuotaCode, not by position. Related open issue 20261130T225151Z-service-quotas-listawsdefaultservicequotas-binds-quotaname-value-unit-and-adjustable-to.md describes the same misbinding for other service codes but does not carry this fixture's replay key.
Traces: service-quotas-catalog-list-aws-default-service-quotas-ebs#task#1.

Cause 7 of 10 — ServiceCode ecr.
AWS: recorded behavior only. L-241DEEBA = 'Filters per rule in a replication configuration' (Value 100.0, Unit 'None'); L-CB63E564 = 'Rate of image scans' (Value 1.0); L-343F3D94 is the layer-part size quota with the full Description '...This is only applicable if you are using Amazon ECR API actions directly to initiate multipart uploads for image push operations.'; L-0A556EFC and L-A1670B10 carry their full Descriptions; row L-CFEB8E8D is returned.
Emulator: L-241DEEBA is served as 'Repository policy length' (Value 10240.0, Unit 'Bytes'); L-CB63E564 as 'Rate of ListImages requests' (Value 100.0); the L-0A556EFC/L-A1670B10/L-343F3D94 Descriptions are truncated to a shorter sentence; L-CFEB8E8D is missing.
Why: same misbinding hazard as cause 6 — a replication-filter limit of 100 is read as a 10240-byte policy limit, and the quota a client needs is absent.
Fix: the seeded catalog rows and the QuotaCode-keyed lookup for ServiceCode ecr.
Traces: service-quotas-catalog-list-aws-default-service-quotas-ecr#task#1.

Cause 8 of 10 — ServiceCode elasticfilesystem.
AWS: recorded behavior only. L-03A6A61D = 'VPCs per file system' (Value 1.0); L-29770CF9 = 'Tags' ; Descriptions on L-336A920F, L-BFB6FB19 ('The maximum total provisioned throughput for all connected clients on an EFS file system') and L-1E30FF38 are the AWS wording.
Emulator: L-03A6A61D is served as 'Rate of DeleteAccessPoint requests' (Value 5.0); L-29770CF9 as 'Security groups per mount target'; the three Descriptions are paraphrases ('...for a file system using General Purpose performance mode...', '...across all of the file systems in an account', "...between two decreases of a file system's provisioned throughput"). ~15 codes are shifted.
Why: EFS quota lookups by code return another quota's name and value.
Fix: the seeded catalog rows and QuotaCode-keyed lookup for ServiceCode elasticfilesystem.
Traces: service-quotas-catalog-list-aws-default-service-quotas-elasticfilesystem#task#1.

Cause 9 of 10 — ServiceCode elasticloadbalancing.
AWS: recorded behavior only. L-7C45F98A = 'Reserved Network Load Balancer Capacity Units (LCUs) per Network Load Balancer, per availability zone' (Value 45000.0); L-B22855CB = 'Target Groups per Region' (Value 3000.0, UsageMetric.MetricDimensions.Resource 'TargetGroupsPerRegion'); L-EBC0C08B.Adjustable false with Description 'The maximum number of condition values per Rule'; L-A012D4E8.Value 6.0 with 'The maximum number of condition wildcards per Rule'.
Emulator: L-7C45F98A is served as 'Target groups per action per Application Load Balancer' (Value 5.0); L-B22855CB as 'Load balancers per target group' (Value 1.0, Resource 'LoadBalancersPerTargetGroup'); L-EBC0C08B.Adjustable true; L-A012D4E8.Value 5.0; and the condition Descriptions are lower-cased ('per rule' instead of 'per Rule').
Why: an ELB quota read by code yields a value three orders of magnitude off (45000 LCUs reported as 5), and the UsageMetric dimension a client uses to graph CloudWatch usage names the wrong resource.
Fix: the seeded catalog rows and QuotaCode-keyed lookup for ServiceCode elasticloadbalancing.
Traces: service-quotas-catalog-list-aws-default-service-quotas-elasticloadbalancing#task#1.

Cause 10 of 10 — ServiceCode glue.
AWS: recorded behavior only. L-94D025B7 = 'Max tables per account' (Value 1000000.0); L-4071B0E3 = 'Number of crawlers running concurrently per account' (Value 150.0, Description 'The maximum number of crawlers running concurrently in your account.'); L-7DD7C33A = 'Number of workflows' (Value 1000.0); L-ACAC12B6.Value 25.0; L-EEC98450 = 'Max jobs per trigger'; L-2E9FB93F = 'Max concurrent observations generation runs'.
Emulator: L-94D025B7 is served as 'Rate of BatchGetPartition requests' (Value 50.0); L-4071B0E3 as 'Security configurations per account' (Value 200.0) with no Description; L-7DD7C33A as 'Interactive sessions per account' (Value 100.0); L-ACAC12B6.Value 50.0; L-EEC98450 as 'Rate of GetUserDefinedFunction requests'; L-2E9FB93F as the schemas-per-account quota.
Why: Glue capacity planning reads 1,000,000 tables as 50 requests/second.
Fix: the seeded catalog rows and QuotaCode-keyed lookup for ServiceCode glue. Open issue 20261111T000000Z-service-quotas-listawsdefaultservicequotas-residual-misbound-rows-events-firehose-fms-fsx-gamelift-glue-imagebuilder.md names glue in its title but does not carry this fixture's replay key, so this cause is still unexercised by it.
Traces: service-quotas-catalog-list-aws-default-service-quotas-glue#task#1.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout. Summary: emulator_up true, steps_total 270, steps_passed 85, steps_mismatched 185, score_pct 31.5, bootstrap_signal false. Each of the ten clusters below is verdict=mismatch, expected_status 200 / actual_status 200, service=service-quotas, operation=ListAWSDefaultServiceQuotas, step_key task#1, stub_path empty, owned_by empty (no existing issue carries their replay keys).

1) fixture service-quotas-catalog-list-aws-default-service-quotas-cognito-idp, step task#1 — 22 divergent keys. Expected vs actual samples: $.Quotas[QuotaCode="L-026ADBA3"]: missing (expected the full 'Rate of UserAuthentication requests' row, Value 120.0, got None); $.Quotas[QuotaCode="L-74D3DD04"].Adjustable: expected False, got True; $.Quotas[QuotaCode="L-74D3DD04"].Description: expected '...for all API operations in the ClientAuthentication category. All operations within a category share the same quota...', got '...you can request for all API operations in the ClientAuthentication category. Provision your rate limit within this quota...'.
2) ...-comprehend#task#1 — ~70 keys; e.g. $.Quotas[QuotaCode="L-13A0494F"]: missing (expected 'DescribeTopicsDetectionJob throttle limit in transactions per second', Value 10.0, got None); $.Quotas[QuotaCode="L-C5F124CF"].Description: missing.
3) ...-directconnect#task#1 — 11 keys; e.g. $.Quotas[QuotaCode="L-3024BDA6"]: missing (expected row with QuotaContext {ContextScope 'RESOURCE', ContextScopeType 'AWS::DirectConnect::PrivateAndTransitVirtualInterfaces'}, Value 100.0, got None); $.Quotas[QuotaCode="L-59AD3548"].Description: missing.
4) ...-dms#task#1 — 12 keys; e.g. $.Quotas[QuotaCode="L-D12045C2"]: missing (expected 'Number of Instance Profiles', Value 60.0); $.Quotas[QuotaCode="L-C2341CDC"].Description: missing.
5) ...-dynamodb#task#1 — 1 key: $.Quotas[QuotaCode="L-2A593B99"].Description: value_mismatch (expected 'Maximum limit on size of in flight incremental export requests. ...', got 'Maximum limit on concurrent data size of in flight incremental export requests. ...').
6) ...-ebs#task#1 — ~70 keys; e.g. $.Quotas[QuotaCode="L-651D1834"].QuotaName: expected 'Storage modifications for Cold HDD (sc1) volumes, in TiB', got 'Rate of DetachVolume requests'; .Value expected 500.0, got 100.0; $.Quotas[QuotaCode="L-1D4D9345"].UsageMetric.MetricDimensions.Resource: expected 'CompleteSnapshot', got 'CreateVolume'; $.Quotas[QuotaCode="L-C125AE42"].Value: expected 5000.0, got 1000.0.
7) ...-ecr#task#1 — ~40 keys; e.g. $.Quotas[QuotaCode="L-241DEEBA"].QuotaName: expected 'Filters per rule in a replication configuration', got 'Repository policy length'; .Unit expected 'None', got 'Bytes'; .Value expected 100.0, got 10240.0; $.Quotas[QuotaCode="L-CB63E564"].Value: expected 1.0, got 100.0; $.Quotas[QuotaCode="L-CFEB8E8D"]: missing.
8) ...-elasticfilesystem#task#1 — ~45 keys; e.g. $.Quotas[QuotaCode="L-03A6A61D"].QuotaName: expected 'VPCs per file system', got 'Rate of DeleteAccessPoint requests'; .Value expected 1.0, got 5.0; $.Quotas[QuotaCode="L-29770CF9"].QuotaName: expected 'Tags', got 'Security groups per mount target'.
9) ...-elasticloadbalancing#task#1 — ~50 keys; e.g. $.Quotas[QuotaCode="L-7C45F98A"].Value: expected 45000.0, got 5.0; $.Quotas[QuotaCode="L-B22855CB"].Value: expected 3000.0, got 1.0 and .UsageMetric.MetricDimensions.Resource expected 'TargetGroupsPerRegion', got 'LoadBalancersPerTargetGroup'; $.Quotas[QuotaCode="L-EBC0C08B"].Adjustable: expected False, got True.
10) ...-glue#task#1 — 23 keys; e.g. $.Quotas[QuotaCode="L-94D025B7"].QuotaName: expected 'Max tables per account', got 'Rate of BatchGetPartition requests'; .Value expected 1000000.0, got 50.0; $.Quotas[QuotaCode="L-4071B0E3"].Description: missing; .Value expected 150.0, got 200.0.

Smithy evidence: ListAWSDefaultServiceQuotas output {Quotas: ServiceQuotaListDefinition, NextToken}, @paginated(items=Quotas); ServiceQuota members ServiceCode/ServiceName/QuotaArn/QuotaCode/QuotaName/Value(double 0..1e10)/Unit/Adjustable(default false)/GlobalQuota(default false)/UsageMetric/Period/QuotaContext/Description(@length max 350).

## Steps to Reproduce
1. git clone the repo and boot the emulator built from this checkout (it answers /__admin/health 200 and accepts on its data listener).
2. Replay the simparity-wire-aws-v1 wire corpus, or issue the single step directly: POST to the service-quotas endpoint with X-Amz-Target ServiceQuotasV20190624.ListAWSDefaultServiceQuotas and body {"ServiceCode":"cognito-idp"} (repeat with comprehend, directconnect, dms, dynamodb, ebs, ecr, elasticfilesystem, elasticloadbalancing, glue).
3. Compare the returned Quotas list against the recorded response for the same ServiceCode: index the rows by QuotaCode and diff every ServiceQuota member.
4. Observed: rows AWS returns are absent; Description is omitted or reworded; and for ebs/ecr/elasticfilesystem/elasticloadbalancing/glue the row served under a QuotaCode carries a different quota's QuotaName/Value/Unit/Adjustable/UsageMetric.
5. Re-replay all ten fixture steps listed under Traces to confirm a fix; each ServiceCode is an independent cause.
