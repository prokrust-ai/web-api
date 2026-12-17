"""Actual chart invariants: opted-in identity and bounded opt-in STS egress; no cluster access."""
import json,subprocess,unittest
import test_helm_placement as placement

class AwsIdentityChart(unittest.TestCase):
    def setUp(self):
        self.fixture=placement.PlacementRender();self.fixture.setUp()
    def tearDown(self):self.fixture.tearDown()
    def render(self,provider='IRSA',family='IPv4',cidr=None,skip=False,role='arn:aws:iam::123456789012:role/artifacts',valid=True,networks=None,hosts=None,aws_enabled=True):
        cidr=cidr or ('198.51.100.20/32' if family=='IPv4' else '2001:db8::20/128')
        args=self.fixture.command(skip_schema=skip)+['--set-json','webApi.artifactWorkloadIdentity='+json.dumps({'provider':provider,'roleArn':role}),'--set-json','global.networkFamily='+json.dumps(family),'--set-json','global.networkPolicy.awsAuth='+json.dumps({'enabled':aws_enabled,'stsCIDRs':[cidr] if hosts is None else hosts,'podIdentityAgentEnabled':provider=='EKSPodIdentity'})]
        if networks is not None:args+=['--set-json','awsAuth.stsNetworkCIDRs='+json.dumps(networks)]
        result=subprocess.run(args,capture_output=True,text=True,timeout=30)
        if not valid:
            self.assertNotEqual(result.returncode, 0)
            self.assertRegex(result.stderr, r"artifactWorkloadIdentity|AWS STS|stsCIDRs|stsNetworkCIDRs")
            return []
        self.assertEqual(result.returncode,0,result.stderr);return json.loads(result.stdout[result.stdout.index('{'):])['objects']
    def test_workspace_irsa_projects_one_rotating_token_and_scoped_sts_egress(self):
        args = self.fixture.command(parent=True) + [
            "--set", "web-api.webApi.workspaceIRSA=true",
            "--set-json", "global.networkPolicy.awsAuth=" + json.dumps({
                "enabled": True, "stsCIDRs": ["198.51.100.20/32"], "podIdentityAgentEnabled": True,
            }),
        ]
        output = subprocess.check_output(args, text=True)
        objects = json.loads(output[output.index("{"):])["objects"]
        sa = next(item for item in objects if item["kind"] == "ServiceAccount")
        self.assertNotIn("annotations", sa["metadata"])
        role, = [item for item in objects if item["kind"] == "Role"]
        binding, = [item for item in objects if item["kind"] == "RoleBinding"]
        self.assertEqual(role["metadata"]["namespace"], "placement-test")
        self.assertEqual(role["rules"], [{
            "apiGroups": [""], "resources": ["serviceaccounts"],
            "resourceNames": ["prokrust-web-api"], "verbs": ["get"],
        }])
        self.assertEqual(binding["roleRef"]["name"], role["metadata"]["name"])
        self.assertEqual(binding["metadata"]["namespace"], "placement-test")
        self.assertEqual(binding["subjects"], [{
            "kind": "ServiceAccount", "name": "prokrust-web-api", "namespace": "placement-test",
        }])
        pod = next(item for item in objects if item["kind"] == "Deployment")["spec"]["template"]
        self.assertEqual(pod["metadata"]["labels"]["prokrust.ai/aws-auth"], "true")
        self.assertNotIn("prokrust.ai/aws-pod-identity", pod["metadata"]["labels"])
        container = pod["spec"]["containers"][0]
        env = {item["name"]: item for item in container["env"]}
        self.assertEqual(env["RP_ARTIFACT_AUTH_MODE"]["value"], "workspace-irsa")
        self.assertEqual(env["RP_ARTIFACT_WEB_IDENTITY_TOKEN_FILE"]["value"], "/var/run/prokrust/aws/token")
        self.assertEqual(env["PROKRUST_WEB_API_SERVICE_ACCOUNT_NAME"]["valueFrom"]["fieldRef"]["fieldPath"], "spec.serviceAccountName")
        self.assertEqual(env["PROKRUST_WEB_API_SERVICE_ACCOUNT_NAMESPACE"]["valueFrom"]["fieldRef"]["fieldPath"], "metadata.namespace")
        for key in ["AWS_ROLE_ARN", "AWS_WEB_IDENTITY_TOKEN_FILE", "RP_ARTIFACT_AWS_ROLE_ARN", "RP_ARTIFACT_AWS_IDENTITY_PROVIDER"]:
            self.assertNotIn(key, env)
        self.assertIn({"name": "artifact-aws-token", "mountPath": "/var/run/prokrust/aws", "readOnly": True}, container["volumeMounts"])
        self.assertIn({"name": "artifact-aws-token", "projected": {
            "defaultMode": 0o440, "sources": [{"serviceAccountToken": {
                "path": "token", "audience": "sts.amazonaws.com", "expirationSeconds": 3600,
            }}],
        }}, pod["spec"]["volumes"])
        network = next(item for item in objects if item["metadata"]["name"] == "prokrust-web-api-aws-auth")
        self.assertEqual(network["spec"]["egress"], [{
            "to": [{"ipBlock": {"cidr": "198.51.100.20/32"}}],
            "ports": [{"protocol": "TCP", "port": 443}],
        }])

    def test_workspace_irsa_rejects_provider_conflicts_even_without_schema(self):
        for key, value in [
            ("artifactWorkloadIdentity", {"provider": "IRSA", "roleArn": "arn:aws:iam::123456789012:role/other"}),
            ("artifactFederation", {"configMapName": "gcp", "configKey": "config", "audience": "gcp"}),
            ("workspaceIRSA", "true"),
        ]:
            with self.subTest(key=key):
                args = self.fixture.command(skip_schema=True) + [
                    "--set-json", "webApi.workspaceIRSA=true", "--set-json", "webApi." + key + "=" + json.dumps(value),
                ]
                result = subprocess.run(args, capture_output=True, text=True, timeout=30)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("workspaceIRSA", result.stderr)

    def test_providers_and_families_keep_exact_identity_and_network_scope(self):
        for family in ('IPv4','IPv6'):
            for provider in ('IRSA','EKSPodIdentity'):
                with self.subTest(family=family,provider=provider):
                    objects=self.render(provider,family);pod=self.fixture.pod(objects);sa=next(x for x in objects if x['kind']=='ServiceAccount');annotations=sa['metadata']['annotations'];env={x['name']:x for x in pod['containers'][0]['env']}
                    self.assertEqual(env['RP_ARTIFACT_AWS_ROLE_ARN']['value'],'arn:aws:iam::123456789012:role/artifacts');self.assertEqual(env['PROKRUST_WEB_API_SERVICE_ACCOUNT_NAME']['valueFrom']['fieldRef']['fieldPath'],'spec.serviceAccountName')
                    self.assertEqual(env['RP_ARTIFACT_AWS_IDENTITY_PROVIDER']['value'],'irsa' if provider=='IRSA' else 'eks-pod-identity')
                    self.assertEqual(annotations,{'eks.amazonaws.com/role-arn':'arn:aws:iam::123456789012:role/artifacts'} if provider=='IRSA' else {'prokrust.ai/aws-identity-provider':'EKSPodIdentity','prokrust.ai/aws-role-arn':'arn:aws:iam::123456789012:role/artifacts'})
                    network=next(x for x in objects if x['kind']=='NetworkPolicy' and x['metadata']['name']=='prokrust-web-api-aws-auth');self.assertEqual(network['spec']['podSelector']['matchLabels'],{'app.kubernetes.io/name':'prokrust-web-api','prokrust.ai/aws-auth':'true'})
                    rules=network['spec']['egress'];self.assertEqual(rules[0]['ports'],[{'protocol':'TCP','port':443}]);self.assertTrue(rules[0]['to'][0]['ipBlock']['cidr'].endswith('/32' if family=='IPv4' else '/128'))
                    self.assertEqual(len(rules),2 if provider=='EKSPodIdentity' else 1)
                    if provider=='EKSPodIdentity':self.assertEqual(rules[1]['ports'],[{'protocol':'TCP','port':80}]);self.assertEqual({peer['ipBlock']['cidr'] for peer in rules[1]['to']},{'169.254.170.23/32','fd00:ec2::23/128'})
    def test_invalid_provider_role_broad_routes_and_metadata_are_rejected_even_without_schema(self):
        for skip in (False,True):
            self.render(provider='Unknown',skip=skip,valid=False);self.render(role='arn:aws:iam::123456789012:user/admin',skip=skip,valid=False)
            for cidr in ('0.0.0.0/0','::/0','169.254.169.254/32','fd00:ec2::254/128'):
                self.render(cidr=cidr,skip=skip,valid=False)

    def test_chart_local_public_networks_keep_global_hosts_tagged_pods_and_tcp443(self):
        for skip in (False,True):
            for family,network in [('IPv4','44.248.100.0/23'),('IPv6','2600:1f70:4000::/56')]:
                with self.subTest(skip=skip,family=family):
                    objects=self.render(family=family,networks=[network],skip=skip)
                    policy=next(x for x in objects if x['kind']=='NetworkPolicy' and x['metadata']['name']=='prokrust-web-api-aws-auth')
                    self.assertEqual(policy['spec']['podSelector']['matchLabels'],{'app.kubernetes.io/name':'prokrust-web-api','prokrust.ai/aws-auth':'true'})
                    rules=policy['spec']['egress'];self.assertEqual(len(rules),2)
                    self.assertIn(network,{r['to'][0]['ipBlock']['cidr'] for r in rules})
                    self.assertTrue(all(r['ports']==[{'protocol':'TCP','port':443}] for r in rules))
                    self.render(family=family,cidr=network,skip=skip,valid=False)

    def test_network_bounds_family_and_original_local_metadata_denials(self):
        cases=[('IPv4','44.248.100.0/22'),('IPv6','2600:1f70:4000::/55'),('IPv4','0.0.0.0/0'),('IPv6','::/0'),('IPv4','2600:1f70:4000::/56'),('IPv6','44.248.100.0/23'),('IPv4','127.0.0.1/32'),('IPv4','0.0.0.0/23'),('IPv4','169.254.169.254/32'),('IPv6','::1/128'),('IPv6','::/56'),('IPv6','FD00:EC2::254/128')]
        for skip in (False,True):
            for family,network in cases:
                with self.subTest(skip=skip,family=family,network=network):self.render(family=family,networks=[network],skip=skip,valid=False)

    def test_mapped_ipv6_is_rejected_from_both_lists_including_expanded_forms(self):
        mapped=['::ffff:c000:201/128','::FFFF:192.0.2.1/128','0:0:0:0:0:FFFF:c000:201/128','0000::0000:ffff:c000:201/128']
        for skip in (False,True):
            for cidr in mapped:
                with self.subTest(skip=skip,cidr=cidr):
                    self.render(family='IPv6',cidr=cidr,skip=skip,valid=False)
                    self.render(family='IPv6',networks=[cidr],skip=skip,valid=False)

    def test_union_deduplicates_and_caps_destinations_without_changing_private_hosts(self):
        hosts=['10.0.0.'+str(i)+'/32' for i in range(1,9)]
        objects=self.render(hosts=hosts,networks=[hosts[0]])
        rules=next(x for x in objects if x['kind']=='NetworkPolicy' and x['metadata']['name']=='prokrust-web-api-aws-auth')['spec']['egress']
        self.assertEqual(len(rules),8)
        self.render(hosts=['10.0.0.1/32'],networks=['10.0.2.0/23'])
        for skip in (False,True):
            self.render(hosts=hosts,networks=['10.0.0.9/32'],skip=skip,valid=False)

    def test_empty_local_default_and_auth_disabled_add_no_egress(self):
        self.assertEqual(self.render(),self.render(networks=[]))
        objects=self.render(networks=['44.248.100.0/23'],aws_enabled=False)
        self.assertFalse(any(x['kind']=='NetworkPolicy' and x['metadata']['name']=='prokrust-web-api-aws-auth' for x in objects))
        values=self.fixture.chart/'values.yaml';values.write_text(values.read_text().replace('awsAuth:\n  stsNetworkCIDRs: []\n',''))
        self.render()

    def test_zero_padded_metadata_and_loopback_aliases_are_rejected(self):
        aliases=['fd00:0ec2::254/128','FD00:0EC2::0254/128','0:0:0:0:0:0:0:1/128','0::0001/128','0:0::0:0001/128','0:0:0:0:0:0:0:0/56','0:0:0:0:0:0:0:0/128']
        for skip in (False,True):
            for cidr in aliases:
                with self.subTest(skip=skip,cidr=cidr):
                    self.render(family='IPv6',cidr=cidr,skip=skip,valid=False)
                    self.render(family='IPv6',networks=[cidr],skip=skip,valid=False)

    def test_link_local_multicast_reserved_are_rejected_but_private_hosts_remain(self):
        cases=[('IPv4',['224.0.0.1/32','239.255.255.255/32','240.0.0.1/32','255.255.255.255/32'],['224.0.0.0/23','239.255.254.0/23','240.0.0.0/23','255.255.254.0/23'],['10.0.0.1/32','172.16.0.1/32','192.168.0.1/32']),('IPv6',['fe80::1/128','FE9F::1/128','fea0::1/128','FeBF::1/128','ff02::1/128','FF0E::1/128'],['fe80::/56','febf::/56','ff00::/56','ffff::/56'],['fc00:abcd::1/128','fd00:abcd::1/128'])]
        for skip in (False,True):
            for family,hosts,networks,private_hosts in cases:
                for cidr in hosts:
                    with self.subTest(skip=skip,family=family,host=cidr):
                        self.render(family=family,cidr=cidr,skip=skip,valid=False)
                        self.render(family=family,hosts=[],networks=[cidr],skip=skip,valid=False)
                for cidr in networks:
                    with self.subTest(skip=skip,family=family,network=cidr):self.render(family=family,hosts=[],networks=[cidr],skip=skip,valid=False)
        for family, _, _, private_hosts in cases:
            for cidr in private_hosts:
                with self.subTest(family=family,private=cidr):self.render(family=family,cidr=cidr)
