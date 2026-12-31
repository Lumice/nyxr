package io.github.lumice.nyxr;

import android.app.*;
import android.content.Context;
import android.content.Intent;
import android.content.pm.ServiceInfo;
import android.content.res.Configuration;
import android.graphics.PixelFormat;
import android.graphics.Rect;
import android.hardware.display.DisplayManager;
import android.hardware.display.VirtualDisplay;
import android.media.Image;
import android.media.ImageReader;
import android.media.projection.MediaProjection;
import android.media.projection.MediaProjectionManager;
import android.os.Build;
import android.os.Handler;
import android.os.IBinder;
import android.os.Looper;
import android.view.WindowManager;
import java.nio.ByteBuffer;

/** A grant is good for one display. Never save it or carry it into another call. */
public final class Projection extends Service {
    private static native void ended(int id, boolean failed);
    private static native void frame(int id, ByteBuffer rgba, int w, int h, int stride);

    private static int wanted, asking;
    private static Projection current;

    static void request(int id, boolean start) {
        if (!start) {
            if (wanted == id) wanted = 0;
            if (current != null && current.id == id) current.finish(false);
            return;
        }
        Main m = Main.main;
        if (m == null || m.isFinishing() || asking != 0 || current != null) {
            ended(id, true);
            return;
        }
        wanted = asking = id;
        try {
            m.startActivityForResult(m.getSystemService(MediaProjectionManager.class).createScreenCaptureIntent(), 47);
        } catch (RuntimeException e) {
            asking = wanted = 0;
            ended(id, true);
        }
    }

    static void result(Main m, int result, Intent data) {
        int id = asking;
        asking = 0;
        if (id == 0 || id != wanted) return;
        if (result != Activity.RESULT_OK || data == null) {
            wanted = 0;
            ended(id, false);
            return;
        }
        try {
            m.startForegroundService(new Intent(m, Projection.class).putExtra("id", id).putExtra("grant", data));
        } catch (RuntimeException e) {
            wanted = 0;
            ended(id, true);
        }
    }

    private int id, width, height;
    private final Handler ui = new Handler(Looper.getMainLooper());
    private MediaProjection projection;
    private VirtualDisplay display;
    private ImageReader reader;
    private final MediaProjection.Callback callback = new MediaProjection.Callback() {
        @Override public void onStop() {
            finish(false);
        }

        @Override public void onCapturedContentResize(int w, int h) {
            if (current == Projection.this) resize(w, h);
        }
    };

    @Override public int onStartCommand(Intent i, int flags, int start) {
        int next = i == null ? 0 : i.getIntExtra("id", 0);
        Intent grant = i == null ? null : i.getParcelableExtra("grant");
        if (grant == null) {
            if (current == this && next == id) finish(false);
            else if (current == null) stopSelf(start);
            return START_NOT_STICKY;
        }
        try {
            NotificationChannel ch = new NotificationChannel("sharing", "Screen sharing", NotificationManager.IMPORTANCE_LOW);
            ch.setSound(null, null);
            getSystemService(NotificationManager.class).createNotificationChannel(ch);
            Intent stop = new Intent(this, Projection.class).setAction("stop").putExtra("id", next);
            PendingIntent end = PendingIntent.getService(this, next, stop, PendingIntent.FLAG_IMMUTABLE);
            Notification n = new Notification.Builder(this, ch.getId()).setSmallIcon(android.R.drawable.ic_menu_view)
                    .setContentTitle("Sharing your screen").setOngoing(true)
                    .addAction(new Notification.Action.Builder(null, "Stop sharing", end).build()).build();
            // Even if nobody wants it any more: Android ends the program if this is left out.
            startForeground(412, n, ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PROJECTION);
            if (next != wanted) {
                if (current == null) stopSelf(start);
                return START_NOT_STICKY;
            }
            current = this;
            id = next;
            projection = getSystemService(MediaProjectionManager.class).getMediaProjection(Activity.RESULT_OK, grant);
            projection.registerCallback(callback, ui);
            bounds();
        } catch (RuntimeException e) {
            if (current == this) {
                finish(true);
            } else {
                if (next == wanted) wanted = 0;
                ended(next, true);
                stopSelf(start);
            }
        }
        return START_NOT_STICKY;
    }

    @Override public void onConfigurationChanged(Configuration configuration) {
        super.onConfigurationChanged(configuration);
        if (current == this && Build.VERSION.SDK_INT < 34) bounds();
    }

    private void bounds() {
        Rect r = getSystemService(WindowManager.class).getMaximumWindowMetrics().getBounds();
        resize(r.width(), r.height());
    }

    private void resize(int w, int h) {
        if (w <= 0 || h <= 0) return;
        double scale = Math.min(1., Math.min(1280. / w, 720. / h));
        int x = Math.max(2, (int) (w * scale) & ~1), y = Math.max(2, (int) (h * scale) & ~1);
        if (x == width && y == height) return;
        width = x;
        height = y;
        int dpi = getResources().getDisplayMetrics().densityDpi;
        ImageReader old = reader;
        try {
            reader = ImageReader.newInstance(x, y, PixelFormat.RGBA_8888, 2);
            reader.setOnImageAvailableListener(this::read, ui);
            if (display == null) {
                display = projection.createVirtualDisplay("nyxr", x, y, dpi,
                        DisplayManager.VIRTUAL_DISPLAY_FLAG_AUTO_MIRROR, reader.getSurface(), null, ui);
                if (display == null) finish(true);
            } else {
                display.resize(x, y, dpi);
                display.setSurface(reader.getSurface());
            }
        } catch (RuntimeException e) {
            finish(true);
        } finally {
            if (old != null && old != reader) old.close();
        }
    }

    private void read(ImageReader r) {
        if (current != this || r != reader) return;
        try (Image image = reader.acquireLatestImage()) {
            if (image == null) return;
            Image.Plane p = image.getPlanes()[0];
            frame(id, p.getBuffer().slice(), image.getWidth(), image.getHeight(), p.getRowStride());
        } catch (RuntimeException e) {
            finish(true);
        }
    }

    private void finish(boolean failed) {
        if (current != this) return;
        current = null;
        wanted = 0;
        if (projection != null) projection.unregisterCallback(callback);
        if (display != null) display.release();
        if (reader != null) reader.close();
        if (projection != null) projection.stop();
        display = null;
        reader = null;
        projection = null;
        width = height = 0;
        ended(id, failed);
        stopForeground(STOP_FOREGROUND_REMOVE);
        stopSelf();
    }

    @Override public void onDestroy() {
        finish(false);
        super.onDestroy();
    }

    @Override public IBinder onBind(Intent intent) {
        return null;
    }
}
