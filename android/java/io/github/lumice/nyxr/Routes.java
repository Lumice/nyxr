package io.github.lumice.nyxr;

import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.media.AudioAttributes;
import android.media.AudioDeviceCallback;
import android.media.AudioDeviceInfo;
import android.media.AudioFocusRequest;
import android.media.AudioManager;
import android.os.Build;
import android.os.PowerManager;
import android.widget.Toast;
import java.nio.charset.StandardCharsets;
import java.util.Arrays;
import java.util.List;

import static android.media.AudioDeviceInfo.*;
import static android.media.AudioManager.*;

/** Android routes both ends of a call together. The device numbers last only until unplugged. */
@SuppressWarnings("deprecation")
final class Routes extends AudioDeviceCallback {
    private static native void focus(boolean have);
    private static native void changed(int selected);

    private final Context main;
    private final AudioManager audio;
    private final AudioFocusRequest request;
    private final PowerManager.WakeLock near;
    private final Modern modern;
    private boolean active, listening, sco;

    private final BroadcastReceiver headset = new BroadcastReceiver() {
        @Override public void onReceive(Context context, Intent intent) {
            if (!active || !sco || isInitialStickyBroadcast()) return;
            int state = intent.getIntExtra(EXTRA_SCO_AUDIO_STATE, SCO_AUDIO_STATE_ERROR);
            if (state == SCO_AUDIO_STATE_DISCONNECTED || state == SCO_AUDIO_STATE_ERROR) select(0);
            else update();
        }
    };

    Routes(Context main) {
        this.main = main;
        audio = main.getSystemService(AudioManager.class);
        modern = Build.VERSION.SDK_INT >= 31 ? new Modern() : null;
        PowerManager power = main.getSystemService(PowerManager.class);
        int level = PowerManager.PROXIMITY_SCREEN_OFF_WAKE_LOCK;
        near = power.isWakeLockLevelSupported(level) ? power.newWakeLock(level, "nyxr:ear") : null;
        AudioAttributes attrs = new AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_VOICE_COMMUNICATION)
                .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH).build();
        request = new AudioFocusRequest.Builder(AUDIOFOCUS_GAIN)
                .setAudioAttributes(attrs).setAcceptsDelayedFocusGain(true).setWillPauseWhenDucked(true)
                .setOnAudioFocusChangeListener(change -> {
                    if (active) listen(change == AUDIOFOCUS_GAIN);
                }).build();
    }

    private void listen(boolean have) {
        listening = have;
        focus(have);
        update();
    }

    void volume(Main m) {
        if (m != null) m.setVolumeControlStream(active ? STREAM_VOICE_CALL : USE_DEFAULT_STREAM_TYPE);
    }

    void active(boolean on) {
        if (active == on) return;
        active = on;
        if (on) {
            volume(Main.main);
            audio.setMode(MODE_IN_COMMUNICATION);
            audio.registerAudioDeviceCallback(this, null);
            if (modern != null) modern.watch(true);
            else main.registerReceiver(headset, new IntentFilter(ACTION_SCO_AUDIO_STATE_UPDATED));
            listen(audio.requestAudioFocus(request) == AUDIOFOCUS_REQUEST_GRANTED);
        } else {
            audio.unregisterAudioDeviceCallback(this);
            if (modern != null) modern.watch(false);
            else main.unregisterReceiver(headset);
            select(0);
            audio.abandonAudioFocusRequest(request);
            audio.setMode(MODE_NORMAL);
            volume(Main.main);
            listen(true);
        }
    }

    private List<AudioDeviceInfo> available() {
        return modern != null ? audio.getAvailableCommunicationDevices()
                : Arrays.asList(audio.getDevices(GET_DEVICES_OUTPUTS));
    }

    private static String name(AudioDeviceInfo d) {
        switch (d.getType()) {
            case TYPE_BUILTIN_EARPIECE: return "Earpiece";
            case TYPE_BUILTIN_SPEAKER: return "Speaker";
            case TYPE_WIRED_HEADSET:
            case TYPE_WIRED_HEADPHONES: return "Wired headset";
            case TYPE_USB_DEVICE:
            case TYPE_USB_HEADSET: return "USB headset";
            case TYPE_BLUETOOTH_SCO:
            case TYPE_BLE_HEADSET:
            case TYPE_BLE_SPEAKER:
            case TYPE_HEARING_AID: return "Bluetooth";
            default: return null;
        }
    }

    byte[] devices() {
        StringBuilder list = new StringBuilder();
        for (AudioDeviceInfo d : available()) {
            String name = name(d);
            if (name == null) continue;
            if (modern == null && (d.getType() == TYPE_HEARING_AID
                    || d.getType() == TYPE_BUILTIN_EARPIECE && wired())) continue;
            list.append(d.getId()).append(' ').append(name).append('\n');
        }
        return list.toString().getBytes(StandardCharsets.UTF_8);
    }

    private boolean wired() {
        for (AudioDeviceInfo d : available()) {
            int t = d.getType();
            if (t == TYPE_WIRED_HEADSET || t == TYPE_WIRED_HEADPHONES || t == TYPE_USB_HEADSET || t == TYPE_USB_DEVICE)
                return true;
        }
        return false;
    }

    void select(int id) {
        if (!active && id != 0) return;
        AudioDeviceInfo pick = null;
        for (AudioDeviceInfo d : available()) if (d.getId() == id) pick = d;
        boolean ok = id == 0 || pick != null;
        if (modern != null) {
            if (id == 0) audio.clearCommunicationDevice();
            else if (pick != null) ok = audio.setCommunicationDevice(pick);
        } else if (ok) {
            int type = pick == null ? 0 : pick.getType();
            if (sco && type != TYPE_BLUETOOTH_SCO) {
                audio.setBluetoothScoOn(false);
                audio.stopBluetoothSco();
                sco = false;
            }
            audio.setSpeakerphoneOn(type == TYPE_BUILTIN_SPEAKER);
            if (!sco && type == TYPE_BLUETOOTH_SCO) {
                audio.startBluetoothSco();
                audio.setBluetoothScoOn(true);
                sco = true;
            }
        }
        if (!ok) Toast.makeText(main, "That device isn't available.", Toast.LENGTH_SHORT).show();
        if (active && !listening) listen(audio.requestAudioFocus(request) == AUDIOFOCUS_REQUEST_GRANTED);
        update();
    }

    private void update() {
        AudioDeviceInfo current = null;
        if (active && modern != null) current = audio.getCommunicationDevice();
        if (active && modern == null) {
            int type = audio.isSpeakerphoneOn() ? TYPE_BUILTIN_SPEAKER
                    : audio.isBluetoothScoOn() ? TYPE_BLUETOOTH_SCO : wired() ? 0 : TYPE_BUILTIN_EARPIECE;
            for (AudioDeviceInfo d : available()) {
                int t = d.getType();
                if (type == t || type == 0 && (t == TYPE_WIRED_HEADSET || t == TYPE_WIRED_HEADPHONES
                        || t == TYPE_USB_HEADSET || t == TYPE_USB_DEVICE)) current = d;
            }
        }
        if (near != null) {
            boolean ear = listening && current != null && current.getType() == TYPE_BUILTIN_EARPIECE;
            if (ear && !near.isHeld()) near.acquire();
            if (!ear && near.isHeld()) near.release();
        }
        changed(current == null ? 0 : current.getId());
    }

    @Override public void onAudioDevicesAdded(AudioDeviceInfo[] added) {
        if (active) update();
    }

    @Override public void onAudioDevicesRemoved(AudioDeviceInfo[] removed) {
        if (!active) return;
        if (sco) {
            for (AudioDeviceInfo d : removed) {
                if (d.getType() == TYPE_BLUETOOTH_SCO) {
                    select(0);
                    return;
                }
            }
        }
        update();
    }

    private final class Modern implements AudioManager.OnCommunicationDeviceChangedListener {
        void watch(boolean on) {
            if (on) audio.addOnCommunicationDeviceChangedListener(main.getMainExecutor(), this);
            else audio.removeOnCommunicationDeviceChangedListener(this);
        }

        @Override public void onCommunicationDeviceChanged(AudioDeviceInfo device) {
            if (active) update();
        }
    }
}
