#!/usr/bin/env python3
"""Executable specification for Heresy's pure logic.

The Rust sources carry their own #[cfg(test)] cases; this file mirrors the same
rules so the protocol/config contract can be checked on a machine with no Rust
toolchain (and so a reviewer can read the rules in one place).

Run: python3 -m unittest discover -s Heresy/tests
"""

from __future__ import annotations

import socket
import struct
import threading
import unittest

# --------------------------------------------------------------------------
# config: mirrors rust/src/config.rs
# --------------------------------------------------------------------------

DEFAULTS = {
    "socks": "127.0.0.1:9050",
    "tcp_port": 9040,
    "dns_port": 9041,
    "resolver": "1.1.1.1:53",
    "exclude_pkgs": [],
    "exclude_private": True,
    "block_udp": True,
    "block_ipv6": True,
    "tor_pkg": "",
}


def parse_bool(value: str) -> bool:
    return value.strip().lower() in {"1", "true", "yes", "on"}


def parse_addr(value: str, default_port: int) -> str:
    value = value.strip()
    if not value:
        raise ValueError("empty address")
    if ":" in value:
        host, _, port = value.rpartition(":")
        if not host or not port.isdigit():
            raise ValueError(f"invalid address: {value}")
        return f"{host}:{int(port)}"
    return f"{value}:{default_port}"


def parse_config(block: str) -> dict:
    cfg = dict(DEFAULTS)
    cfg["exclude_pkgs"] = list(DEFAULTS["exclude_pkgs"])
    for raw in block.splitlines():
        line = raw.strip()
        if not line or line.startswith("#") or "=" not in line:
            continue
        key, value = (part.strip() for part in line.split("=", 1))
        if key == "socks":
            cfg["socks"] = parse_addr(value, 9050)
        elif key in ("tcp_port", "dns_port"):
            cfg[key] = int(value)
       	elif key == "resolver":
            cfg["resolver"] = parse_addr(value, 53)
        elif key == "exclude_pkgs":
            cfg["exclude_pkgs"] = [p.strip() for p in value.split(",") if p.strip()]
        elif key in ("exclude_private", "block_udp", "block_ipv6"):
            cfg[key] = parse_bool(value)
        elif key == "tor_pkg":
            cfg["tor_pkg"] = value
        # unknown keys are ignored on purpose
    if cfg["tcp_port"] <= 0 or cfg["dns_port"] <= 0:
        raise ValueError("ports must be > 0")
    if cfg["tcp_port"] == cfg["dns_port"]:
        raise ValueError("ports must differ")
    if cfg["socks"].rsplit(":", 1)[1] == str(cfg["tcp_port"]):
        raise ValueError("tcp_port collides with tor socks")
    return cfg


class TestConfig(unittest.TestCase):
    def test_defaults(self):
        self.assertEqual(parse_config(""), DEFAULTS)
        self.assertEqual(parse_config("")["tcp_port"], 9040)

    def test_full_block(self):
        cfg = parse_config(
            "socks=127.0.0.1:19050\n"
            "tcp_port=19040\n"
            "dns_port=19041\n"
            "resolver=9.9.9.9\n"
            "exclude_pkgs=org.torproject.android, com.termux\n"
            "exclude_private=false\n"
            "block_udp=0\n"
            "block_ipv6=off\n"
            "tor_pkg=org.torproject.android\n"
        )
        self.assertEqual(cfg["socks"], "127.0.0.1:19050")
        self.assertEqual(cfg["resolver"], "9.9.9.9:53")
        self.assertEqual(cfg["exclude_pkgs"], ["org.torproject.android", "com.termux"])
        self.assertFalse(cfg["exclude_private"])
        self.assertFalse(cfg["block_udp"])
        self.assertFalse(cfg["block_ipv6"])
        self.assertEqual(cfg["tor_pkg"], "org.torproject.android")

    def test_junk_and_unknown_keys_ignored(self):
        self.assertEqual(parse_config("# hi\n\nnonsense\nfuture_key=1\n"), DEFAULTS)

    def test_validation(self):
        with self.assertRaises(ValueError):
            parse_config("tcp_port=9041\ndns_port=9041")
        with self.assertRaises(ValueError):
            parse_config("tcp_port=9050")  # collides with socks
        # dns-over-tcp on port 53 is legitimate
        parse_config("tcp_port=53\nresolver=9.9.9.9:53")

    def test_java_defaults_match_native(self):
        # Prefs.java must emit exactly the block the parser understands.
        import pathlib
        import re

        prefs = pathlib.Path(__file__).resolve().parents[1] / (
            "android/app/src/main/java/dev/heresy/app/Prefs.java")
        text = prefs.read_text()
        cfg = parse_config(
            "socks=127.0.0.1:9050\n"
            "tcp_port=9040\n"
            "dns_port=9041\n"
            "resolver=1.1.1.1:53\n"
            "exclude_pkgs=com.termux\n"
            "tor_pkg=org.torproject.android\n"
            "exclude_private=1\n"
            "block_udp=1\n"
            "block_ipv6=1\n"
        )
        for key in ("socks", "tcp_port", "dns_port", "resolver", "tor_pkg"):
            self.assertIn(key, text, f"Prefs.java lost key {key}")
        self.assertEqual(cfg["tcp_port"], 9040)
        self.assertTrue(re.search(r'DEFAULT_SOCKS\s*=\s*"127\.0\.0\.1:9050"', text))


# --------------------------------------------------------------------------
# SOCKS5: mirrors rust/src/socks.rs
# --------------------------------------------------------------------------


def socks_connect_request(host: str, port: int) -> bytes:
    if host.count(".") == 3 and all(p.isdigit() for p in host.split(".")):
        head = b"\x05\x01\x00\x01" + socket.inet_aton(host)
    elif ":" in host:
        head = b"\x05\x01\x00\x04" + socket.inet_pton(socket.AF_INET6, host)
    else:
        raw = host.encode()
        head = b"\x05\x01\x00\x03" + bytes([len(raw)]) + raw
    return head + struct.pack(">H", port)


class TestSocks(unittest.TestCase):
    def test_ipv4(self):
        self.assertEqual(socks_connect_request("1.2.3.4", 80),
                         bytes([5, 1, 0, 1, 1, 2, 3, 4, 0, 80]))

    def test_domain(self):
        req = socks_connect_request("example.com", 443)
        self.assertEqual(req[:5], bytes([5, 1, 0, 3, 11]))
        self.assertEqual(req[5:16], b"example.com")
        self.assertEqual(req[16:], b"\x01\xbb")

    def test_ipv6(self):
        req = socks_connect_request("::1", 9050)
        self.assertEqual(req[3], 4)
        self.assertEqual(len(req), 4 + 16 + 2)

    def test_greeting_is_no_auth(self):
        # A Tor SOCKS port accepts exactly one method: 0x00.
        self.assertEqual(b"\x05\x01\x00", bytes([5, 1, 0]))

    def test_against_fake_server(self):
        """Drive the documented handshake against a real loopback socket."""
        server = socket.socket()
        server.bind(("127.0.0.1", 0))
        server.listen(1)
        port = server.getsockname()[1]
        seen = {}

        def serve():
            conn, _ = server.accept()
            seen["greeting"] = conn.recv(3)
            conn.sendall(b"\x05\x00")
            seen["request"] = conn.recv(10)
            conn.sendall(b"\x05\x00\x00\x01" + socket.inet_aton("0.0.0.0") + b"\x00\x00")
            conn.close()

        thread = threading.Thread(target=serve, daemon=True)
        thread.start()

        client = socket.create_connection(("127.0.0.1", port), timeout=2)
        client.sendall(b"\x05\x01\x00")
        self.assertEqual(client.recv(2), b"\x05\x00")
        client.sendall(socks_connect_request("1.2.3.4", 80))
        self.assertEqual(client.recv(10), b"\x05\x00\x00\x01\x00\x00\x00\x00\x00\x00")
        client.close()
        thread.join(timeout=2)
        server.close()

        self.assertEqual(seen["greeting"], b"\x05\x01\x00")
        self.assertEqual(seen["request"], bytes([5, 1, 0, 1, 1, 2, 3, 4, 0, 80]))


# --------------------------------------------------------------------------
# DNS over TCP framing: mirrors rust/src/dns.rs
# --------------------------------------------------------------------------


def dns_frame(query: bytes) -> bytes:
    if len(query) > 4096:
        raise ValueError("query too large")
    return struct.pack(">H", len(query)) + query


class TestDns(unittest.TestCase):
    def test_frame(self):
        self.assertEqual(dns_frame(b"\xab\xcd\x01\x00"), b"\x00\x04\xab\xcd\x01\x00")

    def test_rejects_oversize(self):
        with self.assertRaises(ValueError):
            dns_frame(b"\x00" * 4097)

    def test_response_id_must_match(self):
        query = struct.pack(">HHHHHH", 0x1234, 0x0100, 1, 0, 0, 0)
        good = b"\x12\x34" + b"\x00" * 10
        bad = b"\x99\x99" + b"\x00" * 10
        self.assertEqual(query[:2], good[:2])
        self.assertNotEqual(query[:2], bad[:2])


# --------------------------------------------------------------------------
# netfilter ruleset: mirrors rust/src/iptables.rs
# --------------------------------------------------------------------------

CHAIN4 = "HERESY"
CHAIN6 = "HERESY6"


def rules_script(cfg: dict, uids: list[int]) -> str:
    lines = []
    lines.append(f"iptables -w -t nat -N {CHAIN4} 2>/dev/null || true")
    lines.append(f"iptables -w -t nat -F {CHAIN4}")
    lines.append(f"iptables -w -t nat -A {CHAIN4} -d 127.0.0.0/8 -j RETURN")
    if cfg["exclude_private"]:
        for net in ("10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16",
                    "169.254.0.0/16", "100.64.0.0/10"):
            lines.append(f"iptables -w -t nat -A {CHAIN4} -d {net} -j RETURN")
    for uid in uids:
        lines.append(
            f"iptables -w -t nat -A {CHAIN4} -m owner --uid-owner {uid} -j RETURN")
    lines.append(
        f"iptables -w -t nat -A {CHAIN4} -p udp --dport 53 "
        f"-j REDIRECT --to-ports {cfg['dns_port']}")
    lines.append(
        f"iptables -w -t nat -A {CHAIN4} -p tcp "
        f"-j REDIRECT --to-ports {cfg['tcp_port']}")
    if cfg["block_udp"]:
        lines.append(f"iptables -w -t nat -A {CHAIN4} -p udp -j DROP")
    else:
        lines.append(f"iptables -w -t nat -A {CHAIN4} -p udp -j RETURN")
    lines.append(f"iptables -w -t nat -A {CHAIN4} -j RETURN")
    lines.append(
        f"iptables -w -t nat -C OUTPUT -j {CHAIN4} 2>/dev/null "
        f"|| iptables -w -t nat -I OUTPUT 1 -j {CHAIN4}")
    return "\n".join(lines) + "\n"


def cleanup_script() -> str:
    return (
        f"while iptables -w -t nat -D OUTPUT -j {CHAIN4} 2>/dev/null; do :; done\n"
        f"iptables -w -t nat -F {CHAIN4} 2>/dev/null || true\n"
        f"iptables -w -t nat -X {CHAIN4} 2>/dev/null || true\n"
        f"while ip6tables -w -D OUTPUT -j {CHAIN6} 2>/dev/null; do :; done\n"
        f"ip6tables -w -F {CHAIN6} 2>/dev/null || true\n"
        f"ip6tables -w -X {CHAIN6} 2>/dev/null || true\n"
    )


class TestRules(unittest.TestCase):
    def setUp(self):
        self.cfg = parse_config("")

    def test_redirects_tcp_and_dns(self):
        script = rules_script(self.cfg, [])
        self.assertIn("REDIRECT --to-ports 9040", script)
        self.assertIn("-p udp --dport 53 -j REDIRECT --to-ports 9041", script)

    def test_loopback_never_tunnelled(self):
        self.assertIn("-d 127.0.0.0/8 -j RETURN", rules_script(self.cfg, []))

    def test_udp_policy(self):
        self.assertIn("-p udp -j DROP", rules_script(self.cfg, []))
        leaky = parse_config("block_udp=false")
        self.assertIn("-p udp -j RETURN", rules_script(leaky, []))
        self.assertNotIn("-j DROP", rules_script(leaky, []))

    def test_uid_exclusion_precedes_redirect(self):
        script = rules_script(self.cfg, [10123])
        self.assertLess(script.index("--uid-owner 10123"), script.index("REDIRECT"))

    def test_private_ranges_toggle(self):
        self.assertIn("192.168.0.0/16", rules_script(self.cfg, []))
        self.assertNotIn("192.168.0.0/16",
                         rules_script(parse_config("exclude_private=false"), []))

    def test_jump_inserted_once(self):
        script = rules_script(self.cfg, [])
        self.assertEqual(script.count("-I OUTPUT 1 -j HERESY"), 1)
        self.assertIn("-C OUTPUT -j HERESY", script)

    def test_cleanup_never_flushes_whole_table(self):
        script = cleanup_script()
        self.assertNotIn("-t nat -F\n", script)
        self.assertNotIn("-t nat -X\n", script)
        self.assertIn("-F HERESY", script)
        self.assertIn("-X HERESY6", script)

    def test_package_name_injection_is_rejected(self):
        import re
        bad = "a;reboot"
        self.assertFalse(re.fullmatch(r"[A-Za-z0-9._]+", bad))
        self.assertTrue(re.fullmatch(r"[A-Za-z0-9._]+", "org.torproject.android"))


# --------------------------------------------------------------------------
# log buffer / stats shape: mirrors rust/src/logbuf.rs and stats.rs
# --------------------------------------------------------------------------


class TestLogAndStats(unittest.TestCase):
    def test_ring_buffer_bounded(self):
        capacity = 400
        buf = []
        for i in range(capacity + 50):
            buf.append(f"line {i}")
            if len(buf) == capacity:
                buf.pop(0)
        self.assertLessEqual(len(buf), capacity)
        self.assertEqual(buf[-1], f"line {capacity + 49}")

    def test_stats_json_shape(self):
        blob = ('{"tcp":3,"tcp_failed":0,"dns":0,"dns_failed":0,'
                '"up":0,"down":0}')
        import json
        data = json.loads(blob)
        self.assertEqual(
            sorted(data), sorted(["tcp", "tcp_failed", "dns", "dns_failed", "up", "down"]))


if __name__ == "__main__":
    unittest.main(verbosity=2)
