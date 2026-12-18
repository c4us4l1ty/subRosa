package dev.heresy.app;

import android.content.Context;
import android.content.Intent;
import android.util.Log;

/**
 * Thin wrapper around the bundled Tor daemon (org.torproject.jni.TorService).
 *
 * The daemon runs inside Heresy's own process: no Orbot, no termux, no root.
 * TorService starts tor, waits for its control socket, then publishes the
 * SOCKS port it actually bound via {@code TorService.socksPort}.
 */
public final class TorManager {

    private static final String TAG = "HeresyTor";

    private TorManager() {
    }

    /** Ask the bundled daemon to boot. Safe to call repeatedly. */
    public static void start(Context context) {
        try {
            int currentPort = org.torproject.jni.TorService.socksPort;
            if (currentPort > 0 && isListening(currentPort)) {
                Log.i(TAG, "bundled tor is already listening on 127.0.0.1:" + currentPort);
                return;
            }

            // TorService.socksPort is static and is not cleared when its service
            // exits. A stale positive value made callers probe a dead loopback
            // port (ECONNREFUSED / errno 111) instead of waiting for the new
            // daemon to publish its listener.
            org.torproject.jni.TorService.socksPort = -1;
            Intent intent = new Intent(context, org.torproject.jni.TorService.class);
            context.startService(intent);
        } catch (Throwable error) {
            Log.e(TAG, "could not start bundled tor", error);
        }
    }

    public static void stop(Context context) {
        try {
            context.stopService(new Intent(context, org.torproject.jni.TorService.class));
        } catch (Throwable error) {
            Log.e(TAG, "could not stop bundled tor", error);
        }
    }

    /**
     * SOCKS port published by the daemon, or {@code -1} while it is still
     * bootstrapping / not running.
     */
    public static int socksPort() {
        try {
            return org.torproject.jni.TorService.socksPort;
        } catch (Throwable error) {
            Log.e(TAG, "socksPort unavailable", error);
            return -1;
        }
    }

    /**
     * Whether something is actually listening on the published port.
     *
     * {@code TorService.socksPort} is a static that keeps its last value after
     * the daemon stops, so a reconnect would otherwise race against a dead
     * port and report a tunnel that carries nothing.
     */
    public static boolean isListening(int port) {
        if (port <= 0 || port > 65535) {
            return false;
        }
        java.net.Socket probe = new java.net.Socket();
        try {
            probe.connect(new java.net.InetSocketAddress("127.0.0.1", port), 400);
            return true;
        } catch (Exception error) {
            return false;
        } finally {
            try {
                probe.close();
            } catch (Exception ignored) {
                // nothing to do
            }
        }
    }

    public static String socksEndpoint() {
        int port = socksPort();
        return port > 0 ? "127.0.0.1:" + port : "";
    }

    public static String torrcPath(Context context) {
        try {
            return org.torproject.jni.TorService.getTorrc(context).getAbsolutePath();
        } catch (Throwable error) {
            return "";
        }
    }
}
