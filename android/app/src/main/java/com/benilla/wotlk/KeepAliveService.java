package com.benilla.wotlk;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.Service;
import android.content.Context;
import android.content.Intent;
import android.os.IBinder;

/**
 * The background keep-alive: a foreground service the activity starts when it pauses and stops
 * when it resumes.
 *
 * <p>Why it exists: the client's net write thread pings the world server every 30 s, and that
 * thread runs in this process. When the player leaves the app, Android files the process under
 * the cached-app freezer within a minute or so — and a frozen process cannot run the ping, so
 * the server times the world session out. Coming back then reads as "the game dropped me the
 * moment I looked away", regardless of the battery setting the player granted (unrestricted
 * battery governs doze and app standby, not the freezer).
 *
 * <p>A foreground service is the one sanctioned way to stay out of the freezer: the process
 * counts as foreground-bound for as long as the service runs, and the write thread keeps its
 * clock. It runs for exactly the span the client is backgrounded — {@code MainActivity} starts
 * it in {@code onPause} and stops it in {@code onResume} — so no notice stands while the game
 * is actually on screen.
 */
public class KeepAliveService extends Service {
    private static final String CHANNEL_ID = "benilla_keepalive";
    private static final int NOTIFICATION_ID = 1;

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }

    @Override
    public int onStartCommand(Intent intent, int flags, int startId) {
        startForeground(NOTIFICATION_ID, buildNotification());
        return START_STICKY;
    }

    /**
     * The standing notice: minimum importance, so it sits in the tray's silent section and never
     * makes a sound. The channel is created on demand, as the API 26+ contract requires.
     */
    private Notification buildNotification() {
        NotificationManager manager =
                (NotificationManager) getSystemService(Context.NOTIFICATION_SERVICE);
        NotificationChannel channel =
                new NotificationChannel(CHANNEL_ID, "后台保活", NotificationManager.IMPORTANCE_MIN);
        manager.createNotificationChannel(channel);
        return new Notification.Builder(this, CHANNEL_ID)
                .setContentTitle("游戏保持连接中")
                .setContentText("在后台保持与服务器的连接，回到游戏自动结束")
                .setSmallIcon(android.R.drawable.stat_notify_sync)
                .setOngoing(true)
                .build();
    }
}
