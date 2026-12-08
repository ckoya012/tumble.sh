"""Tumble infrastructure: the ECR image repository, Cloudflare DNS and TLS, and the
Hetzner firewall that only lets Cloudflare reach the VM's web port."""

import json

import pulumi
import pulumi_aws as aws
import pulumi_cloudflare as cloudflare
import pulumi_hcloud as hcloud

config = pulumi.Config()
domain = config.get("domain") or "tumble.sh"
hetzner_ip = config.require("hetznerIp")
hetzner_server_name = config.get("hetznerServerName") or "tumble"
# Addresses allowed to SSH in. Defaults to anywhere; narrow it to your own IP if you like.
ssh_allowed_ips = config.get_object("sshAllowedIps") or ["0.0.0.0/0", "::/0"]

# ── AWS ECR: stores the app's Docker image ──

# One repository per image. Resource names match the repository names, so the original
# "tumble" repository keeps its Pulumi identity and isn't replaced.
KEEP_LAST_5 = json.dumps(
    {
        "rules": [
            {
                "rulePriority": 1,
                "description": "Keep last 5 images",
                "selection": {
                    "tagStatus": "any",
                    "countType": "imageCountMoreThan",
                    "countNumber": 5,
                },
                "action": {"type": "expire"},
            }
        ]
    }
)

repos = {}
for image in ["tumble", "tumble-ingestion"]:
    repos[image] = aws.ecr.Repository(
        image,
        name=image,
        image_tag_mutability="MUTABLE",  # lets CI re-push :latest
        force_delete=True,  # allows `pulumi destroy` even if images exist
    )
    aws.ecr.LifecyclePolicy(
        f"{image}-lifecycle",
        repository=repos[image].name,
        policy=KEEP_LAST_5,
    )

# ── Cloudflare DNS: points the domain at the Hetzner VM ──

# Look up the existing Cloudflare zone (the domain) to get its ID.
zone = cloudflare.get_zone_output(filter={"name": domain, "match": "all"})

# tumble.sh → Hetzner IP. Proxied: Cloudflare serves HTTPS and hides the VM's IP.
cloudflare.DnsRecord(
    "root",
    zone_id=zone.zone_id,
    name=domain,
    type="A",
    content=hetzner_ip,
    proxied=True,
    ttl=1,  # 1 = automatic; required when proxied
)

# www.tumble.sh → tumble.sh
cloudflare.DnsRecord(
    "www",
    zone_id=zone.zone_id,
    name=f"www.{domain}",
    type="CNAME",
    content=domain,
    proxied=True,
    ttl=1,
)

# TLS ends at Cloudflare: browsers get HTTPS, and Cloudflare reaches the VM over
# plain HTTP on port 80. "full" or "strict" would make Cloudflare connect to the
# VM on 443, which has no listener, and the site would return error 521.
cloudflare.ZoneSetting(
    "ssl-mode",
    zone_id=zone.zone_id,
    setting_id="ssl",
    value="flexible",
)

# Redirect http:// to https://. Browsers only provide crypto.randomUUID, which the
# frontend needs to send a prompt, on HTTPS pages.
cloudflare.ZoneSetting(
    "always-use-https",
    zone_id=zone.zone_id,
    setting_id="always_use_https",
    value="on",
)

# ── Hetzner firewall: only Cloudflare may reach the web port ──

# Look up the existing VM by name, and Cloudflare's published proxy IP ranges.
server = hcloud.get_server_output(name=hetzner_server_name)
cloudflare_ips = cloudflare.get_ip_ranges_output()

# Once attached, Hetzner drops every inbound connection that no rule allows.
# Outbound traffic (ECR pulls, OpenRouter calls) stays open because there are no
# outbound rules.
hcloud.Firewall(
    "tumble-firewall",
    name="tumble",
    rules=[
        hcloud.FirewallRuleArgs(
            description="SSH",
            direction="in",
            protocol="tcp",
            port="22",
            source_ips=ssh_allowed_ips,
        ),
        hcloud.FirewallRuleArgs(
            description="HTTP from Cloudflare only",
            direction="in",
            protocol="tcp",
            port="80",
            source_ips=pulumi.Output.all(
                cloudflare_ips.ipv4_cidrs, cloudflare_ips.ipv6_cidrs
            ).apply(lambda ranges: ranges[0] + ranges[1]),
        ),
        hcloud.FirewallRuleArgs(
            description="Ping",
            direction="in",
            protocol="icmp",
            source_ips=["0.0.0.0/0", "::/0"],
        ),
    ],
    apply_tos=[hcloud.FirewallApplyToArgs(server=server.id)],
)

pulumi.export("ecr_repository_url", repos["tumble"].repository_url)
pulumi.export("ecr_ingestion_repository_url", repos["tumble-ingestion"].repository_url)
pulumi.export("site_url", f"https://{domain}")
