package io.github.lumice.nyxr;

import android.Manifest;
import android.app.AlertDialog;
import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.RemoteInput;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.pm.PackageManager;
import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.net.ConnectivityManager;
import android.net.Network;
import android.os.Build;
import android.os.Bundle;
import android.provider.Settings;
import java.nio.charset.StandardCharsets;
import org.json.JSONArray;
import org.json.JSONException;

public final class Alerts {
    private static Context app;
    private static NotificationManager manager;
    private static SharedPreferences prefs;
    private static boolean service, allowed;
    private static String pending;
    private static volatile boolean listening;

    private static native void action(byte[] key, byte[] text);
    private static native void network(long handle);

    static synchronized void create(Context c) {
        if (app != null) return;
        app = c.getApplicationContext();
        prefs = app.getSharedPreferences("alerts", Context.MODE_PRIVATE);
        manager = app.getSystemService(NotificationManager.class);
        channel("messages", "Messages", NotificationManager.IMPORTANCE_DEFAULT);
        channel("calls", "Incoming calls", NotificationManager.IMPORTANCE_HIGH);
        channel("quiet", "Silent notifications", NotificationManager.IMPORTANCE_LOW);
        channel("connection", "Background connection", NotificationManager.IMPORTANCE_LOW);
        ConnectivityManager cm = app.getSystemService(ConnectivityManager.class);
        Network first = cm.getActiveNetwork();
        network(first == null ? 0 : first.getNetworkHandle());
        cm.registerDefaultNetworkCallback(new ConnectivityManager.NetworkCallback() {
            private Network current = first;

            @Override
            public void onAvailable(Network n) {
                current = n;
                network(n.getNetworkHandle());
            }

            @Override
            public void onLost(Network n) {
                // Synchronous queries here can still return the old network.
                if (n.equals(current)) {
                    current = null;
                    network(0);
                }
            }
        });
    }

    private static void channel(String id, String label, int level) {
        NotificationChannel ch = new NotificationChannel(id, label, level);
        if (level == NotificationManager.IMPORTANCE_LOW) ch.setSound(null, null);
        if (id.equals("calls")) ch.setSound(Settings.System.DEFAULT_RINGTONE_URI,
                new android.media.AudioAttributes.Builder().setUsage(android.media.AudioAttributes.USAGE_NOTIFICATION_RINGTONE).build());
        if (id.equals("connection")) ch.setShowBadge(false);
        manager.createNotificationChannel(ch);
    }

    static synchronized void open(Intent intent) {
        CallService.opened(intent);
        if ("nyxr.open".equals(intent.getAction())) pending = intent.getStringExtra("notice");
        if (listening && pending != null) {
            action(pending.getBytes(StandardCharsets.UTF_8), null);
            pending = null;
        }
    }

    private static void signedIn(Main m, boolean signed, boolean notify) {
        if (m != Main.main || m != null && m.isFinishing()) return;
        boolean stay = signed && prefs.getBoolean("stay", true);
        boolean enabled = manager.areNotificationsEnabled();
        // A service started before the first grant has no entry in the shade.
        if (stay != service || stay && enabled && !allowed) {
            Intent i = new Intent(app, Connection.class);
            try {
                if (stay && m == null) return;
                if (stay) m.startForegroundService(i);
                else app.stopService(i);
                service = stay;
                allowed = enabled;
            } catch (IllegalStateException | SecurityException e) {
                // A background start may be refused. Try again on resume.
            }
        }
        if (m != null && signed && notify && Build.VERSION.SDK_INT >= 33 && !prefs.getBoolean("asked", false)) {
            prefs.edit().putBoolean("asked", true).apply();
            if (m.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) == PackageManager.PERMISSION_GRANTED) return;
            new AlertDialog.Builder(m).setMessage("Allow notifications to hear about messages and calls while nyxr is in the background.")
                    .setPositiveButton("Continue", (d, w) -> m.requestPermissions(
                            new String[] { Manifest.permission.POST_NOTIFICATIONS }, 20))
                    .setNegativeButton("No thanks", null).show();
        }
    }

    private static byte[] yes(boolean value) {
        return new byte[] { (byte) (value ? 1 : 0) };
    }

    static byte[] asked(int what, byte[] data, int a, int b, int c) {
        Main m = Main.main;
        switch (what) {
            case 20:
                return yes(manager.areNotificationsEnabled());
            case 21:
                post(data, a, b != 0, c);
                break;
            case 22:
                if (data.length == 0) manager.cancelAll();
                else manager.cancel(new String(data, StandardCharsets.UTF_8), 21);
                break;
            case 23:
                synchronized (Alerts.class) {
                    listening = true;
                    open(new Intent());
                }
                break;
            case 24:
                new android.os.Handler(app.getMainLooper()).post(() -> signedIn(m, a != 0, b != 0));
                break;
            case 25:
                if (a >= 0) prefs.edit().putBoolean("stay", a != 0).apply();
                return yes(prefs.getBoolean("stay", true));
            case 26:
                if (m != null) m.runOnUiThread(() -> m.startActivity(new Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS)
                        .putExtra(Settings.EXTRA_APP_PACKAGE, app.getPackageName())));
                break;
            case 27:
                JSONArray active = new JSONArray();
                for (android.service.notification.StatusBarNotification n : manager.getActiveNotifications()) {
                    if (n.getId() == 21) active.put(n.getNotification().extras.getString("notice"));
                }
                return active.toString().getBytes(StandardCharsets.UTF_8);
            default:
        }
        return null;
    }

    private static void post(byte[] data, int size, boolean sound, int generation) {
        try {
            JSONArray a = new JSONArray(new String(data, 0, size, StandardCharsets.UTF_8));
            String key = a.getString(0), tag = a.getString(1), title = a.getString(2), body = a.getString(3);
            boolean call = a.getBoolean(4);
            Intent open = new Intent(app, Main.class).setAction("nyxr.open").setIdentifier(key).putExtra("notice", key);
            Bundle extra = new Bundle();
            extra.putString("notice", key);
            Notification.Builder n = new Notification.Builder(app, sound ? (call ? "calls" : "messages") : "quiet")
                    .setSmallIcon(call ? android.R.drawable.sym_call_incoming : android.R.drawable.stat_notify_chat)
                    .setContentTitle(title).setContentText(body).setStyle(new Notification.BigTextStyle().bigText(body))
                    .setVisibility(Notification.VISIBILITY_PRIVATE).setAutoCancel(true).addExtras(extra)
                    .setCategory(call ? Notification.CATEGORY_CALL : Notification.CATEGORY_MESSAGE)
                    .setContentIntent(PendingIntent.getActivity(app, 21, open, PendingIntent.FLAG_IMMUTABLE));
            if (call) {
                CallService.ring(app, n, title, tag, generation, sound);
                return;
            }
            if (data.length > size) {
                BitmapFactory.Options opts = new BitmapFactory.Options();
                opts.inJustDecodeBounds = true;
                BitmapFactory.decodeByteArray(data, size, data.length - size, opts);
                if (opts.outWidth > 0 && opts.outHeight > 0 && opts.outWidth <= 512 && opts.outHeight <= 512) {
                    opts.inJustDecodeBounds = false;
                    Bitmap face = BitmapFactory.decodeByteArray(data, size, data.length - size, opts);
                    if (face != null) n.setLargeIcon(face);
                }
            }
            if (a.getBoolean(5)) {
                Intent reply = new Intent(app, Reply.class).setIdentifier(key).putExtra("notice", key).putExtra("tag", tag);
                int flags = Build.VERSION.SDK_INT >= 31 ? PendingIntent.FLAG_MUTABLE : 0;
                n.addAction(new Notification.Action.Builder(null, "Reply", PendingIntent.getBroadcast(app, 22, reply, flags))
                        .addRemoteInput(new RemoteInput.Builder("text").setLabel("Reply").build())
                        .setSemanticAction(Notification.Action.SEMANTIC_ACTION_REPLY).build());
            }
            manager.notify(tag, 21, n.build());
        } catch (JSONException | SecurityException ignored) {
        }
    }

    public static final class Reply extends BroadcastReceiver {
        @Override
        public void onReceive(Context c, Intent i) {
            Bundle results = RemoteInput.getResultsFromIntent(i);
            CharSequence text = results == null ? null : results.getCharSequence("text");
            if (text == null || text.length() == 0) return;
            byte[] key = i.getStringExtra("notice").getBytes(StandardCharsets.UTF_8);
            byte[] body = text.toString().getBytes(StandardCharsets.UTF_8);
            String tag = i.getStringExtra("tag");
            if (listening) {
                action(key, body);
                dismiss(c, tag, i.getStringExtra("notice"));
                return;
            }
            // The system can keep a notification longer than the process.
            PendingResult result = goAsync();
            new Thread(() -> {
                try {
                    byte[] home = c.getFilesDir().getPath().getBytes(StandardCharsets.UTF_8);
                    if (Main.reply(home, key, body)) dismiss(c, tag, i.getStringExtra("notice"));
                    else new android.os.Handler(c.getMainLooper()).post(() ->
                            android.widget.Toast.makeText(c, "Reply not sent", android.widget.Toast.LENGTH_LONG).show());
                } finally {
                    result.finish();
                }
            }, "reply").start();
        }

        private void dismiss(Context c, String tag, String key) {
            NotificationManager m = c.getSystemService(NotificationManager.class);
            for (android.service.notification.StatusBarNotification n : m.getActiveNotifications()) {
                if (tag.equals(n.getTag()) && key.equals(n.getNotification().extras.getString("notice"))) {
                    // Complete RemoteInput before cancellation, or Android keeps a spinner.
                    Notification original = n.getNotification();
                    Notification done = new Notification.Builder(c, original.getChannelId())
                            .setSmallIcon(android.R.drawable.stat_notify_chat)
                            .setContentTitle(original.extras.getCharSequence(Notification.EXTRA_TITLE))
                            .setContentIntent(original.contentIntent).setOnlyAlertOnce(true)
                            .setTimeoutAfter(1000).build();
                    m.notify(tag, 21, done);
                }
            }
        }
    }
}
