package dev.heresy.app;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.Context;
import android.content.Intent;
import android.os.IBinder;

/**
 * Foreground service that owns the native engine lifetime.
 *
 * Android may kill a background activity at any time; if that happened while
 * the netfilter rules were installed the device would be left pointing at dead
 * ports. A foreground service makes that state visible and much less likely.
 */
public class HeresyService extends Service {

    public static final String ACTION_START = "dev.heresy.app.action.START";
    public static final String ACTION_STOP = "dev.heresy.app.action.STOP";

    private static final String CHANNEL_ID = "heresy_status";
    private static final int NOTIFICATION_ID = 0x4845;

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
            startForeground(NOTIFICATION_ID, buildNotification("stopping", "removing redirect rules"));
            new Thread(new Runnable() {
                @Override
                public void run() {
                    Native.stop();
                    stopForeground(true);
                    stopSelf();
                }
            }, "heresy-stop").start();
            return START_NOT_STICKY;
        }

        startForeground(NOTIFICATION_ID, buildNotification("starting", "binding listeners"));
        new Thread(new Runnable() {
            @Override
            public void run() {
                int rc = Native.start(Prefs.buildConfig(HeresyService.this));
                if (rc == 0) {
                    notifyStatus("live", "all tcp is entering tor");
                } else {
                    notifyStatus("failed", "open Heresy to read the log");
                    Native.stop();
                    stopForeground(true);
                    stopSelf();
                }
            }
        }, "heresy-start").start();

        return START_STICKY;
    }

    private void notifyStatus(String title, String text) {
        NotificationManager manager =
                (NotificationManager) getSystemService(Context.NOTIFICATION_SERVICE);
        if (manager != null) {
            manager.notify(NOTIFICATION_ID, buildNotification(title, text));
        }
    }

    private Notification buildNotification(String title, String text) {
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
}
