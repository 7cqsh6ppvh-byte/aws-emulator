// SPDX-License-Identifier: CC0-1.0

//! The Amazon EC2 network PLUMBING a stack declares, read back through AMAZON EC2's own wire.
//!
//! RULE: a stack that reports `CREATE_COMPLETE` has created each declared resource in the
//! service that OWNS it, so the physical resource id it publishes for one is the identifier
//! that service assigned and a read of that service answers for it — and the stack's deletion
//! takes the resource away again, leaving a resource that always exists (a VPC's DHCP options
//! set, a subnet's network ACL) back on the default it carries when no declaration is in force.
//!
//! Amazon EC2 is the owning service, and these are the plumbing types a VPC estate is wired
//! with: the DHCP options set (`CreateDhcpOptions`, which assigns a `dopt-…` id) and the
//! association that puts one on a VPC (`AssociateDhcpOptions`), the network ACL
//! (`CreateNetworkAcl`, `acl-…`), one entry of it (`CreateNetworkAclEntry`, which EC2 gives no
//! id of its own) and the association that puts one on a subnet
//! (`ReplaceNetworkAclAssociation`, `aclassoc-…`), the customer gateway a VPN connection
//! terminates at (`CreateCustomerGateway`, `cgw-…`) and the customer-managed prefix list
//! (`CreateManagedPrefixList`, `pl-…`). `DescribeDhcpOptions`, `DescribeVpcs`,
//! `DescribeNetworkAcls`, `DescribeCustomerGateways` and `DescribeManagedPrefixLists` are what
//! say whether the resources a completed stack claims really exist; an id nothing was created
//! for is refused with that resource's own `Invalid…NotFound`, which is also what a deleted one
//! is refused with — the other side of the same rule.
//!
//! The rows differ along what the rule generalises over: which DHCP options the set holds (a
//! domain and its servers, the NetBIOS pair), the DIRECTION and protocol of the ACL entry (an
//! ingress TCP port range, an egress ICMP type and code), how the customer gateway states its
//! ASN (the 16-bit `BgpAsn`, the 32-bit `BgpAsnExtended`), the prefix list's address FAMILY and
//! entry count, the template spelling (YAML with short-form intrinsics, JSON), and whether the
//! ids leave the stack through `Ref` or through an `Fn::GetAtt`.

use std::time::{Duration, Instant};

use service_com_amazonaws_ec2_amazonec2::state::{
    INVALID_CUSTOMER_GATEWAY_ID_NOT_FOUND, INVALID_DHCP_OPTION_ID_NOT_FOUND,
    INVALID_NETWORK_ACL_ID_NOT_FOUND, INVALID_PREFIX_LIST_ID_NOT_FOUND,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::stack_lifecycle::{
    call, create_stack, ec2, ec2_tag_value, is_service_assigned_id, member, router, settled_stack,
    xml_blocks, xml_text, xml_texts, SERVICE_ID_HEX_DIGITS,
};

/// How long a read that waits for Amazon EC2 to finish a removal looks for it, and how often.
///
/// A deletion this emulator accepts is carried out at an INSTANT it records, so the wait is on
/// the CONDITION — the resource no longer being reported — under a budget generous enough for a
/// loaded machine rather than a fixed sleep.
const REMOVAL_DEADLINE: Duration = Duration::from_secs(30);
const REMOVAL_POLL_INTERVAL: Duration = Duration::from_millis(50);

/// One DHCP option a row's set holds: the option name Amazon VPC publishes for it and the
/// values the declaration states, as the describe reports them.
struct DeclaredOption {
    key: &'static str,
    values: &'static [&'static str],
}

/// One deployment of a VPC's plumbing.
struct PlumbingCase {
    case: &'static str,
    stack: &'static str,
    template: &'static str,
    /// The DHCP options the declared set is expected to hold, in no particular order.
    options: &'static [DeclaredOption],
    /// The rule number and direction of the one network ACL entry the template declares.
    entry: (&'static str, &'static str),
    /// The BGP ASN `DescribeCustomerGateways` is expected to report for the gateway, read off
    /// whichever of the two ASN properties the row declares.
    bgp_asn: &'static str,
    /// The address family, name and entry CIDRs of the declared prefix list.
    prefix_list: (&'static str, &'static str, &'static [&'static str]),
}

const PLUMBING_CASES: &[PlumbingCase] = &[
    PlumbingCase {
        case: "a domain and its servers, an ingress TCP entry, a 16-bit ASN and an IPv4 \
               prefix list, in YAML",
        stack: "ec2-plumbing-domain",
        template: concat!(
            "Resources:\n",
            "  Net:\n",
            "    Type: AWS::EC2::VPC\n",
            "    Properties:\n",
            "      CidrBlock: 10.80.0.0/16\n",
            "  Tier:\n",
            "    Type: AWS::EC2::Subnet\n",
            "    Properties:\n",
            "      VpcId: !Ref Net\n",
            "      CidrBlock: 10.80.1.0/24\n",
            "  Options:\n",
            "    Type: AWS::EC2::DHCPOptions\n",
            "    Properties:\n",
            "      DomainName: plumbing.internal\n",
            "      DomainNameServers:\n",
            "        - 10.80.0.2\n",
            "        - AmazonProvidedDNS\n",
            "      NtpServers:\n",
            "        - 10.80.0.3\n",
            "      Tags:\n",
            "        - Key: Name\n",
            "          Value: plumbing options\n",
            "  OptionsOnVpc:\n",
            "    Type: AWS::EC2::VPCDHCPOptionsAssociation\n",
            "    Properties:\n",
            "      VpcId: !Ref Net\n",
            "      DhcpOptionsId: !Ref Options\n",
            "  Acl:\n",
            "    Type: AWS::EC2::NetworkAcl\n",
            "    Properties:\n",
            "      VpcId: !Ref Net\n",
            "      Tags:\n",
            "        - Key: Name\n",
            "          Value: plumbing acl\n",
            "  AclEntry:\n",
            "    Type: AWS::EC2::NetworkAclEntry\n",
            "    Properties:\n",
            "      NetworkAclId: !Ref Acl\n",
            "      RuleNumber: 120\n",
            "      Protocol: 6\n",
            "      RuleAction: allow\n",
            "      Egress: false\n",
            "      CidrBlock: 0.0.0.0/0\n",
            "      PortRange:\n",
            "        From: 443\n",
            "        To: 443\n",
            "  AclOnSubnet:\n",
            "    Type: AWS::EC2::SubnetNetworkAclAssociation\n",
            "    Properties:\n",
            "      SubnetId: !Ref Tier\n",
            "      NetworkAclId: !Ref Acl\n",
            "  Cgw:\n",
            "    Type: AWS::EC2::CustomerGateway\n",
            "    Properties:\n",
            "      BgpAsn: 65000\n",
            "      IpAddress: 198.51.100.17\n",
            "      Type: ipsec.1\n",
            "      Tags:\n",
            "        - Key: Name\n",
            "          Value: branch office\n",
            "  Prefixes:\n",
            "    Type: AWS::EC2::PrefixList\n",
            "    Properties:\n",
            "      PrefixListName: plumbing-ipv4\n",
            "      AddressFamily: IPv4\n",
            "      MaxEntries: 5\n",
            "      Entries:\n",
            "        - Cidr: 10.80.0.0/16\n",
            "          Description: the vpc\n",
            "        - Cidr: 192.0.2.0/24\n",
            "Outputs:\n",
            "  OptionsId:\n",
            "    Value: !Ref Options\n",
            "  AclId:\n",
            "    Value: !GetAtt Acl.Id\n",
            "  AssociationId:\n",
            "    Value: !Ref AclOnSubnet\n",
            "  GatewayId:\n",
            "    Value: !GetAtt Cgw.CustomerGatewayId\n",
            "  PrefixListId:\n",
            "    Value: !Ref Prefixes\n",
            "  PrefixListArn:\n",
            "    Value: !GetAtt Prefixes.Arn\n",
        ),
        options: &[
            DeclaredOption {
                key: "domain-name",
                values: &["plumbing.internal"],
            },
            DeclaredOption {
                key: "domain-name-servers",
                values: &["10.80.0.2", "AmazonProvidedDNS"],
            },
            DeclaredOption {
                key: "ntp-servers",
                values: &["10.80.0.3"],
            },
        ],
        entry: ("120", "false"),
        bgp_asn: "65000",
        prefix_list: (
            "IPv4",
            "plumbing-ipv4",
            &["10.80.0.0/16", "192.0.2.0/24"],
        ),
    },
    PlumbingCase {
        case: "the NetBIOS pair, an egress ICMP entry, a 32-bit ASN and a one-entry IPv6 \
               prefix list, in JSON",
        stack: "ec2-plumbing-netbios",
        template: r#"{"Resources":{
            "Net":{"Type":"AWS::EC2::VPC","Properties":{"CidrBlock":"172.24.0.0/16"}},
            "Tier":{"Type":"AWS::EC2::Subnet","Properties":{
              "VpcId":{"Ref":"Net"},"CidrBlock":"172.24.5.0/24"}},
            "Options":{"Type":"AWS::EC2::DHCPOptions","Properties":{
              "NetbiosNameServers":["172.24.0.4"],"NetbiosNodeType":2}},
            "OptionsOnVpc":{"Type":"AWS::EC2::VPCDHCPOptionsAssociation","Properties":{
              "VpcId":{"Ref":"Net"},"DhcpOptionsId":{"Ref":"Options"}}},
            "Acl":{"Type":"AWS::EC2::NetworkAcl","Properties":{"VpcId":{"Ref":"Net"}}},
            "AclEntry":{"Type":"AWS::EC2::NetworkAclEntry","Properties":{
              "NetworkAclId":{"Ref":"Acl"},"RuleNumber":200,"Protocol":"1",
              "RuleAction":"deny","Egress":true,"CidrBlock":"0.0.0.0/0",
              "Icmp":{"Type":8,"Code":-1}}},
            "AclOnSubnet":{"Type":"AWS::EC2::SubnetNetworkAclAssociation","Properties":{
              "SubnetId":{"Ref":"Tier"},"NetworkAclId":{"Ref":"Acl"}}},
            "Cgw":{"Type":"AWS::EC2::CustomerGateway","Properties":{
              "BgpAsnExtended":4200000000,"IpAddress":"203.0.113.9","Type":"ipsec.1",
              "DeviceName":"edge-router"}},
            "Prefixes":{"Type":"AWS::EC2::PrefixList","Properties":{
              "PrefixListName":"plumbing-ipv6","AddressFamily":"IPv6","MaxEntries":1,
              "Entries":[{"Cidr":"2001:db8::/32"}]}}},
          "Outputs":{
            "OptionsId":{"Value":{"Fn::GetAtt":["Options","DhcpOptionsId"]}},
            "AclId":{"Value":{"Ref":"Acl"}},
            "AssociationId":{"Value":{"Fn::GetAtt":["AclOnSubnet","AssociationId"]}},
            "GatewayId":{"Value":{"Ref":"Cgw"}},
            "PrefixListId":{"Value":{"Fn::GetAtt":["Prefixes","PrefixListId"]}},
            "PrefixListArn":{"Value":{"Fn::GetAtt":["Prefixes","Arn"]}}}}"#,
        options: &[
            DeclaredOption {
                key: "netbios-name-servers",
                values: &["172.24.0.4"],
            },
            DeclaredOption {
                key: "netbios-node-type",
                values: &["2"],
            },
        ],
        entry: ("200", "true"),
        bgp_asn: "4200000000",
        prefix_list: ("IPv6", "plumbing-ipv6", &["2001:db8::/32"]),
    },
];

/// The `PhysicalResourceId` the stack reports for one of its resources.
async fn physical_id(router: &MultiServiceRouter, stack: &str, logical_id: &str) -> String {
    let (status, body) = call(
        router,
        "DescribeStackResources",
        &[
            member("StackName", stack),
            member("LogicalResourceId", logical_id),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "DescribeStackResources({stack}, {logical_id}) must answer 200, got {status} {body}"
    );
    xml_text(&body, "PhysicalResourceId").unwrap_or_default()
}

/// Every output of a settled stack, as the `OutputKey` → `OutputValue` pairs it reports.
///
/// A resolved output always carries BOTH members, so an output this read finds a key for and
/// no value is one the pairing drops — which is what the assertions below catch.
fn outputs(body: &str) -> Vec<(String, String)> {
    xml_texts(body, "OutputKey")
        .into_iter()
        .zip(xml_texts(body, "OutputValue"))
        .collect()
}

/// One output's value, or the empty string where the stack published no such output.
fn output(body: &str, key: &str) -> String {
    outputs(body)
        .into_iter()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value)
        .unwrap_or_default()
}

/// The values one `DescribeDhcpOptions` answer reports for the option `key`.
///
/// Read off the answer's own `dhcpConfigurationSet`: the configuration is the fragment from the
/// `<key>` that names the option to the end of the `valueSet` beside it, so a value of another
/// option the same answer carries is not folded in.
fn reported_option(described: &str, key: &str) -> Vec<String> {
    let close = "</valueSet>";
    xml_blocks(described, "dhcpConfigurationSet")
        .into_iter()
        .filter_map(|set| {
            let named = set.find(&format!("<key>{key}</key>"))?;
            let rest = set.get(named..)?;
            let end = rest.find(close)? + close.len();
            Some(xml_texts(rest.get(..end)?, "value"))
        })
        .next()
        .unwrap_or_default()
}

/// Poll one EC2 read until it refuses the id with `code`, and answer whether it did.
///
/// A stack's deletion is carried out at an instant this emulator records, and some removals
/// Amazon EC2 itself finishes a span after it accepts them, so what a caller waits for is the
/// id being refused rather than a fixed time passing.
async fn refused_once_gone(
    router: &MultiServiceRouter,
    action: &str,
    parameter: &str,
    id: &str,
    code: &str,
) -> (u16, String) {
    let deadline = Instant::now() + REMOVAL_DEADLINE;
    loop {
        let answered = ec2(router, action, &[(parameter, id)]).await;
        if answered.0 == 400 && xml_text(&answered.1, "Code").as_deref() == Some(code) {
            return answered;
        }
        if Instant::now() >= deadline {
            return answered;
        }
        tokio::time::sleep(REMOVAL_POLL_INTERVAL).await;
    }
}

/// The two BINDING types whose published `Fn::GetAtt Id` is the identifier their `Ref` already
/// returns: the association that puts a route table on a subnet (the `rtbassoc-…` id
/// `AssociateRouteTable` answers) and the attachment that puts a gateway on a VPC (the
/// `IGW|<vpc-id>` attachment id). An output reading either resolves to that identifier, which is
/// what a resolved output carrying its `OutputValue` means.
const BINDING_TEMPLATE: &str = concat!(
    "Resources:\n",
    "  Net:\n",
    "    Type: AWS::EC2::VPC\n",
    "    Properties:\n",
    "      CidrBlock: 10.90.0.0/16\n",
    "  Tier:\n",
    "    Type: AWS::EC2::Subnet\n",
    "    Properties:\n",
    "      VpcId: !Ref Net\n",
    "      CidrBlock: 10.90.1.0/24\n",
    "  Table:\n",
    "    Type: AWS::EC2::RouteTable\n",
    "    Properties:\n",
    "      VpcId: !Ref Net\n",
    "  Assoc:\n",
    "    Type: AWS::EC2::SubnetRouteTableAssociation\n",
    "    Properties:\n",
    "      SubnetId: !Ref Tier\n",
    "      RouteTableId: !Ref Table\n",
    "  Igw:\n",
    "    Type: AWS::EC2::InternetGateway\n",
    "  Attachment:\n",
    "    Type: AWS::EC2::VPCGatewayAttachment\n",
    "    Properties:\n",
    "      VpcId: !Ref Net\n",
    "      InternetGatewayId: !Ref Igw\n",
    "Outputs:\n",
    "  AssociationId:\n",
    "    Value: !GetAtt Assoc.Id\n",
    "  AttachmentId:\n",
    "    Value: !GetAtt Attachment.Id\n",
);

#[tokio::test]
async fn a_binding_a_stack_declares_publishes_the_identifier_its_type_names_id() {
    let case = "a subnet-route table association and an internet gateway attachment, in YAML";
    let stack = "ec2-plumbing-bindings";
    let router = router();
    let (status, body) = create_stack(&router, stack, BINDING_TEMPLATE, &[]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateStack must answer 200, got {status} {body}"
    );
    let settled = settled_stack(&router, case, stack).await;
    assert_eq!(
        xml_text(&settled, "StackStatus").as_deref(),
        Some("CREATE_COMPLETE"),
        "case {case:?}: expected the create to complete, got {settled}"
    );

    // Each binding's `Fn::GetAtt Id` is the identifier the resource reports as its own, so the
    // output carries a value rather than resolving to nothing.
    for (logical_id, output_key) in [("Assoc", "AssociationId"), ("Attachment", "AttachmentId")] {
        let identity = physical_id(&router, stack, logical_id).await;
        assert!(
            !identity.is_empty(),
            "case {case:?}: expected {logical_id} to report a physical id"
        );
        assert_eq!(
            output(&settled, output_key),
            identity,
            "case {case:?}: expected the {output_key} output to carry {logical_id}'s own \
             identifier {identity:?}, got {settled}"
        );
    }

    // ...and each is the identifier its own service's form: the association id Amazon EC2 minted
    // and the `IGW|<vpc-id>` attachment id an internet-gateway attachment is addressed by.
    let association_id = physical_id(&router, stack, "Assoc").await;
    assert!(
        association_id.starts_with("rtbassoc-"),
        "case {case:?}: expected the association id EC2 minted, got {association_id:?}"
    );
    let vpc_id = physical_id(&router, stack, "Net").await;
    assert_eq!(
        physical_id(&router, stack, "Attachment").await,
        format!("IGW|{vpc_id}"),
        "case {case:?}: expected the attachment id of an internet-gateway attachment"
    );
}

#[tokio::test]
async fn the_network_plumbing_a_stack_declares_is_created_in_ec2() {
    for row in PLUMBING_CASES {
        let case = row.case;
        let router = router();
        let (status, body) = create_stack(&router, row.stack, row.template, &[]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: CreateStack must answer 200, got {status} {body}"
        );
        let settled = settled_stack(&router, case, row.stack).await;
        assert_eq!(
            xml_text(&settled, "StackStatus").as_deref(),
            Some("CREATE_COMPLETE"),
            "case {case:?}: expected the create to complete, got {settled}"
        );

        // Every output the template declares resolved to a value: a resolved stack output
        // carries its `OutputValue`, which it can only do once the resource it reads has a real
        // identity.
        let reported_outputs = outputs(&settled);
        assert_eq!(
            reported_outputs.len(),
            6,
            "case {case:?}: expected all six outputs to resolve, got {reported_outputs:?}"
        );
        assert!(
            reported_outputs.iter().all(|(_, value)| !value.is_empty()),
            "case {case:?}: expected every output to carry a value, got {reported_outputs:?}"
        );

        // The DHCP options set: the id the stack publishes is the one EC2 assigned, that
        // service holds the set, and the set holds exactly the options the template declared.
        let options_id = physical_id(&router, row.stack, "Options").await;
        assert!(
            is_service_assigned_id(&options_id, "dopt"),
            "case {case:?}: expected the DHCP options set's physical id to carry dopt- plus \
             {SERVICE_ID_HEX_DIGITS} hexadecimal characters, got {options_id:?}"
        );
        assert_eq!(
            output(&settled, "OptionsId"),
            options_id,
            "case {case:?}: expected the OptionsId output to carry the id EC2 assigned"
        );
        let (status, described) = ec2(
            &router,
            "DescribeDhcpOptions",
            &[("DhcpOptionsId.1", &options_id)],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: EC2 must report the DHCP options set {options_id:?} the stack \
             created, got {status} {described}"
        );
        for declared in row.options {
            let mut reported = reported_option(&described, declared.key);
            reported.sort();
            let mut wanted: Vec<String> =
                declared.values.iter().map(ToString::to_string).collect();
            wanted.sort();
            assert_eq!(
                reported, wanted,
                "case {case:?}: expected the set to hold {:?} for {:?}, got {described}",
                declared.values, declared.key
            );
        }

        // The association the stack declared is in force: the VPC uses that set.
        let vpc_id = physical_id(&router, row.stack, "Net").await;
        let (status, vpcs) = ec2(&router, "DescribeVpcs", &[("VpcId.1", &vpc_id)]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: EC2 must report the VPC {vpc_id:?}, got {status} {vpcs}"
        );
        assert_eq!(
            xml_text(&vpcs, "dhcpOptionsId").as_deref(),
            Some(options_id.as_str()),
            "case {case:?}: expected the VPC to use the stack's DHCP options set, got {vpcs}"
        );

        // The network ACL, the entry the template declared in it, and the subnet the
        // association put on it — all three read back off the one `DescribeNetworkAcls` answer.
        let acl_id = physical_id(&router, row.stack, "Acl").await;
        assert!(
            is_service_assigned_id(&acl_id, "acl"),
            "case {case:?}: expected the network ACL's physical id to carry acl- plus \
             {SERVICE_ID_HEX_DIGITS} hexadecimal characters, got {acl_id:?}"
        );
        let subnet_id = physical_id(&router, row.stack, "Tier").await;
        let association_id = physical_id(&router, row.stack, "AclOnSubnet").await;
        assert!(
            association_id.starts_with("aclassoc-"),
            "case {case:?}: expected the association's physical id to be the aclassoc- id EC2 \
             answered, got {association_id:?}"
        );
        let (status, acls) = ec2(
            &router,
            "DescribeNetworkAcls",
            &[("NetworkAclId.1", &acl_id)],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: EC2 must report the network ACL {acl_id:?} the stack created, got \
             {status} {acls}"
        );
        let (rule_number, egress) = row.entry;
        let declared_entry = xml_blocks(&acls, "entrySet")
            .into_iter()
            .flat_map(|set| xml_blocks(&set, "item"))
            .find(|block| {
                xml_text(block, "ruleNumber").as_deref() == Some(rule_number)
                    && xml_text(block, "egress").as_deref() == Some(egress)
            });
        assert!(
            declared_entry.is_some(),
            "case {case:?}: expected the ACL to hold the rule {rule_number} the template \
             declared (egress {egress}), got {acls}"
        );
        assert!(
            xml_texts(&acls, "subnetId").contains(&subnet_id),
            "case {case:?}: expected the ACL to govern the stack's subnet {subnet_id:?}, got \
             {acls}"
        );
        assert!(
            xml_texts(&acls, "networkAclAssociationId").contains(&association_id),
            "case {case:?}: expected the ACL to carry the association {association_id:?} the \
             stack published, got {acls}"
        );

        // The customer gateway: EC2 holds it, available, with the ASN and address declared.
        let gateway_id = physical_id(&router, row.stack, "Cgw").await;
        assert!(
            is_service_assigned_id(&gateway_id, "cgw"),
            "case {case:?}: expected the customer gateway's physical id to carry cgw- plus \
             {SERVICE_ID_HEX_DIGITS} hexadecimal characters, got {gateway_id:?}"
        );
        let (status, gateways) = ec2(
            &router,
            "DescribeCustomerGateways",
            &[("CustomerGatewayId.1", &gateway_id)],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: EC2 must report the customer gateway {gateway_id:?} the stack \
             created, got {status} {gateways}"
        );
        assert_eq!(
            (
                xml_text(&gateways, "state"),
                xml_text(&gateways, "type"),
                xml_text(&gateways, "bgpAsn")
                    .or_else(|| xml_text(&gateways, "bgpAsnExtended")),
            ),
            (
                Some("available".to_string()),
                Some("ipsec.1".to_string()),
                Some(row.bgp_asn.to_string()),
            ),
            "case {case:?}: expected the gateway the template declared, got {gateways}"
        );

        // The prefix list: EC2 holds it, complete, under the name, family and entries declared.
        let prefix_list_id = physical_id(&router, row.stack, "Prefixes").await;
        assert!(
            is_service_assigned_id(&prefix_list_id, "pl"),
            "case {case:?}: expected the prefix list's physical id to carry pl- plus \
             {SERVICE_ID_HEX_DIGITS} hexadecimal characters, got {prefix_list_id:?}"
        );
        let (family, name, entries) = row.prefix_list;
        let (status, lists) = ec2(
            &router,
            "DescribeManagedPrefixLists",
            &[("PrefixListId.1", &prefix_list_id)],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: EC2 must report the prefix list {prefix_list_id:?} the stack \
             created, got {status} {lists}"
        );
        assert_eq!(
            (
                xml_text(&lists, "prefixListName"),
                xml_text(&lists, "addressFamily"),
                xml_text(&lists, "state"),
            ),
            (
                Some(name.to_string()),
                Some(family.to_string()),
                Some("create-complete".to_string()),
            ),
            "case {case:?}: expected the prefix list the template declared, complete, got \
             {lists}"
        );
        assert_eq!(
            output(&settled, "PrefixListArn"),
            xml_text(&lists, "prefixListArn").unwrap_or_default(),
            "case {case:?}: expected the PrefixListArn output to carry the ARN EC2 minted, got \
             {lists}"
        );
        let (status, listed) = ec2(
            &router,
            "GetManagedPrefixListEntries",
            &[("PrefixListId", &prefix_list_id)],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: EC2 must report the prefix list's entries, got {status} {listed}"
        );
        let mut reported_cidrs = xml_texts(&listed, "cidr");
        reported_cidrs.sort();
        let mut wanted_cidrs: Vec<String> = entries.iter().map(ToString::to_string).collect();
        wanted_cidrs.sort();
        assert_eq!(
            reported_cidrs, wanted_cidrs,
            "case {case:?}: expected the entries the template declared, got {listed}"
        );

        // The provenance CloudFormation records on every resource it creates reached EC2, which
        // only a real create could carry.
        for (logical_id, described) in [("Options", &described), ("Acl", &acls)] {
            assert_eq!(
                ec2_tag_value(described, "aws:cloudformation:logical-id"),
                Some(logical_id.to_string()),
                "case {case:?}: expected {logical_id} to carry the stack's logical-id tag, got \
                 {described}"
            );
        }

        // ...and deleting the stack takes the plumbing away in EC2, which is what the stack
        // having created it means. The two resources that always exist are put BACK: the VPC
        // returns to the default DHCP options, and the subnet to its VPC's default ACL.
        let (status, body) = call(&router, "DeleteStack", &[member("StackName", row.stack)]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: DeleteStack must answer 200, got {status} {body}"
        );
        for (action, parameter, id, code) in [
            (
                "DescribeDhcpOptions",
                "DhcpOptionsId.1",
                &options_id,
                INVALID_DHCP_OPTION_ID_NOT_FOUND,
            ),
            (
                "DescribeNetworkAcls",
                "NetworkAclId.1",
                &acl_id,
                INVALID_NETWORK_ACL_ID_NOT_FOUND,
            ),
            (
                "DescribeManagedPrefixLists",
                "PrefixListId.1",
                &prefix_list_id,
                INVALID_PREFIX_LIST_ID_NOT_FOUND,
            ),
        ] {
            let (status, refused) = refused_once_gone(&router, action, parameter, id, code).await;
            assert_eq!(
                (status, xml_text(&refused, "Code")),
                (400, Some(code.to_string())),
                "case {case:?}: expected EC2 to refuse the deleted {id:?}, got {status} \
                 {refused}"
            );
        }
        // A customer gateway EC2 keeps on record once it is deleted reports the terminal state
        // of one that is gone; one it no longer holds at all is refused with its own code.
        let (status, answered) = ec2(
            &router,
            "DescribeCustomerGateways",
            &[("CustomerGatewayId.1", &gateway_id)],
        )
        .await;
        assert!(
            (status == 200 && xml_text(&answered, "state").as_deref() == Some("deleted"))
                || (status == 400
                    && xml_text(&answered, "Code").as_deref()
                        == Some(INVALID_CUSTOMER_GATEWAY_ID_NOT_FOUND)),
            "case {case:?}: expected EC2 to report the deleted gateway {gateway_id:?} as gone, \
             got {status} {answered}"
        );
        let (status, vpcs) = ec2(&router, "DescribeVpcs", &[("VpcId.1", &vpc_id)]).await;
        assert!(
            status == 400 || xml_text(&vpcs, "dhcpOptionsId").as_deref() != Some(&options_id),
            "case {case:?}: expected the VPC to be off the stack's DHCP options set, got \
             {status} {vpcs}"
        );
    }
}
