package io.github.lumice.nyxr;

import android.app.NativeActivity;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Context;
import android.content.Intent;
import android.graphics.Insets;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.text.Editable;
import android.text.InputType;
import android.text.Selection;
import android.text.SpannableStringBuilder;
import android.view.KeyEvent;
import android.view.View;
import android.view.WindowInsets;
import android.view.WindowInsetsController;
import android.view.WindowManager;
import android.view.inputmethod.BaseInputConnection;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputConnection;
import android.view.inputmethod.InputMethodManager;
import android.widget.FrameLayout;
import android.widget.Toast;
import java.nio.charset.StandardCharsets;

/** What nyxr can only do from Java: the keyboard, the clipboard, links and the system's bars. */
public final class Main extends NativeActivity {
    static {
        System.loadLibrary("nyxr");
        hello();
    }

    private static native void hello();
    static native boolean reply(byte[] home, byte[] key, byte[] text);
    static native void covers(int top, int foot, boolean keys);
    static native void enter();
    static native void field(byte[] text, int at, int from, int count);

    static volatile Main main;
    private Field field;
    private Files files;
    private int top = -1, foot = -1;
    private boolean keys;

    @Override
    protected void onCreate(Bundle state) {
        files = new Files(this, state);
        main = this;
        Alerts.create(this);
        Calls.attach(this);
        super.onCreate(state);
        if (state == null) Alerts.open(getIntent());
        if (state == null && (getIntent().getFlags() & Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY) == 0)
            files.receive(getIntent());
        getWindow().setSoftInputMode(WindowManager.LayoutParams.SOFT_INPUT_ADJUST_RESIZE
                | WindowManager.LayoutParams.SOFT_INPUT_STATE_ALWAYS_HIDDEN);
        getWindow().setDecorFitsSystemWindows(false);
        getWindow().setStatusBarColor(0);
        getWindow().setNavigationBarColor(0);
        getWindow().setNavigationBarContrastEnforced(false);
        field = new Field(this);
        addContentView(field, new FrameLayout.LayoutParams(1, 1));
        getWindow().getDecorView().setOnApplyWindowInsetsListener((v, all) -> {
            int bars = WindowInsets.Type.systemBars() | WindowInsets.Type.displayCutout();
            Insets a = all.getInsets(bars), b = all.getInsets(WindowInsets.Type.ime());
            Look.edges(a.left, a.right, getResources().getConfiguration().fontScale);
            top = a.top;
            foot = Math.max(a.bottom, b.bottom);
            keys = all.isVisible(WindowInsets.Type.ime());
            covers(top, foot, keys);
            return WindowInsets.CONSUMED;
        });
    }

    @Override protected void onNewIntent(Intent i) {
        super.onNewIntent(i);
        Alerts.open(i);
        files.receive(i);
    }

    @Override protected void onSaveInstanceState(Bundle state) {
        super.onSaveInstanceState(state);
        files.save(state);
    }

    @Override protected void onActivityResult(int code, int result, Intent i) {
        if (code >= 30 && code <= 32) files.result(code, result, i);
        else if (code == 47) Projection.result(this, result, i);
        else super.onActivityResult(code, result, i);
    }

    @Override
    public void onConfigurationChanged(android.content.res.Configuration config) {
        super.onConfigurationChanged(config);
        getWindow().getDecorView().requestApplyInsets();
    }

    @Override
    protected void onDestroy() {
        if (main == this) main = null;
        files.close();
        super.onDestroy();
    }

    @Override public void onRequestPermissionsResult(int code, String[] permissions, int[] grants) {
        boolean yes = grants.length > 0 && grants[0] == android.content.pm.PackageManager.PERMISSION_GRANTED;
        if (code == 40) Calls.result(grants);
        else if (code == 45) Cameras.allowed(yes);
        else if (code == 46) files.cameraPermission(yes);
        else super.onRequestPermissionsResult(code, permissions, grants);
    }

    /** Called by Rust, from any of its threads. The numbers are those of `Ask` in android.rs. */
    static byte[] asked(int what, byte[] data, int a, int b, int c) {
        if (what >= 20 && what < 30) return Alerts.asked(what, data, a, b, c);
        if (what >= 40 && what <= 59) return Calls.asked(what, data, a, b);
        Main m = main;
        if (m == null) {
            return null;
        }
        String text = new String(data, StandardCharsets.UTF_8);
        if (what >= 30 && what <= 39) return m.files.asked(what, text, a, b, c);
        switch (what) {
            case 3:
                return m.clipboard();
            case 9:
                if (a == 1) {
                    m.runOnUiThread(() -> {
                        if (m.top >= 0) {
                            m.getWindow().getDecorView().requestApplyInsets();
                            covers(m.top, m.foot, m.keys);
                        }
                    });
                }
                return (Build.VERSION.RELEASE + ", " + Build.MODEL).getBytes(StandardCharsets.UTF_8);
            default:
                m.runOnUiThread(() -> m.doIt(what, text, a, b, c));
                return null;
        }
    }

    private void doIt(int what, String text, int a, int b, int c) {
        switch (what) {
            case 1:
                try {
                    startActivity(new Intent(Intent.ACTION_VIEW, Uri.parse(text)));
                } catch (RuntimeException e) {
                    Toast.makeText(this, "Nothing here opens links.", Toast.LENGTH_LONG).show();
                }
                break;
            case 2:
                board().setPrimaryClip(ClipData.newPlainText("nyxr", text));
                break;
            case 4:
                field.show(a != 0, b != 0, c != 0);
                break;
            case 5:
                field.put(text, a, b, c);
                break;
            case 6:
                int light = WindowInsetsController.APPEARANCE_LIGHT_STATUS_BARS
                        | WindowInsetsController.APPEARANCE_LIGHT_NAVIGATION_BARS;
                int icons = (a != 0 ? 0 : WindowInsetsController.APPEARANCE_LIGHT_STATUS_BARS)
                        | (b != 0 ? 0 : WindowInsetsController.APPEARANCE_LIGHT_NAVIGATION_BARS);
                getWindow().getInsetsController().setSystemBarsAppearance(icons, light);
                break;
            case 60: case 61: case 62:
                Look.handle(this, what, text, a);
                break;
            case 7:
                moveTaskToBack(true);
                break;
            case 8:
                Toast.makeText(this, text, Toast.LENGTH_LONG).show();
                break;
            default:
        }
    }

    private ClipboardManager board() {
        return (ClipboardManager) getSystemService(Context.CLIPBOARD_SERVICE);
    }

    private byte[] clipboard() {
        ClipData d = board().getPrimaryClip();
        if (d == null || d.getItemCount() == 0) {
            return null;
        }
        CharSequence s = d.getItemAt(0).getText();
        return s == null ? null : s.toString().getBytes(StandardCharsets.UTF_8);
    }

    /**
     * Nothing to see: what the keyboard writes to. It holds a copy of the field that nyxr
     * draws, so that the keyboard can correct and replace words as in any other field.
     */
    private static final class Field extends View {
        private final SpannableStringBuilder text = new SpannableStringBuilder();
        private boolean words = true, lines;
        /** Counts what the keyboard changed, to know when an answer is out of date. */
        private int count;
        private String told = "";
        private int at, from;

        Field(Context c) {
            super(c);
            setFocusable(true);
            setFocusableInTouchMode(true);
            setDefaultFocusHighlightEnabled(false);
        }

        private InputMethodManager keyboard() {
            return (InputMethodManager) getContext().getSystemService(Context.INPUT_METHOD_SERVICE);
        }

        void show(boolean on, boolean words, boolean lines) {
            this.words = words;
            this.lines = lines;
            if (on) {
                requestFocus();
                keyboard().restartInput(this);
                keyboard().showSoftInput(this, 0);
            } else {
                keyboard().hideSoftInputFromWindow(getWindowToken(), 0);
            }
        }

        /** nyxr changed the field, or the person moved the cursor there. */
        void put(String s, int at, int from, int count) {
            if (count != this.count) {
                return;
            }
            boolean other = !s.contentEquals(text);
            if (other) {
                text.clearSpans();
                text.replace(0, text.length(), s);
            }
            Selection.setSelection(text, Math.min(from, s.length()), Math.min(at, s.length()));
            told = s;
            this.at = at;
            this.from = from;
            if (other) {
                keyboard().restartInput(this);
            } else {
                BaseInputConnection.removeComposingSpans(text);
                select();
            }
        }

        private void select() {
            int a = Selection.getSelectionStart(text), b = Selection.getSelectionEnd(text);
            keyboard().updateSelection(this, Math.min(a, b), Math.max(a, b),
                    BaseInputConnection.getComposingSpanStart(text), BaseInputConnection.getComposingSpanEnd(text));
        }

        private void changed() {
            String s = text.toString();
            int to = Math.max(0, Selection.getSelectionEnd(text)), start = Math.max(0, Selection.getSelectionStart(text));
            if (!s.equals(told) || to != at || start != from) {
                told = s;
                at = to;
                from = start;
                field(s.getBytes(StandardCharsets.UTF_8), at, from, ++count);
            }
            select();
        }

        /** Of a keyboard with real keys. */
        @Override
        public boolean onKeyDown(int key, KeyEvent e) {
            if (key != KeyEvent.KEYCODE_ENTER) {
                return super.onKeyDown(key, e);
            }
            enter();
            return true;
        }

        @Override
        public boolean onCheckIsTextEditor() {
            return true;
        }

        @Override
        public InputConnection onCreateInputConnection(EditorInfo e) {
            e.imeOptions = (lines ? EditorInfo.IME_FLAG_NO_ENTER_ACTION : EditorInfo.IME_ACTION_DONE)
                    | EditorInfo.IME_FLAG_NO_FULLSCREEN | EditorInfo.IME_FLAG_NO_EXTRACT_UI;
            e.inputType = words
                    ? InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_FLAG_CAP_SENTENCES | InputType.TYPE_TEXT_FLAG_AUTO_CORRECT
                    : InputType.TYPE_NULL;
            if (words && lines) {
                e.inputType |= InputType.TYPE_TEXT_FLAG_MULTI_LINE;
                e.contentMimeTypes = new String[]{"image/*"};
            }
            e.initialSelStart = Math.max(0, Selection.getSelectionStart(text));
            e.initialSelEnd = Math.max(0, Selection.getSelectionEnd(text));
            e.setInitialSurroundingText(text);
            return new BaseInputConnection(this, words) {
                private int deep;

                @Override
                public boolean commitContent(android.view.inputmethod.InputContentInfo content, int flags, Bundle opts) {
                    return words && lines && main.files.commit(content, flags);
                }

                @Override
                public Editable getEditable() {
                    return words ? text : super.getEditable();
                }

                @Override
                public boolean beginBatchEdit() {
                    deep++;
                    return true;
                }

                @Override
                public boolean endBatchEdit() {
                    deep = Math.max(0, deep - 1);
                    return done(true) && deep > 0;
                }

                private boolean done(boolean result) {
                    if (deep == 0 && words) {
                        changed();
                    }
                    return result;
                }

                @Override
                public boolean commitText(CharSequence s, int to) {
                    return done(super.commitText(s, to));
                }

                @Override
                public boolean setComposingText(CharSequence s, int to) {
                    return done(super.setComposingText(s, to));
                }

                @Override
                public boolean setComposingRegion(int a, int b) {
                    return done(super.setComposingRegion(a, b));
                }

                @Override
                public boolean finishComposingText() {
                    return done(super.finishComposingText());
                }

                @Override
                public boolean deleteSurroundingText(int a, int b) {
                    return done(super.deleteSurroundingText(a, b));
                }

                @Override
                public boolean deleteSurroundingTextInCodePoints(int a, int b) {
                    return done(super.deleteSurroundingTextInCodePoints(a, b));
                }

                @Override
                public boolean setSelection(int a, int b) {
                    return done(super.setSelection(a, b));
                }

                @Override
                public boolean performContextMenuAction(int id) {
                    return words && done(Look.edit(getContext(), text, id));
                }

                @Override
                public boolean performEditorAction(int what) {
                    enter();
                    return true;
                }
            };
        }
    }
}
