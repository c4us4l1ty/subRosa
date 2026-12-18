package dev.heresy.app;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.Context;
import android.content.Intent;
import android.os.IBinder;
import android.util.Log;

/**
 * Orchestrates the rootless stack:
 *   1. start the bundled Tor daemon (tor-android AAR, no Orbot, no root),
 *   2. wait until it publishes a SOCKS port and a circuit exists,
 *   3. hand the VPN/ tunnel over to {@link HeresyVpnService}.
 *
 * Holds a foreground notification so Android does not reclaim the process while
 * the tunnel is live.
 */
public class HeresyService extends Service {

    private static final String TAG = "HeresyService";

    public static final String ACTION_START = "dev.heresy.app.action.START";
    public static final String ACTION_STOP = "dev.heresy.app.action.STOP";

    private static final String CHANNEL_ID = "heresy_status";
    private static final int NOTIFICATION_ID = 0x4845;
    private static final long BOOTSTRAP_TIMEOUT_MS = 150_000L;

    /**
     * Coarse lifecycle state, shared with the UI so the button follows the
     * service instead of guessing from side effects. Without this a failed or
     * in-flight attempt left the screen showing CONNECT with no way to cancel.
     */
    public static final int STATE_IDLE = 0;
    public static final int STATE_CONNECTING = 1;
    public static final int STATE_CONNECTED = 2;
    public static final int STATE_STOPPING = 3;

    private static volatile int state = STATE_IDLE;

    public static int state() {
        return state;
    }

    private volatile boolean stopping;
    private volatile boolean bringingUp;

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }

    @Override
    public void onCreate() {
        super.onCreate();
        NotificationManager manager =
                (NotificationManager) getSystemService(Context.NOTIFICATION_SERVICE);
        if (manager != null && manager.getNotificationChannel(CHANNEL_ID) == null) {
            NotificationChannel channel = new NotificationChannel(
                    CHANNEL_ID,
                    getString(R.string.channel_name),
                    NotificationManager.IMPORTANCE_LOW);
            channel.setDescription(getString(R.string.channel_description));
            channel.setShowBadge(false);
            manager.createNotificationChannel(channel);
        }
    }

    @Override
    public int onStartCommand(Intent intent, int flags, int startId) {
        final String action = intent == null ? ACTION_START : intent.getAction();

        if (ACTION_STOP.equals(action)) {
            state = STATE_STOPPING;
            startForegroundSafely(notification("disconnecting", "tearing down the tunnel"));
            new Thread(new Runnable() {
                @Override
                public void run() {
                    tearDown();
                }
            }, "heresy-stop").start();
            return START_NOT_STICKY;
        }

        if (bringingUp) {
            // Ignore a second CONNECT while the first bootstrap is in flight.
            return START_STICKY;
        }
        stopping = false;
        bringingUp = true;
        state = STATE_CONNECTING;
        startForegroundSafely(notification("starting tor", "bootstrapping the bundled daemon"));
        new Thread(new Runnable() {
            @Override
            public void run() {
                try {
                    bringUp();
                } finally {
                    bringingUp = false;
                }
            }
        }, "heresy-start").start();
        return START_STICKY;
    }

    private void bringUp() {
        stopService(new Intent(this, HeresyVpnService.class));
        // One end-to-end bootstrap budget: Tor can publish SOCKS well before it
        // has built its first circuit. Do not tear it down after a handful of
        // early failed probes.
        long deadline = System.currentTimeMillis() + BOOTSTRAP_TIMEOUT_MS;
        TorManager.start(this);

        int port = -1;
        while (!stopping && System.currentTimeMillis() < deadline) {
            port = TorManager.socksPort();
            if (port > 0 && TorManager.isListening(port)) {
                break;
            }
            sleep(400);
        }

        if (stopping) {
            return;
        }
        if (port <= 0 || !TorManager.isListening(port)) {
            notifyStatus("failed", "Tor SOCKS listener did not start; check the log");
            appendServiceLog("no live Tor SOCKS listener at bootstrap deadline (port=" + port + ")");
            tearDown();
            return;
        }

        notifyStatus("bootstrapping", "tor socks on 127.0.0.1:" + port);

        // SOCKS comes up before Tor's first circuit. Keep testing for the rest
        // of the bootstrap budget rather than abandoning Tor after ~8 seconds.
        // Each native probe has a bounded timeout, and cancellation is checked
        // between attempts so RESET remains responsive.
        String verdict = "";
        int attempt = 0;
        while (!stopping && System.currentTimeMillis() < deadline) {
            attempt++;
            verdict = Native.probe("127.0.0.1:" + port);
            if (verdict.startsWith("OK")) {
                appendServiceLog("Tor circuit verified on attempt " + attempt);
                break;
            }
            appendServiceLog("Tor circuit not ready (attempt " + attempt + "): " + verdict);
            if (System.currentTimeMillis() < deadline) {
                sleep(2000);
            }
        }
        if (stopping) {
            return;
        }
        if (!verdict.startsWith("OK")) {
            notifyStatus("no circuit", "Tor did not build a circuit within 150 seconds");
            appendServiceLog("bootstrap timed out after " + attempt + " circuit probes");
            tearDown();
            return;
        }

        if (stopping) {
            // Cancelled while Tor was bootstrapping.
            return;
        }

        Intent vpn = new Intent(this, HeresyVpnService.class);
        vpn.setAction(HeresyVpnService.ACTION_START);
        vpn.putExtra(HeresyVpnService.EXTRA_SOCKS, port);
        try {
            startService(vpn);
        } catch (Throwable error) {
            Log.e(TAG, "could not start vpn service", error);
            notifyStatus("failed", "Android refused to start the VPN service");
            tearDown();
            return;
        }

        // Service delivery and loading the native engine are asynchronous; a
        // fixed 600 ms sleep races slower devices and falsely tears down a valid
        // connection. Wait for both halves, bounded and cancellable.
        long vpnDeadline = System.currentTimeMillis() + 15_000L;
        while (!stopping && System.currentTimeMillis() < vpnDeadline
                && !(HeresyVpnService.isActive() && Native.isRunning())) {
            sleep(200);
        }
        if (stopping) {
            return;
        }
        if (HeresyVpnService.isActive() && Native.isRunning()) {
            state = STATE_CONNECTED;
            notifyStatus("connected", "all tcp is entering tor");
            watchTunnel();
        } else {
            notifyStatus("failed", "VPN did not start within 15 seconds - check the log");
            tearDown();
        }
    }

    /**
     * A connected tunnel that silently loses a half must not linger: with the
     * VPN up and the engine dead, every app's traffic is black-holed into a
     * tunnel nobody is reading.
     */
    private void watchTunnel() {
        new Thread(new Runnable() {
            @Override
            public void run() {
                while (!stopping && state == STATE_CONNECTED) {
                    sleep(2000);
                    if (stopping || state != STATE_CONNECTED) {
                        return;
                    }
                    if (!Native.isRunning() || !HeresyVpnService.isActive()) {
                        Log.w(TAG, "tunnel dropped: engine=" + Native.isRunning()
                                + " vpn=" + HeresyVpnService.isActive());
                        notifyStatus("disconnected", "the tunnel dropped - stopping tor");
                        tearDown();
                        return;
                    }
                }
            }
        }, "heresy-watch").start();
    }

    private void tearDown() {
        stopping = true;
        try {
            Intent vpn = new Intent(this, HeresyVpnService.class);
            vpn.setAction(HeresyVpnService.ACTION_STOP);
            startService(vpn);
        } catch (Throwable error) {
            Log.w(TAG, "could not stop vpn service", error);
        }
        Native.tunnelStop();
        TorManager.stop(this);
        state = STATE_IDLE;
        stopForeground(true);
        stopSelf();
    }

    /**
     * Starting a foreground service is not always permitted (Android 12+ throws
     * when the app is considered background). Never let that crash the app.
     */
    private void startForegroundSafely(Notification notification) {
        try {
            startForeground(NOTIFICATION_ID, notification);
        } catch (Throwable error) {
            Log.w(TAG, "could not enter the foreground", error);
        }
    }

    private void appendServiceLog(String text) {
        Log.w(TAG, text);
    }

    private void notifyStatus(String title, String text) {
        NotificationManager manager =
                (NotificationManager) getSystemService(Context.NOTIFICATION_SERVICE);
        if (manager != null) {
            manager.notify(NOTIFICATION_ID, notification(title, text));
        }
    }

    private Notification notification(String title, String text) {
        Intent open = new Intent(this, MainActivity.class);
        open.setFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP);
        PendingIntent pending = PendingIntent.getActivity(
                this,
                0,
                open,
                PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE);

        return new Notification.Builder(this, CHANNEL_ID)
                .setSmallIcon(R.drawable.ic_stat_heresy)
                .setContentTitle("Heresy - " + title)
                .setContentText(text)
                .setOngoing(true)
                .setContentIntent(pending)
                .build();
    }

    private void sleep(long millis) {
        try {
            Thread.sleep(millis);
        } catch (InterruptedException ignored) {
            Thread.currentThread().interrupt();
        }
    }
}
