package dev.heresy.app;

import android.content.Context;
import android.content.SharedPreferences;

/** Persisted settings, plus the exact key=value block the native core parses. */
public final class Prefs {

    private static final String FILE = "heresy";

    public static final String KEY_SOCKS = "socks";
    public static final String KEY_TCP_PORT = "tcp_port";
    public static final String KEY_DNS_PORT = "dns_port";
    public static final String KEY_RESOLVER = "resolver";
    public static final String KEY_EXCLUDE_PKGS = "exclude_pkgs";
    public static final String KEY_EXCLUDE_PRIVATE = "exclude_private";
    public static final String KEY_BLOCK_UDP = "block_udp";
    public static final String KEY_BLOCK_IPV6 = "block_ipv6";
    public static final String KEY_TOR_PKG = "tor_pkg";

    public static final String DEFAULT_SOCKS = "127.0.0.1:9050";
    public static final String DEFAULT_TCP_PORT = "9040";
    public static final String DEFAULT_DNS_PORT = "9041";
    public static final String DEFAULT_RESOLVER = "1.1.1.1:53";
    public static final String DEFAULT_EXCLUDE_PKGS = "com.termux";
    public static final String DEFAULT_TOR_PKG = "org.torproject.android";

    private Prefs() {
    }

    public static SharedPreferences get(Context context) {
        return context.getSharedPreferences(FILE, Context.MODE_PRIVATE);
    }

    public static String socks(Context context) {
        return get(context).getString(KEY_SOCKS, DEFAULT_SOCKS);
    }

    public static String tcpPort(Context context) {
        return get(context).getString(KEY_TCP_PORT, DEFAULT_TCP_PORT);
    }

    public static String dnsPort(Context context) {
        return get(context).getString(KEY_DNS_PORT, DEFAULT_DNS_PORT);
    }

    public static String resolver(Context context) {
        return get(context).getString(KEY_RESOLVER, DEFAULT_RESOLVER);
    }

    public static String excludePackages(Context context) {
        return get(context).getString(KEY_EXCLUDE_PKGS, DEFAULT_EXCLUDE_PKGS);
    }

    public static String torPackage(Context context) {
        return get(context).getString(KEY_TOR_PKG, DEFAULT_TOR_PKG);
    }

    public static boolean excludePrivate(Context context) {
        return get(context).getBoolean(KEY_EXCLUDE_PRIVATE, true);
    }

    public static boolean blockUdp(Context context) {
        return get(context).getBoolean(KEY_BLOCK_UDP, true);
    }

    public static boolean blockIpv6(Context context) {
        return get(context).getBoolean(KEY_BLOCK_IPV6, true);
    }

    /** Config block handed to {@link Native#start(String)}. */
    public static String buildConfig(Context context) {
        return "socks=" + socks(context) + "\n"
                + "tcp_port=" + tcpPort(context) + "\n"
                + "dns_port=" + dnsPort(context) + "\n"
                + "resolver=" + resolver(context) + "\n"
                + "exclude_pkgs=" + excludePackages(context) + "\n"
                + "tor_pkg=" + torPackage(context) + "\n"
                + "exclude_private=" + (excludePrivate(context) ? "1" : "0") + "\n"
                + "block_udp=" + (blockUdp(context) ? "1" : "0") + "\n"
                + "block_ipv6=" + (blockIpv6(context) ? "1" : "0") + "\n";
    }
}
