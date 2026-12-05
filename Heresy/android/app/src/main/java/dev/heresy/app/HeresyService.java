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
        TorManager.start(this);

        int port = -1;
        long deadline = System.currentTimeMillis() + BOOTSTRAP_TIMEOUT_MS;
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
        if (port <= 0) {
            notifyStatus("failed", "tor did not start - open Heresy for the log");
            tearDown();
            return;
        }

        notifyStatus("bootstrapping", "tor socks on 127.0.0.1:" + port);

        // A listening SOCKS port is not the same as a working circuit; probe
        // before we claim success (retry: circuits take a few seconds).
        String verdict = "";
        for (int attempt = 0; attempt < 3 && !stopping; attempt++) {
            verdict = Native.probe("127.0.0.1:" + port);
            if (verdict.startsWith("OK")) {
                break;
            }
            sleep(2500);
        }
        if (stopping) {
            return;
        }
        if (!verdict.startsWith("OK")) {
            // Building the tunnel now would show CONNECTED while carrying
            // nothing: every app would time out or fall back to its browser's
            // cache, which looks exactly like "the block page still wins".
            notifyStatus("no circuit",
                    "tor could not reach the network - this network probably blocks tor");
            appendServiceLog("no circuit after 3 probes; refusing to build an empty tunnel");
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
        startService(vpn);

        sleep(600);
        // Both halves must be real: the tun claimed by the VPN service and the
        // engine still alive behind it.
        if (HeresyVpnService.isActive() && Native.isRunning()) {
            state = STATE_CONNECTED;
            notifyStatus("connected", "all tcp is entering tor");
            watchTunnel();
        } else {
            notifyStatus("failed", "vpn did not come up - check the log");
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
