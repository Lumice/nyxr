package io.github.lumice.nyxr;

import android.Manifest;
import android.content.pm.PackageManager;
import android.media.AudioManager;

/** The parts of a call that belong to the activity. */
final class Calls {
    private static native void answer(long call, boolean granted);

    private final Main main;
    private final AudioManager audio;
    private long asking;

    Calls(Main main) {
        this.main = main;
        audio = main.getSystemService(AudioManager.class);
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
    }

    void active(boolean on) {
        audio.setMode(on ? AudioManager.MODE_IN_COMMUNICATION : AudioManager.MODE_NORMAL);
    }
}
