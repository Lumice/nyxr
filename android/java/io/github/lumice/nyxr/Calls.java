package io.github.lumice.nyxr;

import android.Manifest;
import android.content.pm.PackageManager;

/** The parts of a call that belong to the activity. */
final class Calls {
    private static native void answer(long call, boolean granted);

    private final Main main;
    final Routes routes;
    private long asking;
    private boolean active, asked;

    Calls(Main main) {
        this.main = main;
        routes = new Routes(main);
    }

    byte[] microphone(String call) {
        if (main.checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED) {
            return new byte[0];
        }
        main.runOnUiThread(() -> {
            boolean pending = asking != 0;
            asking = Long.parseLong(call);
            if (!pending) {
                main.requestPermissions(new String[]{Manifest.permission.RECORD_AUDIO}, 40);
            }
        });
        return null;
    }

    void result(int[] grants) {
        long call = asking;
        asking = 0;
        answer(call, grants.length > 0 && grants[0] == PackageManager.PERMISSION_GRANTED);
        notifications();
    }

    private void notifications() {
        if (active && !asked && asking == 0 && android.os.Build.VERSION.SDK_INT >= 33
                && main.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) {
            asked = true;
            main.requestPermissions(new String[]{Manifest.permission.POST_NOTIFICATIONS}, 41);
        }
    }

    void active(String name, int id, boolean muted) {
        active = id != 0;
        routes.active(active);
        CallService.update(main, name, id, muted);
        notifications();
    }
}
