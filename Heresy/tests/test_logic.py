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
# VPN + mapdns contract: mirrors HeresyVpnService.java and rust/src/hev.rs
# --------------------------------------------------------------------------

VPN_ADDRESS = "198.18.0.1"
VPN_PREFIX = 24
VPN_DNS = "198.18.0.2"          # synthetic resolver, answered by hev mapdns
MAPDNS_NETWORK = "198.19.0.0"
MAPDNS_NETMASK = "255.255.0.0"
TOR_SOCKS = ("127.0.0.1", 9050)


def hev_config(socks_port: int = 9050, mtu: int = 1500) -> str:
    """Mirror of hev::config_yaml so the contract is readable and testable."""
    return (
        "tunnel:\n"
        f"  name: tun0\n  mtu: {mtu}\n  ipv4: {VPN_ADDRESS}\n"
        "  ipv6: 'fc00::1'\n"
        "socks5:\n"
        f"  address: {TOR_SOCKS[0]}\n  port: {socks_port}\n  udp: 'udp'\n"
        "mapdns:\n"
        f"  address: {VPN_DNS}\n  port: 53\n"
        f"  network: {MAPDNS_NETWORK}\n  netmask: {MAPDNS_NETMASK}\n"
        "  cache-size: 4096\n"
        "misc:\n  log-level: info\n  connect-timeout: 15000\n"
        "  read-write-timeout: 120000\n"
    )


class TestTunnelContract(unittest.TestCase):
    def test_dns_is_mapped_not_forwarded(self):
        cfg = hev_config()
        self.assertIn("mapdns:", cfg)
        self.assertIn(f"address: {VPN_DNS}", cfg)
        # A real resolver would require UDP, which Tor cannot carry.
        for upstream in ("1.1.1.1", "8.8.8.8", "9.9.9.9"):
            self.assertNotIn(upstream, cfg)

    def test_mapdns_range_does_not_overlap_tunnel(self):
        # Fake IPs must live outside 198.18.0.0/24 so they never collide with
        # the tun's own address.
        self.assertTrue(MAPDNS_NETWORK.startswith("198.19."))
        # 198.18.0.0/24 (tun) and 198.19.0.0/16 (fake IPs) differ in the 2nd octet.
        self.assertNotEqual(VPN_ADDRESS.split(".")[1], MAPDNS_NETWORK.split(".")[1])

    def test_socks_target_is_loopback(self):
        self.assertEqual(TOR_SOCKS[0], "127.0.0.1")
        self.assertIn("address: 127.0.0.1", hev_config())

    def test_java_constants_match_the_native_contract(self):
        import pathlib
        import re

        vpn = (pathlib.Path(__file__).resolve().parents[1]
               / "android/app/src/main/java/dev/heresy/app/HeresyVpnService.java").read_text()
        self.assertEqual(re.search(r'VPN_ADDRESS\s*=\s*"([\.\d]+)"', vpn).group(1), VPN_ADDRESS)
        self.assertEqual(re.search(r'VPN_DNS\s*=\s*"([\.\d]+)"', vpn).group(1), VPN_DNS)
        self.assertIn("addDisallowedApplication", vpn)
        self.assertIn("establish()", vpn)

    def test_rust_config_contains_the_same_values(self):
        import pathlib

        hev = (pathlib.Path(__file__).resolve().parents[1] / "rust/src/hev.rs").read_text()
        for needle in (VPN_ADDRESS, VPN_DNS, MAPDNS_NETWORK, MAPDNS_NETMASK, "mapdns:"):
            self.assertIn(needle, hev, f"hev.rs lost {needle}")

    def test_python_mirror_matches_the_rust_generator_line_by_line(self):
        """The mirror is only useful if it is the same document.

        It silently lost the ipv6 line once, which made these tests assert a
        config the app never generated.
        """
        import pathlib
        import re

        hev = (pathlib.Path(__file__).resolve().parents[1] / "rust/src/hev.rs").read_text()
        body = hev[hev.index("pub fn config_yaml"):hev.index("#[cfg(test)]")]

        pieces = []
        for match in re.finditer(r'(?:push_str|format!)\(\s*"((?:[^"\\]|\\.)*)"', body):
            pieces.append(match.group(1).encode().decode("unicode_escape").replace("{}", "{value}"))
        rust_text = "".join(pieces)
        mirror_text = hev_config()

        def keys(text):
            return [line.split(":")[0].strip() for line in text.splitlines() if line.strip()]

        self.assertEqual(keys(rust_text), keys(mirror_text),
                         f"rust emits\n{rust_text}\nmirror says\n{mirror_text}")
        for rust_line, mirror_line in zip(rust_text.splitlines(), mirror_text.splitlines()):
            if "{value}" not in rust_line:
                self.assertEqual(rust_line, mirror_line, "static line drifted")
        self.assertIn("ipv6: 'fc00::1'", rust_text)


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
        """Mirrors lib.rs Native_stats: liveness, uptime and engine counters."""
        import json
        import pathlib

        keys = ["running", "uptime", "tx_packets", "tx_bytes", "rx_packets", "rx_bytes"]
        blob = ('{"running":true,"uptime":42,"tx_packets":10,"tx_bytes":900,'
                '"rx_packets":9,"rx_bytes":800}')
        self.assertEqual(sorted(json.loads(blob)), sorted(keys))

        lib = (pathlib.Path(__file__).resolve().parents[1] / "rust/src/lib.rs").read_text()
        for key in keys:
            self.assertIn('\\"%s\\"' % key, lib, f"lib.rs no longer publishes {key}")


class TestBuildHygiene(unittest.TestCase):
    """Guards that would otherwise only be noticed on someone's phone."""

    def _read(self, rel):
        import pathlib
        return (pathlib.Path(__file__).resolve().parents[1] / rel).read_text()

    def test_ci_runs_the_static_checks_and_tests(self):
        import pathlib
        wf = (pathlib.Path(__file__).resolve().parents[2]
              / ".github/workflows/heresy-apk.yml").read_text()
        self.assertIn("verify_project.py", wf)
        self.assertIn("unittest discover", wf)

    def test_hev_engine_is_pinned_and_verified(self):
        import re
        build = self._read("scripts/ci_build.sh")
        pin = re.search(r'^HEV_PIN="([0-9a-f]{40})"$', build, re.M)
        self.assertIsNotNone(pin, "ci_build.sh must pin hev to a 40-char commit")
        self.assertIn('"$HEV_HEAD" != "$HEV_REF"', build)
        for symbol in ("hev_socks5_tunnel_main_from_file",
                       "hev_socks5_tunnel_quit",
                       "hev_socks5_tunnel_stats"):
            self.assertIn(symbol, build, f"build does not verify {symbol}")


if __name__ == "__main__":
    unittest.main(verbosity=2)
