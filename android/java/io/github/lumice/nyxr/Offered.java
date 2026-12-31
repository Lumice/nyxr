package io.github.lumice.nyxr;

import android.content.ContentProvider;
import android.content.ContentValues;
import android.content.Context;
import android.database.Cursor;
import android.database.MatrixCursor;
import android.net.Uri;
import android.os.ParcelFileDescriptor;
import android.provider.OpenableColumns;
import android.webkit.MimeTypeMap;
import java.io.File;
import java.io.FileNotFoundException;
import java.io.IOException;
import java.util.List;
import java.util.Locale;
import java.util.UUID;

/** A grant is for a single random address. A camera gets a separate, write-only address. */
public final class Offered extends ContentProvider {
    static final String HOST = "io.github.lumice.nyxr.offered";

    @Override public boolean onCreate() { return true; }

    private static File root(Context c) { return new File(c.getCacheDir(), "offered"); }

    static Uri offer(Context c, File from, String name) throws IOException {
        boolean camera = from == null;
        File dir = new File(root(c), (camera ? "take-" : "give-") + UUID.randomUUID());
        File f = new File(dir, name);
        if (!dir.mkdirs() || !(camera ? f.createNewFile() : from.renameTo(f))) {
            dir.delete();
            throw new IOException();
        }
        return new Uri.Builder().scheme("content").authority(HOST).appendPath(dir.getName()).appendPath(name).build();
    }

    static File file(Context c, Uri uri) throws FileNotFoundException {
        List<String> p = uri.getPathSegments();
        if (!HOST.equals(uri.getAuthority()) || p.size() != 2 || !p.get(0).matches("(give|take)-[a-f0-9-]{36}")
                || !p.get(1).equals(Files.clean(p.get(1)))) throw new FileNotFoundException();
        File dir = new File(root(c), p.get(0));
        File file = new File(dir, p.get(1));
        if (!file.isFile()) throw new FileNotFoundException();
        return file;
    }

    static void sweep(Context c, Uri camera) {
        File[] dirs = root(c).listFiles();
        if (dirs == null) return;
        for (File dir : dirs) {
            if (camera != null && dir.getName().equals(camera.getPathSegments().get(0))) continue;
            if (dir.getName().startsWith("take-") || System.currentTimeMillis() - dir.lastModified() > 86400000L)
                Files.remove(dir);
        }
    }

    static String type(String name) {
        String suffix = name.substring(name.lastIndexOf('.') + 1).toLowerCase(Locale.ROOT);
        String t = MimeTypeMap.getSingleton().getMimeTypeFromExtension(suffix);
        return t == null ? "application/octet-stream" : t;
    }

    @Override public String getType(Uri uri) {
        try {
            return type(file(getContext(), uri).getName());
        } catch (FileNotFoundException e) {
            return null;
        }
    }

    @Override public ParcelFileDescriptor openFile(Uri uri, String mode) throws FileNotFoundException {
        File f = file(getContext(), uri);
        boolean camera = f.getParentFile().getName().startsWith("take-");
        if (camera && (mode.equals("w") || mode.equals("wt") || mode.equals("rw") || mode.equals("rwt")))
            return ParcelFileDescriptor.open(f, ParcelFileDescriptor.MODE_WRITE_ONLY | ParcelFileDescriptor.MODE_TRUNCATE);
        if (!camera && mode.equals("r")) return ParcelFileDescriptor.open(f, ParcelFileDescriptor.MODE_READ_ONLY);
        throw new FileNotFoundException();
    }

    @Override public Cursor query(Uri uri, String[] columns, String selection, String[] args, String order) {
        try {
            File f = file(getContext(), uri);
            if (columns == null) columns = new String[] {OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE};
            MatrixCursor out = new MatrixCursor(columns, 1);
            MatrixCursor.RowBuilder row = out.newRow();
            for (String column : columns) {
                if (OpenableColumns.DISPLAY_NAME.equals(column)) row.add(f.getName());
                else if (OpenableColumns.SIZE.equals(column)) row.add(f.length());
                else row.add(null);
            }
            return out;
        } catch (FileNotFoundException e) {
            return null;
        }
    }

    @Override public Uri insert(Uri u, ContentValues v) { throw new UnsupportedOperationException(); }
    @Override public int update(Uri u, ContentValues v, String s, String[] a) { throw new UnsupportedOperationException(); }
    @Override public int delete(Uri u, String s, String[] a) { throw new UnsupportedOperationException(); }
}
