package io.github.lumice.nyxr;

import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.ContentResolver;
import android.content.Intent;
import android.database.Cursor;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.os.ParcelFileDescriptor;
import android.os.Process;
import android.provider.MediaStore;
import android.provider.OpenableColumns;
import android.system.Os;
import android.view.inputmethod.InputContentInfo;
import android.webkit.MimeTypeMap;
import android.widget.Toast;
import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.UUID;
import java.util.concurrent.ArrayBlockingQueue;
import org.json.JSONArray;

/** Dialogs and grants live on the activity. Only the worker asking for files reads them. */
final class Files {
    private static final int PHOTOS = 30, DOCUMENT = 31, CAMERA = 32;
    private static final int MOST = 10;
    private final Main main;
    private final File inbox;
    // The session outlives an activity, and listens only once.
    private static final HashMap<Integer, Batch> waiting = new HashMap<>();
    private static boolean ready, swept;
    private static int next;
    private ArrayBlockingQueue<Batch> picker;
    private boolean several, attachment;
    private Uri camera;
    private static volatile long limit = 100L << 20;

    private static native void incoming(int id, boolean keyboard);

    Files(Main m, Bundle state) {
        main = m;
        inbox = new File(m.getCacheDir(), "incoming");
        if (state != null) {
            camera = state.getParcelable("camera");
            several = state.getBoolean("several");
            attachment = state.getBoolean("attachment");
        }
        // Later activities may begin while files are still being read.
        if (swept) return;
        swept = true;
        remove(inbox);
        remove(new File(m.getCacheDir(), "outgoing"));
        Offered.sweep(m, camera);
    }

    static void remove(File f) {
        File[] children = f.listFiles();
        if (children != null) for (File child : children) remove(child);
        f.delete();
    }

    void save(Bundle state) {
        state.putParcelable("camera", camera);
        state.putBoolean("several", several);
        state.putBoolean("attachment", attachment);
    }

    private void say(String why) {
        main.runOnUiThread(() -> Toast.makeText(main, why, Toast.LENGTH_LONG).show());
    }

    private static final class Batch {
        final ArrayList<Uri> uris = new ArrayList<>();
        String text = "";
        InputContentInfo key;
        Uri photo;
        boolean picture, media, clipboard;
    }

    private void put(Batch b) {
        synchronized (waiting) {
            if (waiting.size() >= 4) {
                if (b.key != null) b.key.releasePermission();
                say("Still reading files.");
                return;
            }
            waiting.put(++next, b);
            if (ready) incoming(next, b.key != null);
        }
    }

    private static void listen() {
        synchronized (waiting) {
            ready = true;
            waiting.forEach((id, batch) -> incoming(id, batch.key != null));
        }
    }

    private static Batch take(int id) {
        synchronized (waiting) {
            return waiting.remove(id);
        }
    }

    /** Whoever waits for a choice learns that this activity can't give one any more. */
    void close() {
        if (picker != null) picker.offer(new Batch());
        picker = null;
    }

    private static void collect(Batch b, Intent i) {
        ClipData clip = i.getClipData();
        if (clip != null) {
            for (int j = 0; j < clip.getItemCount() && b.uris.size() <= MOST; j++) {
                Uri u = clip.getItemAt(j).getUri();
                if (u != null) b.uris.add(u);
            }
        }
        if (b.uris.isEmpty() && i.getData() != null) b.uris.add(i.getData());
    }

    void receive(Intent i) {
        if (i == null || !(Intent.ACTION_SEND.equals(i.getAction()) || Intent.ACTION_SEND_MULTIPLE.equals(i.getAction())))
            return;
        try {
            Batch b = new Batch();
            CharSequence text = i.getCharSequenceExtra(Intent.EXTRA_TEXT);
            if (text != null) b.text = text.toString();
            if (Intent.ACTION_SEND.equals(i.getAction())) {
                Uri stream = i.getParcelableExtra(Intent.EXTRA_STREAM);
                if (stream != null) b.uris.add(stream);
            } else {
                ArrayList<Uri> streams = i.getParcelableArrayListExtra(Intent.EXTRA_STREAM);
                if (streams != null && streams.size() <= MOST) b.uris.addAll(streams);
                else if (streams != null) throw new IllegalArgumentException();
            }
            if (b.uris.isEmpty()) collect(b, i);
            if (b.uris.isEmpty() && b.text.isEmpty() && i.getClipData() != null) {
                CharSequence s = i.getClipData().getItemAt(0).getText();
                if (s != null) b.text = s.toString();
            }
            if (b.uris.size() == 1) {
                String link = b.uris.get(0).toString();
                if (link.startsWith("https://") || link.startsWith("http://")) {
                    if (!b.text.contains(link)) b.text = b.text.isEmpty() ? link : b.text + "\n" + link;
                    b.uris.clear();
                }
            }
            if (b.text.length() > 65536 || b.uris.size() > MOST || b.text.isEmpty() && b.uris.isEmpty())
                throw new IllegalArgumentException();
            put(b);
        } catch (RuntimeException e) {
            say("Share text or up to 10 files.");
        }
    }

    boolean commit(InputContentInfo content, int flags) {
        try {
            if (!content.getDescription().hasMimeType("image/*")) return false;
            Batch b = new Batch();
            b.picture = true;
            b.uris.add(content.getContentUri());
            if ((flags & android.view.inputmethod.InputConnection.INPUT_CONTENT_GRANT_READ_URI_PERMISSION) != 0)
                content.requestPermission();
            b.key = content;
            put(b);
            return true;
        } catch (RuntimeException e) {
            return false;
        }
    }

    private void finish(Batch b) {
        if (picker != null) {
            picker.offer(b);
            picker = null;
        } else if (attachment && !b.uris.isEmpty()) {
            // The process died while another activity was on top. Ask where it belongs again.
            put(b);
        }
    }

    private Intent documents(boolean media) {
        Intent i = new Intent(Intent.ACTION_OPEN_DOCUMENT).addCategory(Intent.CATEGORY_OPENABLE)
                .setType("*/*").putExtra(Intent.EXTRA_ALLOW_MULTIPLE, several);
        if (media) i.putExtra(Intent.EXTRA_MIME_TYPES, new String[]{"image/*", "video/*"});
        return i;
    }

    void cameraPermission(boolean yes) {
        if (yes) launch(CAMERA);
        else result(CAMERA, Main.RESULT_CANCELED, null);
    }

    private void launch(int code) {
        boolean photos = code == PHOTOS && (Build.VERSION.SDK_INT >= 33
                || android.os.ext.SdkExtensions.getExtensionVersion(Build.VERSION_CODES.R) >= 2);
        try {
            Intent i;
            if (code == CAMERA) {
                // Android also requires the declared camera permission for the capture intent.
                if (main.checkSelfPermission(android.Manifest.permission.CAMERA) != android.content.pm.PackageManager.PERMISSION_GRANTED) {
                    main.requestPermissions(new String[]{android.Manifest.permission.CAMERA}, 46);
                    return;
                }
                camera = Offered.offer(main, null, "photo.jpg");
                i = new Intent(MediaStore.ACTION_IMAGE_CAPTURE).putExtra(MediaStore.EXTRA_OUTPUT, camera)
                        .addFlags(Intent.FLAG_GRANT_WRITE_URI_PERMISSION | Intent.FLAG_GRANT_READ_URI_PERMISSION);
                i.setClipData(ClipData.newRawUri("photo", camera));
            } else if (photos) {
                i = new Intent(MediaStore.ACTION_PICK_IMAGES);
                if (several) i.putExtra(MediaStore.EXTRA_PICK_IMAGES_MAX, MOST);
            } else {
                i = documents(code == PHOTOS);
            }
            main.startActivityForResult(i, code);
        } catch (Exception e) {
            if (photos) {
                try {
                    main.startActivityForResult(documents(true), code);
                    return;
                } catch (RuntimeException ignored) {}
            }
            result(code, Main.RESULT_CANCELED, null);
            say("No app could open this.");
        }
    }

    private Batch pick(int code) throws InterruptedException {
        ArrayBlockingQueue<Batch> answer = new ArrayBlockingQueue<>(1);
        main.runOnUiThread(() -> {
            if (picker != null || main.isFinishing()) {
                answer.offer(new Batch());
                return;
            }
            picker = answer;
            several = code != 0;
            attachment = code >= PHOTOS;
            launch(attachment ? code : DOCUMENT);
        });
        return answer.take();
    }

    void result(int code, int result, Intent i) {
        Batch b = new Batch();
        try {
            if (code == CAMERA && camera != null) {
                main.revokeUriPermission(camera, Intent.FLAG_GRANT_WRITE_URI_PERMISSION | Intent.FLAG_GRANT_READ_URI_PERMISSION);
                if (result == Main.RESULT_OK) {
                    b.photo = camera;
                    b.uris.add(camera);
                    b.picture = true;
                } else remove(Offered.file(main, camera).getParentFile());
                camera = null;
            } else if (result == Main.RESULT_OK && i != null && code != CAMERA) {
                collect(b, i);
                b.media = code == PHOTOS;
                if (b.uris.size() > (several ? MOST : 1)) throw new IllegalArgumentException();
            }
        } catch (Exception e) {
            b = new Batch();
            say("Choose up to 10 files.");
        }
        finish(b);
    }

    static String clean(String name) {
        if (name == null || name.length() > 255) return "file";
        String s = name.replaceAll("[\\p{Cc}\\p{Cf}\\\\/\"<>:|?*]", "_").replaceFirst("^[. ]+", "").trim();
        if (s.isEmpty() || s.getBytes(StandardCharsets.UTF_8).length > 220) return "file";
        return s;
    }

    private String name(Uri u) {
        try (Cursor c = main.getContentResolver().query(u, new String[]{OpenableColumns.DISPLAY_NAME}, null, null, null)) {
            if (c != null && c.moveToFirst()) return clean(c.getString(0));
        } catch (RuntimeException ignored) {}
        return "file";
    }

    private File copy(Batch b, Uri raw, File dir, long most) throws Exception {
        Uri u = Uri.parse(raw.toString());
        String host = u.getEncodedAuthority();
        if (!"content".equals(u.getScheme()) || host == null || !host.matches("[A-Za-z0-9._-]+"))
            throw new IOException();
        boolean own = host.equalsIgnoreCase(Offered.HOST);
        if (own && !(b.clipboard || u.equals(b.photo))) throw new IOException();
        ContentResolver resolver = main.getContentResolver();
        String kind = resolver.getType(u);
        if (kind == null || !kind.matches("[a-zA-Z0-9.+_-]+/[a-zA-Z0-9.+_-]+")) kind = "application/octet-stream";
        String label = name(u);
        File temp = new File(dir, "part");
        try (ParcelFileDescriptor fd = u.equals(b.photo)
                ? ParcelFileDescriptor.open(Offered.file(main, u), ParcelFileDescriptor.MODE_READ_ONLY)
                : resolver.openFileDescriptor(u, "r")) {
            if (fd == null || !own && Os.fstat(fd.getFileDescriptor()).st_uid == Process.myUid())
                throw new IOException();
            try (InputStream in = new ParcelFileDescriptor.AutoCloseInputStream(fd);
                    FileOutputStream out = new FileOutputStream(temp)) {
                byte[] buf = new byte[65536];
                long total = 0;
                for (int n; (n = in.read(buf)) != -1;) {
                    if ((total += n) > most) throw new IOException("size");
                    out.write(buf, 0, n);
                }
            }
        }
        String actual = Export.detect(temp);
        if (actual != null) kind = actual;
        if ((b.picture || b.media) && (actual == null ||
                !(kind.startsWith("image/") || b.media && kind.startsWith("video/")))) throw new IOException();
        if (actual == null && (kind.startsWith("image/") || kind.startsWith("video/"))) {
            // Unsupported media can still be attached as an ordinary document.
            kind = "application/octet-stream";
        }
        String ext = MimeTypeMap.getSingleton().getExtensionFromMimeType(kind);
        if (ext != null && !kind.equals("application/octet-stream") && ext.matches("[a-zA-Z0-9]+")
                && !Offered.type(label).equals(kind))
            label = clean(label + "." + ext);
        File file = new File(dir, label);
        if (!temp.renameTo(file)) throw new IOException();
        return file;
    }

    private byte[] readFiles(Batch b, long most) throws Exception {
        JSONArray paths = new JSONArray();
        ArrayList<File> dirs = new ArrayList<>();
        try {
            for (Uri u : b.uris) {
                File dir = new File(inbox, UUID.randomUUID().toString());
                if (!dir.mkdirs()) throw new IOException();
                dirs.add(dir);
                paths.put(copy(b, u, dir, most).getAbsolutePath());
            }
            return new JSONArray().put(b.text).put(paths).toString().getBytes(StandardCharsets.UTF_8);
        } catch (Exception e) {
            for (File dir : dirs) remove(dir);
            throw e;
        } finally {
            if (b.key != null) b.key.releasePermission();
            if (b.photo != null) {
                try { remove(Offered.file(main, b.photo).getParentFile()); } catch (IOException ignored) {}
            }
        }
    }

    byte[] asked(int what, String text, int a, int b, int c) {
        try {
            switch (what) {
                case 30: return readFiles(pick(a), a < PHOTOS ? 100L << 20 : limit);
                case 31: {
                    ClipData data = main.getSystemService(ClipboardManager.class).getPrimaryClip();
                    if (data == null || data.getItemCount() == 0) return null;
                    ClipData.Item item = data.getItemAt(0);
                    Batch clip = new Batch();
                    if (item.getUri() != null && data.getDescription().hasMimeType("image/*")) {
                        clip.uris.add(item.getUri());
                        clip.picture = clip.clipboard = true;
                    } else if (item.getText() != null) clip.text = item.getText().toString();
                    return readFiles(clip, limit);
                }
                case 32: return readFiles(take(a), limit);
                case 33: listen(); break;
                case 34: limit = ((long)b << 32) | (a & 0xffffffffL); break;
                default: return Export.asked(main, text, a, b, c);
            }
        } catch (Exception e) {
            say("size".equals(e.getMessage()) ? "This file is too large." : "Couldn't read this file.");
        }
        return null;
    }
}
