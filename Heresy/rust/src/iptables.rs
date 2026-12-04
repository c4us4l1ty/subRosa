//! Root side: derive UIDs, generate and apply the redirect ruleset.
//!
//! Rules live in dedicated chains (`HERESY` for nat/IPv4, `HERESY6` for
//! filter/IPv6) so teardown never flushes tables that belong to the system or
//! to other root apps.

use std::process::Command;

use crate::config::Config;
use crate::logbuf;

pub const CHAIN4: &str = "HERESY";
pub const CHAIN6: &str = "HERESY6";

/// Run a command through `su`. Returns (success, combined output).
pub fn su(command: &str) -> (bool, String) {
    match Command::new("su").arg("-c").arg(command).output() {
        Ok(out) => {
            let mut text = String::from_utf8_lossy(&out.stdout).to_string();
            text.push_str(&String::from_utf8_lossy(&out.stderr));
            (out.status.success(), text)
        }
        Err(err) => (false, err.to_string()),
    }
}

pub fn have_root() -> bool {
    let (ok, out) = su("id -u");
    ok && out.trim() == "0"
}

/// Resolve the owning UID of a package, used to keep Tor itself out of the
/// redirect loop.
pub fn resolve_uid(pkg: &str) -> Option<u32> {
    if pkg.is_empty() || pkg.contains(|c: char| !(c.is_ascii_alphanumeric() || c == '.' || c == '_')) {
        return None;
    }
    let (_, out) = su(&format!("pm list packages -U {}", pkg));
    for line in out.lines() {
        if !line.contains(&format!("package:{}", pkg)) {
            continue;
        }
        if let Some(idx) = line.find("uid:") {
            let digits: String = line[idx + 4..]
                .chars()
                .take_while(|c| c.is_ascii_digit())
                .collect();
            if let Ok(uid) = digits.parse::<u32>() {
                return Some(uid);
            }
        }
    }
    None
}

fn return_uids(script: &mut String, uids: &[u32]) {
    for uid in uids {
        script.push_str(&format!(
            "iptables -w -t nat -A {chain} -m owner --uid-owner {uid} -j RETURN 2>/dev/null || true\n",
            chain = CHAIN4,
            uid = uid
        ));
    }
}

/// The IPv4 nat ruleset. Pure function so it can be asserted in tests.
pub fn rules_script(cfg: &Config, uids: &[u32]) -> String {
    let mut s = String::new();
    let c = CHAIN4;

    // Idempotent create: chain may already exist from a crashed run.
    s.push_str(&format!("iptables -w -t nat -N {c} 2>/dev/null || true\n", c = c));
    s.push_str(&format!("iptables -w -t nat -F {c}\n", c = c));

    // Loopback is never tunnelled; Tor's SOCKS socket lives there.
    s.push_str(&format!(
        "iptables -w -t nat -A {c} -d 127.0.0.0/8 -j RETURN\n",
        c = c
    ));

    if cfg.exclude_private {
        for net in [
            "10.0.0.0/8",
            "172.16.0.0/12",
            "192.168.0.0/16",
            "169.254.0.0/16",
            "100.64.0.0/10",
        ] {
            s.push_str(&format!(
                "iptables -w -t nat -A {c} -d {net} -j RETURN\n",
                c = c,
                net = net
            ));
        }
    }

    return_uids(&mut s, uids);

    // DNS (UDP) goes to the DNS bridge, everything else TCP goes to the TCP bridge.
    s.push_str(&format!(
        "iptables -w -t nat -A {c} -p udp --dport 53 -j REDIRECT --to-ports {port}\n",
        c = c,
        port = cfg.dns_port
    ));
    s.push_str(&format!(
        "iptables -w -t nat -A {c} -p tcp -j REDIRECT --to-ports {port}\n",
        c = c,
        port = cfg.tcp_port
    ));

    if cfg.block_udp {
        // Tor cannot carry UDP; dropping is honest, forwarding would leak.
        s.push_str(&format!("iptables -w -t nat -A {c} -p udp -j DROP\n", c = c));
    } else {
        s.push_str(&format!("iptables -w -t nat -A {c} -p udp -j RETURN\n", c = c));
    }
    s.push_str(&format!("iptables -w -t nat -A {c} -j RETURN\n", c = c));

    // Ensure exactly one jump from OUTPUT into our chain.
    s.push_str(&format!(
        "iptables -w -t nat -C OUTPUT -j {c} 2>/dev/null || iptables -w -t nat -I OUTPUT 1 -j {c}\n",
        c = c
    ));
    s
}

/// The IPv6 filter ruleset: loopback and excluded UIDs pass, the rest is
/// rejected so that v6-capable apps cannot slip around the tunnel.
pub fn rules_script_v6(uids: &[u32]) -> String {
    let mut s = String::new();
    let c = CHAIN6;
    s.push_str(&format!("ip6tables -w -N {c} 2>/dev/null || true\n", c = c));
    s.push_str(&format!("ip6tables -w -F {c}\n", c = c));
    s.push_str(&format!(
        "ip6tables -w -A {c} -d ::1/128 -j RETURN\n",
        c = c
    ));
    for uid in uids {
        s.push_str(&format!(
            "ip6tables -w -A {c} -m owner --uid-owner {uid} -j RETURN 2>/dev/null || true\n",
            c = c,
            uid = uid
        ));
    }
    s.push_str(&format!("ip6tables -w -A {c} -j REJECT\n", c = c));
    s.push_str(&format!(
        "ip6tables -w -C OUTPUT -j {c} 2>/dev/null || ip6tables -w -I OUTPUT 1 -j {c}\n",
        c = c
    ));
    s
}

/// Remove every trace of Heresy from netfilter. Safe to run at any time.
pub fn cleanup_script() -> String {
    let mut s = String::new();
    s.push_str(&format!(
        "iptables -w -t nat -D OUTPUT -j {c} 2>/dev/null || true\n",
        c = CHAIN4
    ));
    s.push_str(&format!(
        "while iptables -w -t nat -D OUTPUT -j {c} 2>/dev/null; do :; done\n",
        c = CHAIN4
    ));
    s.push_str(&format!(
        "iptables -w -t nat -F {c} 2>/dev/null || true\n",
        c = CHAIN4
    ));
    s.push_str(&format!(
        "iptables -w -t nat -X {c} 2>/dev/null || true\n",
        c = CHAIN4
    ));
    s.push_str(&format!(
        "while ip6tables -w -D OUTPUT -j {c} 2>/dev/null; do :; done\n",
        c = CHAIN6
    ));
    s.push_str(&format!(
        "ip6tables -w -F {c} 2>/dev/null || true\n",
        c = CHAIN6
    ));
    s.push_str(&format!(
        "ip6tables -w -X {c} 2>/dev/null || true\n",
        c = CHAIN6
    ));
    s
}

pub fn cleanup() {
    // Without root there is nothing of ours in netfilter; skip the su prompt.
    if !have_root() {
        return;
    }
    let (_, out) = su(&cleanup_script());
    if !out.trim().is_empty() {
        logbuf::log(format!("iptables cleanup: {}", out.trim()));
    }
}

/// Apply the ruleset, rolling back on failure.
pub fn apply(cfg: &Config, uids: &[u32]) -> Result<(), String> {
    if !have_root() {
        return Err("root unavailable: su refused or not installed".to_string());
    }

    // Start from a clean slate; stale rules from a killed process would
    // otherwise stack up or point at dead ports.
    let (_, cleaned) = su(&cleanup_script());
    let cleaned = cleaned.trim().to_string();
    if !cleaned.is_empty() {
        logbuf::log(format!("pre-clean: {}", cleaned));
    }

    // Fail early and loudly if this device has no iptables at all.
    let (ok, out) = su("command -v iptables");
    if !ok {
        return Err(format!("iptables not found: {}", out.trim()));
    }

    let mut script = String::from("set +e\n");
    script.push_str(&rules_script(cfg, uids));
    if cfg.block_ipv6 {
        script.push_str(&rules_script_v6(uids));
    }
    // Verify the pieces that matter instead of trusting exit codes inside the
    // individual commands.
    script.push_str(&format!(
        "iptables -w -t nat -C OUTPUT -j {c} || echo 'HERESY_JUMP_MISSING'\n",
        c = CHAIN4
    ));

    let (_, out) = su(&script);
    if out.contains("HERESY_JUMP_MISSING") {
        cleanup();
        return Err(format!("could not install redirect rules: {}", out.trim()));
    }

    let errors: Vec<&str> = out
        .lines()
        .filter(|l| l.contains("No chain") || l.contains("Permission denied") || l.contains("not found"))
        .collect();
    if !errors.is_empty() {
        logbuf::log(format!("rule warnings: {}", errors.join(" | ")));
    }

    logbuf::log(format!(
        "rules applied (tcp:{}, dns:{}, udp:{}, ipv6-block:{}, excluded uids: {:?})",
        cfg.tcp_port,
        cfg.dns_port,
        if cfg.block_udp { "drop" } else { "pass" },
        cfg.block_ipv6,
        uids
    ));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> Config {
        Config::parse("tcp_port=9040\ndns_port=9041\nblock_udp=true\nexclude_private=true").unwrap()
    }

    #[test]
    fn rules_redirect_both_protocols() {
        let script = rules_script(&cfg(), &[]);
        assert!(script.contains("REDIRECT --to-ports 9040"));
        assert!(script.contains("p udp --dport 53 -j REDIRECT --to-ports 9041"));
        assert!(script.contains(&format!("-A {} -p udp -j DROP", CHAIN4)));
        assert!(script.contains("127.0.0.0/8"));
    }

    #[test]
    fn udp_policy_can_pass() {
        let cfg = Config::parse("block_udp=false").unwrap();
        let script = rules_script(&cfg, &[]);
        assert!(script.contains(&format!("-A {} -p udp -j RETURN", CHAIN4)));
        assert!(!script.contains("-j DROP"));
    }

    #[test]
    fn private_ranges_optional() {
        let no_private = Config::parse("exclude_private=false").unwrap();
        assert!(!rules_script(&no_private, &[]).contains("192.168.0.0/16"));
        assert!(rules_script(&cfg(), &[]).contains("192.168.0.0/16"));
    }

    #[test]
    fn uid_exclusions_emitted() {
        let script = rules_script(&cfg(), &[10123, 10200]);
        assert!(script.contains("--uid-owner 10123 -j RETURN"));
        assert!(script.contains("--uid-owner 10200 -j RETURN"));
    }

    #[test]
    fn cleanup_is_idempotent_and_scoped() {
        let script = cleanup_script();
        assert!(script.contains("-F HERESY"));
        assert!(script.contains("-X HERESY"));
        assert!(script.contains("while"));
        // Never flush a whole table.
        assert!(!script.contains("-t nat -F\n"));
        assert!(!script.contains("-t nat -X\n"));
    }

    #[test]
    fn oversize_or_injected_package_names_are_rejected() {
        assert!(resolve_uid("").is_none());
        assert!(resolve_uid("a;reboot").is_none());
        assert!(resolve_uid("a b").is_none());
    }
}
