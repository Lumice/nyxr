package io.github.lumice.nyxr;

import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.ContentResolver;
import android.content.ContentValues;
import android.content.Intent;
import android.graphics.BitmapFactory;
import android.media.MediaExtractor;
import android.media.MediaFormat;
import android.media.MediaPlayer;
import android.net.Uri;
import android.os.Environment;
import android.provider.MediaStore;
import android.webkit.MimeTypeMap;
import android.widget.Toast;
import java.io.File;
import java.io.FileInputStream;
import java.io.IOException;
import java.io.OutputStream;
import java.nio.charset.StandardCharsets;
import java.util.concurrent.ConcurrentHashMap;

final class Export {
    private static final int SAVE = 0, SHARE = 1, COPY = 2, VIEW = 3, AUDIO = 4;
    private static final ConcurrentHashMap<Integer, MediaPlayer> players = new ConcurrentHashMap<>();

    /** Read the header only. Extensions alone are no reason to put a file in Pictures. */
    static String detect(File file) {
        BitmapFactory.Options opts = new BitmapFactory.Options();
        opts.inJustDecodeBounds = true;
        BitmapFactory.decodeFile(file.getPath(), opts);
        if (opts.outWidth > 0 && opts.outHeight > 0 && opts.outMimeType != null) return opts.outMimeType;
        MediaExtractor media = null;
        try (FileInputStream in = new FileInputStream(file)) {
            byte[] head = new byte[12];
            if (in.read(head) != head.length) return null;
            String h = new String(head, StandardCharsets.ISO_8859_1);
            boolean webm = h.startsWith("\u001a\u0045\u00df\u00a3");
            if (!webm && !h.startsWith("ftyp", 4) && !h.startsWith("OggS") && !h.startsWith("RIFF"))
                return null;
            in.getChannel().position(0);
            media = new MediaExtractor();
            media.setDataSource(in.getFD());
            boolean audio = false, video = false;
            for (int i = 0; i < media.getTrackCount(); i++) {
                String type = media.getTrackFormat(i).getString(MediaFormat.KEY_MIME);
                if (type == null) continue;
                audio |= type.startsWith("audio/");
                video |= type.startsWith("video/");
            }
            if (!audio && !video) return null;
            if (h.startsWith("ftyp", 4)) return video ? "video/mp4" : "audio/mp4";
            if (webm) return video ? "video/webm" : "audio/webm";
            if (h.startsWith("OggS")) return "audio/ogg";
            if (h.startsWith("RIFF")) return video ? "video/avi" : "audio/wav";
        } catch (IOException | RuntimeException ignored) {
        } finally {
            if (media != null) media.release();
        }
        return null;
    }

    private static void save(Main m, File file, String name, String kind, boolean picture) throws IOException {
        ContentResolver resolver = m.getContentResolver();
        String folder = (picture ? Environment.DIRECTORY_PICTURES : Environment.DIRECTORY_DOWNLOADS) + "/nyxr";
        Uri table = picture ? MediaStore.Images.Media.EXTERNAL_CONTENT_URI : MediaStore.Downloads.EXTERNAL_CONTENT_URI;
        ContentValues meta = new ContentValues();
        meta.put(MediaStore.MediaColumns.DISPLAY_NAME, name);
        meta.put(MediaStore.MediaColumns.MIME_TYPE, kind);
        meta.put(MediaStore.MediaColumns.RELATIVE_PATH, folder);
        meta.put(MediaStore.MediaColumns.IS_PENDING, 1);
        Uri item = resolver.insert(table, meta);
        if (item == null) throw new IOException();
        boolean published = false;
        try {
            try (FileInputStream in = new FileInputStream(file); OutputStream out = resolver.openOutputStream(item)) {
                if (out == null) throw new IOException();
                byte[] buf = new byte[65536];
                for (int n; (n = in.read(buf)) != -1;) out.write(buf, 0, n);
            }
            meta.clear();
            meta.put(MediaStore.MediaColumns.IS_PENDING, 0);
            if (resolver.update(item, meta, null, null) != 1) throw new IOException();
            published = true;
        } finally {
            if (!published) resolver.delete(item, null, null);
        }
        m.runOnUiThread(() -> Toast.makeText(m, "Saved to " + folder, Toast.LENGTH_SHORT).show());
    }

    private static void offer(Main m, Uri u, String kind, int action) {
        try {
            Intent i = new Intent();
            if (action == SHARE) i.setAction(Intent.ACTION_SEND).setType(kind).putExtra(Intent.EXTRA_STREAM, u);
            else i.setAction(Intent.ACTION_VIEW).setDataAndType(u, kind);
            i.setClipData(ClipData.newRawUri("nyxr", u));
            i.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION);
            m.startActivity(action == SHARE ? Intent.createChooser(i, null) : i);
        } catch (RuntimeException e) {
            Toast.makeText(m, "No app could open this file.", Toast.LENGTH_LONG).show();
        }
    }

    /** The Rust worker owns a player from prepare to release, even if a newer one starts. */
    private static byte[] audio(File file, int id, int command) throws IOException {
        MediaPlayer p;
        int result = 0;
        if (file != null) {
            p = new MediaPlayer();
            try (FileInputStream in = new FileInputStream(file)) {
                p.setDataSource(in.getFD());
                p.prepare();
                result = p.getDuration();
                if (result <= 0) throw new IOException();
                players.put(id, p);
            } catch (Exception e) {
                p.release();
                throw e;
            }
        } else if (command < 0) {
            p = players.remove(id);
            if (p != null) p.release();
        } else {
            p = players.get(id);
            if (p == null) throw new IOException();
            if (command > 0) {
                int seek = command / 10 - 1;
                if (seek >= 0) p.seekTo((long)seek * p.getDuration() / 10000, MediaPlayer.SEEK_CLOSEST);
                float rate = new float[]{1, 1.5f, 2, 0.75f}[command % 10 - 1];
                p.setPlaybackParams(p.getPlaybackParams().setSpeed(rate));
                p.start();
            }
            result = p.isPlaying() ? p.getCurrentPosition() : -1;
        }
        return Integer.toString(result).getBytes(StandardCharsets.UTF_8);
    }

    static byte[] asked(Main m, String text, int action, int id, int command) {
        try {
            int split = text.indexOf('\n');
            File file = split < 0 ? null : new File(text.substring(0, split));
            if (action == AUDIO) return audio(file, id, command);
            String name = Files.clean(text.substring(split + 1));
            String actual = detect(file);
            String kind = actual == null ? Offered.type(name) : actual;
            String ext = MimeTypeMap.getSingleton().getExtensionFromMimeType(kind);
            if (actual != null && ext != null && !kind.equals(Offered.type(name)))
                name = Files.clean(name + "." + ext);
            if (action == SAVE) {
                save(m, file, name, kind, actual != null && actual.startsWith("image/"));
            } else {
                Uri u = Offered.offer(m, file, name);
                if (action == COPY) {
                    ClipData data = ClipData.newUri(m.getContentResolver(), "nyxr", u);
                    m.getSystemService(ClipboardManager.class).setPrimaryClip(data);
                } else m.runOnUiThread(() -> offer(m, u, kind, action));
            }
            return new byte[0];
        } catch (Exception e) {
            return null;
        }
    }
}
