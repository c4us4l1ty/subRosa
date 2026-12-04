package dev.heresy.app;

import android.content.Intent;
import android.net.VpnService;
import android.os.ParcelFileDescriptor;
import android.util.Log;

import java.io.File;
import java.io.FileOutputStream;

/**
 * The rootless datapath.
 *
 * Establishes a TUN interface whose DNS points at hev's mapdns resolver
 * (198.18.0.2). Because Tor carries TCP only, DNS is never sent as UDP: hev
 * maps each queried name to a synthetic IP and defers resolution to the SOCKS
 * server, so the name is resolved inside the Tor circuit.
 *
 * Heresy's own UID is excluded from the tunnel, otherwise Tor's circuits and
 * the SOCKS handshake would be routed back into the tunnel.
 */
public class HeresyVpnService extends VpnService {

    private static final String TAG = "HeresyVpn";

    public static final String ACTION_START = "dev.heresy.app.vpn.START";
    public static final String ACTION_STOP = "dev.heresy.app.vpn.STOP";
    public static final String EXTRA_SOCKS = "socks";

    private static final String VPN_ADDRESS = "198.18.0.1";
    private static final String VPN_DNS = "198.18.0.2";
    private static final int VPN_PREFIX = 24;
    private static final int VPN_MTU = 1500;
    // IPv6 is claimed and black-holed rather than left un-routed: an unclaimed
    // v6 route would let v6-capable apps bypass the tunnel entirely.
    private static final String VPN_ADDRESS6 = "fc00::1";
    private static final int VPN_PREFIX6 = 64;

    private static volatile boolean active;

    private ParcelFileDescriptor tun;
    private int socksPort = -1;
    private boolean tornDown;

    public static boolean isActive() {
        return active;
    }

    @Override
    public int onStartCommand(Intent intent, int flags, int startId) {
        final String action = intent == null ? ACTION_START : intent.getAction();
        if (ACTION_STOP.equals(action)) {
            tearDown();
            return START_NOT_STICKY;
        }
        // A fresh START may reuse this instance after a failed attempt: clear
        // the teardown latch so the next teardown still runs.
        tornDown = false;
        int port = intent != null ? intent.getIntExtra(EXTRA_SOCKS, -1) : -1;
        if (port <= 0) {
            port = TorManager.socksPort();
        }
        socksPort = port;
        bringUp();
        return START_STICKY;
    }

    private void bringUp() {
        if (tun != null) {
            return;
        }
        if (socksPort <= 0) {
            Log.e(TAG, "no tor socks port yet, refusing to establish the tunnel");
            stopSelf();
            return;
        }
        if (!TorManager.isListening(socksPort)) {
            // The port was published once but nothing is accepting on it now.
            Log.e(TAG, "tor is not listening on " + socksPort + ", refusing to tunnel into nothing");
            stopSelf();
            return;
        }

        try {
            Builder builder = new Builder();
            builder.setSession("Heresy");
            builder.setMtu(VPN_MTU);
            builder.addAddress(VPN_ADDRESS, VPN_PREFIX);
            builder.addAddress(VPN_ADDRESS6, VPN_PREFIX6);
            // mapdns endpoint: must match mapdns.address in the hev config.
            builder.addDnsServer(VPN_DNS);
            builder.addRoute("0.0.0.0", 0);
            // No v6 support downstream: claim it so nothing leaks around Tor.
            builder.addRoute("::", 0);
            try {
                builder.addDisallowedApplication(getPackageName());
            } catch (Exception error) {
                Log.w(TAG, "could not exclude own uid from the tunnel", error);
            }

            tun = builder.establish();
            if (tun == null) {
                throw new IllegalStateException("establish() returned null (permission revoked?)");
            }

            File config = new File(getFilesDir(), "hev.yml");
            try (FileOutputStream out = new FileOutputStream(config)) {
                out.write(Native.configYaml(socksPort, VPN_MTU).getBytes("UTF-8"));
            }

            int rc = Native.tunnelStart(config.getAbsolutePath(), tun.getFd());
            if (rc != 0) {
                throw new IllegalStateException("tunnel engine refused to start (rc=" + rc + ")");
            }
            active = true;
            Log.i(TAG, "tunnel established on fd " + tun.getFd() + " via socks " + socksPort);
        } catch (Throwable error) {
            Log.e(TAG, "could not establish the tunnel", error);
            tearDown();
        }
    }

    private void tearDown() {
        if (tornDown) {
            return;
        }
        tornDown = true;
        active = false;
        try {
            Native.tunnelStop();
        } catch (Throwable error) {
            Log.w(TAG, "tunnelStop failed", error);
        }
        if (tun != null) {
            try {
                tun.close();
            } catch (Exception ignored) {
                // closing a dead descriptor is fine
            }
            tun = null;
        }
        stopSelf();
    }

    @Override
    public void onRevoke() {
        // Another VPN app took over, or the user revoked consent.
        Log.w(TAG, "vpn revoked by the system");
        tearDown();
    }

    @Override
    public void onDestroy() {
        // Being destroyed without an explicit STOP (system reclaim, another VPN
        // taking over) must still release the engine and the tun descriptor,
        // otherwise the tunnel keeps running with no owner.
        tearDown();
        super.onDestroy();
    }
}
