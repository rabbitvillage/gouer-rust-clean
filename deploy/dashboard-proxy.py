#!/usr/bin/env python3
"""網頁後台的 HTTPS 入口（10-20，1.1 補五十三）：在主機上用 Caddy 接 80／443 埠，
自動向 Let's Encrypt 申請並續期憑證，轉給機器人在本機的 DASHBOARD_BIND。

    python3 dashboard-proxy.py check  --root /opt/gouer --domain dashboard.example.com --upstream 127.0.0.1:18789
    python3 dashboard-proxy.py start  --root /opt/gouer --domain dashboard.example.com --upstream 127.0.0.1:18789 [--dry-run]
    python3 dashboard-proxy.py status --root /opt/gouer
    python3 dashboard-proxy.py stop   --root /opt/gouer

只動這一個容器（gouer-rust-proxy）；機器人、資料庫與主機上其他容器都不碰。
憑證留在 <root>/proxy/data，重開或重建容器不用重新申請。
"""
import argparse
import ipaddress
import json
import os
from pathlib import Path
import re
import socket
import ssl
import subprocess
import sys
import time
import http.client

NAME = "gouer-rust-proxy"
# Caddy 2.11.7 (alpine), pinned by digest (10-20).
IMAGE = "caddy:2.11.7-alpine@sha256:d8542f48d34a9cf4e4c11a478865229840e87e4c96ea3f439101f31a5d35f75f"
DOMAIN = re.compile(r"(?=.{4,253}$)([a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z]{2,63}")
UPSTREAM = re.compile(r"127\.0\.0\.1:([1-9][0-9]{0,4})")
# The largest request passed on: the page's file uploads (20 MB) and a margin.
BODY_MAX = "25MB"


class Refused(Exception):
    pass


def require(condition, message):
    if not condition:
        raise Refused(message)


def say(text):
    print(text, flush=True)


def domain_of(value):
    value = (value or "").strip().lower()
    require(DOMAIN.fullmatch(value), "網域格式不對，例如 dashboard.example.com。")
    return value


def upstream_of(value):
    match = UPSTREAM.fullmatch((value or "").strip())
    require(match and int(match.group(1)) <= 65535, "轉送位址只能是 127.0.0.1:埠，例如 127.0.0.1:18789。")
    require(match.group(1) != "18787", "18787 是健康檢查的埠，不能當網頁後台。")
    return match.group(0)


def caddyfile(domain, upstream):
    """The proxy's whole configuration: no admin endpoint, HTTP to HTTPS,
    the certificate by Caddy itself, and the page passed on as it is."""
    return f"""# 網頁後台的 HTTPS 入口（deploy/dashboard-proxy.py 產生，不要手改）
{{
\tadmin off
\tpersist_config off
}}

{domain} {{
\tencode zstd gzip
\trequest_body {{
\t\tmax_size {BODY_MAX}
\t}}
\theader {{
\t\tStrict-Transport-Security "max-age=86400"
\t\t-Server
\t}}
\treverse_proxy {upstream}
}}
"""


def run(args, check=True, timeout=300):
    result = subprocess.run(args, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, timeout=timeout)
    if check and result.returncode:
        raise Refused(f"指令失敗：{' '.join(args[:3])}…（{result.stderr.strip()[-300:]}）")
    return result


def container():
    """The proxy container's state, or None."""
    result = run(["docker", "inspect", "--format", "{{json .State}}", NAME], check=False)
    if result.returncode:
        return None
    return json.loads(result.stdout)


def listening(port):
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as probe:
        probe.settimeout(2)
        return probe.connect_ex(("127.0.0.1", port)) == 0


def resolved(domain):
    try:
        return sorted({info[4][0] for info in socket.getaddrinfo(domain, 443, socket.AF_INET)})
    except socket.gaierror:
        return []


def public_addresses():
    result = run(["hostname", "-I"], check=False)
    found = []
    for word in result.stdout.split():
        try:
            address = ipaddress.ip_address(word)
        except ValueError:
            continue
        if address.version == 4 and address.is_global:
            found.append(word)
    return found


def docker_command(root, domain, upstream):
    proxy = root / "proxy"
    return [
        "docker", "run", "-d", "--name", NAME, "--restart", "unless-stopped",
        "--network", "host", "--read-only", "--tmpfs", "/tmp",
        "--cap-drop", "ALL", "--cap-add", "NET_BIND_SERVICE",
        "--security-opt", "no-new-privileges:true",
        "--log-driver", "json-file", "--log-opt", "max-size=10m", "--log-opt", "max-file=3",
        "-v", f"{proxy / 'Caddyfile'}:/etc/caddy/Caddyfile:ro",
        "-v", f"{proxy / 'data'}:/data",
        "-v", f"{proxy / 'config'}:/config",
        IMAGE, "caddy", "run", "--config", "/etc/caddy/Caddyfile", "--adapter", "caddyfile",
    ]


def validate_command(caddyfile_path):
    """Check the written configuration in a throwaway container. The image's
    caddy binary carries the capability to bind ports below 1024 in its file
    attributes, so a container whose bounding set lacks NET_BIND_SERVICE
    cannot even start it ("operation not permitted", 10-20 on the host)."""
    return [
        "docker", "run", "--rm", "--network", "none", "--read-only",
        "--cap-drop", "ALL", "--cap-add", "NET_BIND_SERVICE",
        "--security-opt", "no-new-privileges:true",
        "--tmpfs", "/data", "--tmpfs", "/config", "--tmpfs", "/tmp",
        "-v", f"{caddyfile_path}:/etc/caddy/Caddyfile:ro", IMAGE,
        "caddy", "validate", "--config", "/etc/caddy/Caddyfile", "--adapter", "caddyfile",
    ]


def answer(domain, path="/api/me"):
    """The page's answer through the proxy (HTTPS on this host, by name)."""
    context = ssl.create_default_context()
    connection = http.client.HTTPSConnection("127.0.0.1", 443, timeout=10, context=context)
    # The certificate is checked against the domain, as a browser would.
    connection.sock = context.wrap_socket(socket.create_connection(("127.0.0.1", 443), timeout=10),
                                          server_hostname=domain)
    connection.request("GET", path, headers={"Host": domain})
    response = connection.getresponse()
    body = response.read(4096)
    return response.status, body


def check(args):
    root = Path(args.root)
    domain = domain_of(args.domain)
    upstream = upstream_of(args.upstream)
    port = int(upstream.split(":")[1])
    state = container()
    say(f"網域：{domain} → {', '.join(resolved(domain)) or '查不到'}；這台主機的公網位址：{', '.join(public_addresses()) or '查不到'}")
    say(f"入口容器：{'執行中' if state and state.get('Running') else '沒有' if not state else state.get('Status')}")
    if not state:
        for busy in (80, 443):
            say(f"埠 {busy}：{'已被占用（Caddy 啟動不了，先查是誰在用）' if listening(busy) else '空著'}")
    say(f"機器人的網頁後台（{upstream}）：{'有在聽' if listening(port) else '沒有在聽（app.env 要設 DASHBOARD_BIND／DASHBOARD_URL 並重啟或升級）'}")
    say(f"設定檔：{'有' if (root / 'proxy' / 'Caddyfile').is_file() else '還沒產生'}")
    return 0


def start(args):
    root = Path(args.root)
    domain = domain_of(args.domain)
    upstream = upstream_of(args.upstream)
    require(root.is_dir(), f"{root} 不存在。")
    state = container()
    require(state is None, f"入口容器 {NAME} 已經存在；要換設定先跑 stop。")
    for busy in (80, 443):
        require(not listening(busy), f"埠 {busy} 已被占用，Caddy 啟動不了；先查是誰在用。")
    addresses = resolved(domain)
    mine = public_addresses()
    require(addresses, f"{domain} 查不到位址：網域的 A 紀錄還沒生效。")
    if mine and not set(addresses) & set(mine):
        raise Refused(f"{domain} 指到 {', '.join(addresses)}，不是這台主機（{', '.join(mine)}）；憑證會申請失敗。")
    command = docker_command(root, domain, upstream)
    if args.dry_run:
        say("預演（不會真的執行）：")
        say(f"  寫入 {root / 'proxy' / 'Caddyfile'}：")
        for line in caddyfile(domain, upstream).splitlines():
            say("    " + line)
        say("  " + " ".join(command))
        return 0
    proxy = root / "proxy"
    for folder in (proxy, proxy / "data", proxy / "config"):
        folder.mkdir(mode=0o700, exist_ok=True)
        os.chmod(folder, 0o700)
    target = proxy / "Caddyfile"
    temporary = proxy / ".Caddyfile.next"
    temporary.write_text(caddyfile(domain, upstream))
    os.chmod(temporary, 0o644)
    os.replace(temporary, target)
    run(validate_command(target), timeout=600)
    run(command)
    say(f"入口容器已啟動，正在向 Let's Encrypt 申請 {domain} 的憑證（通常一分鐘內）…")
    for _ in range(45):
        time.sleep(4)
        try:
            status, _ = answer(domain)
        except (OSError, ssl.SSLError, http.client.HTTPException):
            continue
        say(f"HTTPS 已通：https://{domain}/ 回應 {status}" + ("（機器人的網頁後台還沒開，502 是正常的）" if status == 502 else "。"))
        return 0
    say("等了三分鐘還沒拿到憑證；用 status 看日誌（常見原因：80／443 埠被雲端防火牆擋住、網域沒指到這台）。")
    return 1


def status(args):
    state = container()
    if not state:
        say("入口容器不存在。")
        return 1
    say(f"入口容器：{state.get('Status')}，重啟 {run(['docker', 'inspect', '--format', '{{.RestartCount}}', NAME]).stdout.strip()} 次")
    logs = run(["docker", "logs", "--tail", "400", NAME], check=False)
    for line in (logs.stdout + logs.stderr).splitlines():
        if any(word in line for word in ("certificate obtained", "obtain", "error", "renew")):
            say("  " + line[:300])
    return 0


def stop(args):
    if not container():
        say("入口容器不存在，不用停。")
        return 0
    run(["docker", "rm", "-f", NAME])
    say(f"入口容器已停止並移除（憑證仍在 {Path(args.root) / 'proxy' / 'data'}）。")
    return 0


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(dest="command", required=True)
    for name in ("check", "start"):
        sub = commands.add_parser(name)
        sub.add_argument("--root", required=True)
        sub.add_argument("--domain", required=True)
        sub.add_argument("--upstream", required=True)
        if name == "start":
            sub.add_argument("--dry-run", action="store_true")
    for name in ("status", "stop"):
        sub = commands.add_parser(name)
        sub.add_argument("--root", required=True)
    args = parser.parse_args()
    try:
        return {"check": check, "start": start, "status": status, "stop": stop}[args.command](args)
    except Refused as refusal:
        say(str(refusal))
        return 1


if __name__ == "__main__":
    sys.exit(main())
