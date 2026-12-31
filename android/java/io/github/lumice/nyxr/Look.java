package io.github.lumice.nyxr;

import android.app.AlertDialog;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Context;
import android.text.Editable;
import android.text.Selection;
import android.view.Choreographer;
import android.view.HapticFeedbackConstants;
import android.view.View;
import android.widget.ScrollView;
import android.widget.TextView;

final class Look {
    static native void edges(int left, int right, float font);
    static native void frame();

    /** Commands on the keyboard's own toolbar. */
    static boolean edit(Context context, Editable text, int id) {
        if (id == android.R.id.selectAll) {
            Selection.selectAll(text);
            return true;
        }
        int a = Selection.getSelectionStart(text), b = Selection.getSelectionEnd(text);
        if (a < 0 || b < 0) {
            return false;
        }
        int start = Math.min(a, b), end = Math.max(a, b);
        ClipboardManager board = context.getSystemService(ClipboardManager.class);
        switch (id) {
            case android.R.id.copy:
            case android.R.id.cut:
                if (start == end) {
                    return false;
                }
                board.setPrimaryClip(ClipData.newPlainText("nyxr", text.subSequence(start, end).toString()));
                if (id == android.R.id.cut) {
                    text.delete(start, end);
                }
                return true;
            case android.R.id.paste:
            case android.R.id.pasteAsPlainText:
                ClipData clip = board.getPrimaryClip();
                if (clip == null || clip.getItemCount() == 0) {
                    return false;
                }
                CharSequence s = clip.getItemAt(0).coerceToText(context);
                if (s == null) {
                    return false;
                }
                text.replace(start, end, s.toString());
                Selection.setSelection(text, start + s.length());
                return true;
            default:
                return false;
        }
    }

    static void handle(Main main, int what, String text, int dark) {
        View decor = main.getWindow().getDecorView();
        switch (what) {
            case 60:
                Choreographer.getInstance().postFrameCallback(time -> frame());
                break;
            case 61:
                decor.performHapticFeedback(HapticFeedbackConstants.LONG_PRESS);
                break;
            case 62:
                AlertDialog.Builder builder = new AlertDialog.Builder(main,
                        dark != 0 ? android.R.style.Theme_Material_Dialog_Alert
                                  : android.R.style.Theme_Material_Light_Dialog_Alert);
                ScrollView scroll = new ScrollView(builder.getContext());
                TextView body = new TextView(builder.getContext());
                int pad = Math.round(20 * main.getResources().getDisplayMetrics().density);
                body.setPadding(pad, pad, pad, pad);
                body.setTextSize(17);
                body.setText(text);
                body.setTextIsSelectable(true);
                scroll.addView(body);
                builder.setView(scroll).setPositiveButton("Done", null).show();
                break;
        }
    }
}
