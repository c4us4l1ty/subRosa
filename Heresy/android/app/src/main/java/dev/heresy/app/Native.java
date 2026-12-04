package dev.heresy.app;

/**
 * JNI facade over the Rust core (libheresy.so), implemented in Heresy/rust/src/lib.rs.
 */
public final class Native {

    static {
        System.loadLibrary("heresy");
    }

    private Native() {
    }

    /** hev-socks5-tunnel config pointing at Tor's SOCKS port, with mapdns. */
    public static native String configYaml(int socksPort, int mtu);

    /** Run the tunnel against the VpnService file descriptor. 0 = ok. */
    public static native int tunnelStart(String configPath, int tunFd);

    public static native void tunnelStop();

    public static native boolean isRunning();

    /** Pending log lines, oldest first. Destructive read. */
    public static native String drainLog();

    /** JSON: {"running":bool,"uptime":seconds} */
    public static native String stats();

    /** SOCKS5 probe through Tor ("OK ..." / "ERROR ..."). */
    public static native String probe(String socksEndpoint);

    /** No-op in the rootless design; kept so old UI builds still link. */
    public static native void cleanup();

    public static native String version();
}
