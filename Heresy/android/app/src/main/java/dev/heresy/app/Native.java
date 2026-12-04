package dev.heresy.app;

/**
 * Thin JNI facade over the Rust core (libheresy.so).
 * Implementations live in Heresy/rust/src/lib.rs.
 */
public final class Native {

    static {
        System.loadLibrary("heresy");
    }

    private Native() {
    }

    /** Start the proxy. Returns 0 on success, negative on failure. */
    public static native int start(String config);

    /** Remove redirect rules and stop the listeners. Safe to call twice. */
    public static native void stop();

    public static native boolean isRunning();

    public static native boolean isRooted();

    /** Pending log lines, newest last. Destructive read. */
    public static native String drainLog();

    /** JSON counters: {"tcp":n,"tcp_failed":n,"dns":n,"dns_failed":n,"up":n,"down":n} */
    public static native String stats();

    /** SOCKS5 probe through Tor. Returns "OK ..." or "ERROR ...". */
    public static native String probe(String socksEndpoint);

    /** Remove any leftover netfilter rules from a previous run. */
    public static native void cleanup();

    public static native String version();
}
