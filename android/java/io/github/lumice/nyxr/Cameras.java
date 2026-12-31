package io.github.lumice.nyxr;

import android.Manifest;
import android.content.Context;
import android.content.pm.PackageManager;
import android.graphics.ImageFormat;
import android.hardware.camera2.*;
import android.hardware.camera2.params.StreamConfigurationMap;
import android.media.Image;
import android.media.ImageReader;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import android.util.Size;
import java.nio.ByteBuffer;
import java.nio.charset.StandardCharsets;
import java.util.Collections;

/** Camera2 owns the buffers until the native side has taken a picture. */
final class Cameras extends CameraDevice.StateCallback {
    static native void allowed(boolean yes);
    private static native void lost(int id);
    private static native void image(int id, int width, int height, int turn, boolean front,
            ByteBuffer y, int yp, ByteBuffer u, int up, ByteBuffer v, int vp, int step);

    private static Cameras current;
    private static final Handler ui = new Handler(Looper.getMainLooper());
    private final int id;
    private boolean front;
    private int angle;
    private CameraDevice device;
    private ImageReader reader;
    private long next;

    private Cameras(int id) {
        this.id = id;
    }

    static byte[] list(Context app) {
        CameraManager manager = app.getSystemService(CameraManager.class);
        StringBuilder list = new StringBuilder();
        try {
            for (String id : manager.getCameraIdList()) {
                CameraCharacteristics info = manager.getCameraCharacteristics(id);
                Integer lens = info.get(CameraCharacteristics.LENS_FACING);
                if (lens == null || size(info) == null) continue;
                String name = lens == CameraCharacteristics.LENS_FACING_FRONT ? "Front camera"
                        : lens == CameraCharacteristics.LENS_FACING_BACK ? "Back camera" : "External camera";
                list.append(id).append(' ').append(name).append('\n');
            }
        } catch (CameraAccessException | RuntimeException e) {
            return null;
        }
        return list.toString().getBytes(StandardCharsets.UTF_8);
    }

    private static Size size(CameraCharacteristics info) {
        StreamConfigurationMap map = info.get(CameraCharacteristics.SCALER_STREAM_CONFIGURATION_MAP);
        if (map == null) return null;
        Size[] choices = map.getOutputSizes(ImageFormat.YUV_420_888);
        Size best = null;
        if (choices != null) for (Size s : choices) {
            int w = s.getWidth(), h = s.getHeight();
            if (w > 640 || h > 480 || w < 32 || h < 32 || ((w | h) & 1) != 0) continue;
            if (best == null || w * h > best.getWidth() * best.getHeight()) best = s;
        }
        return best;
    }

    static byte[] permission(Context app) {
        if (app.checkSelfPermission(Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED)
            return new byte[0];
        ui.post(() -> {
            Main main = Main.main;
            if (main == null || main.isFinishing()) allowed(false);
            else main.requestPermissions(new String[]{Manifest.permission.CAMERA}, 45);
        });
        return null;
    }

    static void change(String name, int id, boolean start) {
        if (current != null && (start || current.id == id)) current.close();
        if (!start) return;
        current = new Cameras(id);
        current.open(name);
    }

    private void open(String name) {
        Main m = Main.main;
        if (m == null || m.isFinishing()) {
            close();
            return;
        }
        CameraManager manager = m.getSystemService(CameraManager.class);
        try {
            CameraCharacteristics info = manager.getCameraCharacteristics(name);
            front = info.get(CameraCharacteristics.LENS_FACING) == CameraCharacteristics.LENS_FACING_FRONT;
            angle = info.get(CameraCharacteristics.SENSOR_ORIENTATION);
            Size s = size(info);
            if (s == null) {
                close();
                return;
            }
            reader = ImageReader.newInstance(s.getWidth(), s.getHeight(), ImageFormat.YUV_420_888, 2);
            reader.setOnImageAvailableListener(this::frame, ui);
            manager.openCamera(name, this, ui);
        } catch (CameraAccessException | RuntimeException e) {
            close();
        }
    }

    private void frame(ImageReader r) {
        if (current != this) return;
        try (Image img = r.acquireLatestImage()) {
            Main m = Main.main;
            long now = SystemClock.elapsedRealtime();
            if (img == null || m == null || now < next) return;
            next = now + 60;
            int display = m.getDisplay().getRotation() * 90;
            int turn = (angle + (front ? display : -display) + 360) % 360;
            Image.Plane[] p = img.getPlanes();
            image(id, img.getWidth(), img.getHeight(), turn, front,
                    p[0].getBuffer().slice(), p[0].getRowStride(),
                    p[1].getBuffer().slice(), p[1].getRowStride(),
                    p[2].getBuffer().slice(), p[2].getRowStride(), p[1].getPixelStride());
        } catch (RuntimeException e) {
            close();
        }
    }

    @SuppressWarnings("deprecation")
    @Override public void onOpened(CameraDevice d) {
        if (current != this) {
            d.close();
            return;
        }
        device = d;
        try {
            CaptureRequest.Builder request = d.createCaptureRequest(CameraDevice.TEMPLATE_RECORD);
            request.addTarget(reader.getSurface());
            d.createCaptureSession(Collections.singletonList(reader.getSurface()), new CameraCaptureSession.StateCallback() {
                @Override public void onConfigured(CameraCaptureSession s) {
                    if (current != Cameras.this) {
                        s.close();
                        return;
                    }
                    try {
                        s.setRepeatingRequest(request.build(), null, ui);
                    } catch (CameraAccessException | RuntimeException e) {
                        close();
                    }
                }
                @Override public void onConfigureFailed(CameraCaptureSession s) {
                    close();
                }
            }, ui);
        } catch (CameraAccessException | RuntimeException e) {
            close();
        }
    }

    @Override public void onDisconnected(CameraDevice d) {
        d.close();
        close();
    }

    @Override public void onError(CameraDevice d, int error) {
        d.close();
        close();
    }

    private void close() {
        if (current != this) return;
        current = null;
        if (device != null) device.close();
        if (reader != null) reader.close();
        lost(id);
    }
}
