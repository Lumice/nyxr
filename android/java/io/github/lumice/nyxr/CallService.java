package io.github.lumice.nyxr;

import android.Manifest;
import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Person;
import android.app.Service;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.content.pm.ServiceInfo;
import android.media.AudioAttributes;
import android.os.Build;
import android.os.IBinder;
import android.os.PowerManager;
import android.provider.Settings;
import android.widget.Toast;
import java.util.UUID;

/** The native call lives on its own threads. Keep them awake only until it ends. */
public final class CallService extends Service {
    private static final int LIVE = 410, RING = 411;
    private static final String TALK = "voice", INCOMING = "incoming", QUIET = "quiet-calls";
    private static final int MUTE = 1, LEAVE = 2, ANSWER = 3, DECLINE = 4;
    private static int active, ringing;
    private static String ticket;
    private PowerManager.WakeLock awake;

    private static native void action(int generation, int what);

    private static int icon(Context c) {
        return c.getApplicationInfo().icon;
    }

    private static PendingIntent button(Context c, int generation, int what) {
        int flags = PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT;
        Intent intent = new Intent().setIdentifier(generation + "/" + what)
                .putExtra("generation", generation).putExtra("what", what);
        if (what == 0 || what == ANSWER) {
            if (what == ANSWER) intent.putExtra("nyxr.answer", ticket);
            return PendingIntent.getActivity(c, 40 + what, intent.setClass(c, Main.class), flags);
        }
        return PendingIntent.getBroadcast(c, 40 + what, intent.setClass(c, Controls.class), flags);
    }

    public static final class Controls extends BroadcastReceiver {
        @Override public void onReceive(Context c, Intent i) {
            int id = i.getIntExtra("generation", 0), what = i.getIntExtra("what", 0);
            if (id != 0 && id == (what == DECLINE ? ringing : active)) action(id, what);
        }
    }

    // Main is exported. Only accept the pending intent we made for this ring.
    static void opened(Intent i) {
        if (ticket != null && ticket.equals(i.getStringExtra("nyxr.answer"))) {
            ticket = null;
            action(ringing, ANSWER);
        }
    }

    static void ring(Main main, String name, int id, boolean sound) {
        NotificationManager nm = main.getSystemService(NotificationManager.class);
        ringing = id;
        ticket = null;
        nm.cancel(RING);
        if (id == 0 || !nm.areNotificationsEnabled()) return;
        ticket = UUID.randomUUID().toString();
        NotificationChannel channel = new NotificationChannel(sound ? INCOMING : QUIET,
                sound ? "Incoming calls" : "Silent calls", NotificationManager.IMPORTANCE_HIGH);
        AudioAttributes attrs = new AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_NOTIFICATION_RINGTONE).build();
        channel.setSound(sound ? Settings.System.DEFAULT_RINGTONE_URI : null, attrs);
        nm.createNotificationChannel(channel);
        PendingIntent accept = button(main, id, ANSWER), decline = button(main, id, DECLINE);
        PendingIntent open = button(main, id, 0);
        // Outside a foreground service Android requires a full-screen intent for CallStyle.
        boolean full = Build.VERSION.SDK_INT >= 34 ? nm.canUseFullScreenIntent()
                : main.checkSelfPermission(Manifest.permission.USE_FULL_SCREEN_INTENT) == PackageManager.PERMISSION_GRANTED;
        if (full && Build.VERSION.SDK_INT >= 31) {
            Person who = new Person.Builder().setName(name.isEmpty() ? "nyxr" : name).setImportant(true).build();
            Notification notice = incoming(main, channel, name, open).setFullScreenIntent(open, true)
                    .setStyle(Notification.CallStyle.forIncomingCall(who, decline, accept)).build();
            if (post(nm, notice, sound)) return;
        }
        Notification notice = incoming(main, channel, name, open)
                .addAction(new Notification.Action.Builder(null, "Decline", decline).build())
                .addAction(new Notification.Action.Builder(null, "Accept", accept).build()).build();
        post(nm, notice, sound);
    }

    private static Notification.Builder incoming(Main main, NotificationChannel channel, String name, PendingIntent open) {
        return new Notification.Builder(main, channel.getId()).setSmallIcon(icon(main))
                .setContentTitle(name).setContentText("Incoming call").setCategory(Notification.CATEGORY_CALL)
                .setOngoing(true).setTimeoutAfter(30000).setContentIntent(open);
    }

    private static boolean post(NotificationManager nm, Notification notice, boolean sound) {
        if (sound) notice.flags |= Notification.FLAG_INSISTENT;
        try {
            nm.notify(RING, notice);
            return true;
        } catch (IllegalArgumentException | SecurityException e) {
            return false;
        }
    }

    static void update(Main main, String name, int id, boolean muted) {
        active = id;
        Intent i = new Intent(main, CallService.class);
        if (id == 0) {
            main.stopService(i);
            return;
        }
        try {
            main.startForegroundService(i.putExtra("name", name).putExtra("generation", id).putExtra("muted", muted));
        } catch (IllegalStateException | SecurityException e) {
            unavailable(main);
        }
    }

    private static void unavailable(Context c) {
        Toast.makeText(c, "Keep nyxr open for this call.", Toast.LENGTH_LONG).show();
    }

    @Override public int onStartCommand(Intent i, int flags, int start) {
        if (i == null || active == 0 || active != i.getIntExtra("generation", 0)) {
            stopSelf(start);
            return START_NOT_STICKY;
        }
        NotificationChannel channel = new NotificationChannel(TALK, "Ongoing call", NotificationManager.IMPORTANCE_LOW);
        channel.setSound(null, null);
        getSystemService(NotificationManager.class).createNotificationChannel(channel);
        boolean mute = i.getBooleanExtra("muted", false);
        Notification notice = new Notification.Builder(this, TALK).setSmallIcon(icon(this))
                .setOngoing(true).setOnlyAlertOnce(true).setCategory(Notification.CATEGORY_CALL)
                .setContentTitle(i.getStringExtra("name")).setContentText(mute ? "Microphone muted" : "In a call")
                .setContentIntent(button(this, active, 0))
                .addAction(new Notification.Action.Builder(null, mute ? "Unmute" : "Mute", button(this, active, MUTE)).build())
                .addAction(new Notification.Action.Builder(null, "Hang up", button(this, active, LEAVE)).build()).build();
        int type = ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK;
        if (checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED)
            type |= ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE;
        try {
            startForeground(LIVE, notice, type);
        } catch (SecurityException e) {
            unavailable(this);
            stopSelf(start);
            return START_NOT_STICKY;
        }
        if (awake == null) {
            awake = getSystemService(PowerManager.class).newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "nyxr:call");
            awake.acquire();
        }
        return START_NOT_STICKY;
    }

    @Override public void onDestroy() {
        if (awake != null) awake.release();
        stopForeground(STOP_FOREGROUND_REMOVE);
        super.onDestroy();
    }

    @Override public IBinder onBind(Intent intent) {
        return null;
    }
}
