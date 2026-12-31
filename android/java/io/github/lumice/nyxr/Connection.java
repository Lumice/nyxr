package io.github.lumice.nyxr;

import android.app.Notification;
import android.app.PendingIntent;
import android.app.Service;
import android.content.Context;
import android.content.Intent;
import android.os.IBinder;

/** The gateway is the only way nyxr hears about messages and calls. */
public final class Connection extends Service {
    private static boolean wanted, up;

    static void want(Context c, boolean on) {
        Intent i = new Intent(c, Connection.class);
        wanted = on;
        if (on) c.startForegroundService(i);
        // One that is still starting may not be stopped before it came to the foreground.
        else if (up) c.stopService(i);
    }

    @Override
    public void onDestroy() {
        up = false;
        super.onDestroy();
    }

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }

    @Override
    public int onStartCommand(Intent intent, int flags, int startId) {
        PendingIntent open = PendingIntent.getActivity(this, 20, new Intent(this, Main.class),
                PendingIntent.FLAG_IMMUTABLE);
        startForeground(20, new Notification.Builder(this, "connection")
                .setSmallIcon(android.R.drawable.stat_notify_chat)
                .setContentTitle("Listening for messages and calls")
                .setContentIntent(open).setOngoing(true).setShowWhen(false)
                .setCategory(Notification.CATEGORY_SERVICE).build());
        up = true;
        if (!wanted) stopSelf(startId);
        return START_NOT_STICKY;
    }
}
