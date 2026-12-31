package io.github.lumice.nyxr;

import android.Manifest;
import android.content.Context;
import android.content.pm.PackageManager;
import android.os.Handler;
import java.nio.charset.StandardCharsets;

/** Audio and the service belong to the session. Only permission prompts need an activity. */
final class Calls {
    private static native void answer(long call, boolean granted);

    private static volatile Context app;
    private static Routes routes;
    private static long asking;
    private static boolean pending;

    static void attach(Main main) {
        if (app == null) {
            Context c = main.getApplicationContext();
            routes = new Routes(c);
            app = c;
        }
        routes.volume(main);
    }

    static boolean ready() {
        return app != null;
    }

    static byte[] asked(int what, byte[] data, int a, int b) {
        Context c = app;
        if (c == null) return null;
        if (what == 44) return Cameras.list(c);
        if (what == 45) return Cameras.permission(c);
        if (what == 42) return routes.devices();
        String text = new String(data, StandardCharsets.UTF_8);
        if (what == 40 && c.checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED)
            return new byte[0];
        new Handler(c.getMainLooper()).post(() -> {
            switch (what) {
                case 40:
                    Main m = Main.main;
                    long no = Long.parseLong(text);
                    if (m == null || m.isFinishing()) {
                        answer(no, false);
                    } else if (!pending) {
                        pending = true;
                        asking = no;
                        m.requestPermissions(new String[]{Manifest.permission.RECORD_AUDIO}, 40);
                    }
                    break;
                case 41:
                    routes.active(a != 0);
                    CallService.update(c, text, a, b != 0);
                    break;
                case 47:
                    Projection.request(a, b != 0);
                    break;
                case 46:
                    Cameras.change(text, a, b != 0);
                    break;
                case 43:
                    routes.select(a);
                    break;
                default:
            }
        });
        return null;
    }

    static void result(int[] grants) {
        pending = false;
        answer(asking, grants.length > 0 && grants[0] == PackageManager.PERMISSION_GRANTED);
    }
}
