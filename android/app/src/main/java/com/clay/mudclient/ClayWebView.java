package com.clay.mudclient;

import android.content.Context;
import android.provider.Settings;
import android.text.InputType;
import android.util.AttributeSet;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputConnection;
import android.view.inputmethod.InputMethodInfo;
import android.view.inputmethod.InputMethodManager;
import android.view.inputmethod.InputMethodSubtype;
import android.webkit.WebView;

import java.util.Locale;

/**
 * The app's WebView, with one addition: while a live shell world is current, the soft
 * keyboard is told this is a field it must not compose in (a visible-password field with
 * no suggestions, as Termux does), so it hands each letter over as it is typed and the
 * page sends it straight to the shell. Otherwise a keyboard like Gboard builds a whole
 * word in the input box and commits it only at a space. app.js turns it on and off
 * (AndroidInterface.setShellKeyboard, from setShellInputMode).
 *
 * And with a hardware keyboard attached, the soft keyboard's app is told the field only takes
 * keys (keysOnly), so typing doesn't bring it up.
 */
public class ClayWebView extends WebView {
    private boolean charInput = false;
    private boolean hardwareKeyboard = false;

    public ClayWebView(Context context) {
        super(context);
    }

    public ClayWebView(Context context, AttributeSet attrs) {
        super(context, attrs);
    }

    public ClayWebView(Context context, AttributeSet attrs, int defStyleAttr) {
        super(context, attrs, defStyleAttr);
    }

    @Override
    public InputConnection onCreateInputConnection(EditorInfo outAttrs) {
        InputConnection ic = super.onCreateInputConnection(outAttrs);
        if (ic == null) return null;
        if (hardwareKeyboard && !typesByComposing(getContext())) {
            keysOnly(outAttrs);
        } else if (charInput) {
            outAttrs.inputType = InputType.TYPE_CLASS_TEXT
                | InputType.TYPE_TEXT_VARIATION_VISIBLE_PASSWORD
                | InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS;
            outAttrs.imeOptions |= EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING;
        }
        return ic;
    }

    /** The field takes keys and nothing else (TYPE_NULL). Gboard puts itself up at the first
     *  letter typed on a hardware keyboard, whatever the page or the window says, where
     *  Android's "show on-screen keyboard" setting is on (emulator 2026-12-26); this
     *  stops it; a no-suggestions or visible-password field didn't. */
    static void keysOnly(EditorInfo outAttrs) {
        outAttrs.inputType = InputType.TYPE_NULL;
    }

    /** The keyboard's app has a language enabled whose letters it makes out of the keys, a
     *  hardware keyboard's too, showing its choices as it goes: it must be left to do so. Any
     *  enabled one, not the one in use: switching between two doesn't ask for the field again. */
    static boolean typesByComposing(Context context) {
        InputMethodManager imm =
            (InputMethodManager) context.getSystemService(Context.INPUT_METHOD_SERVICE);
        if (imm == null) return false;
        // By name: null, "the one in use" by Android's documentation, gave an empty list
        // (Android 16).
        String current = Settings.Secure.getString(context.getContentResolver(), Settings.Secure.DEFAULT_INPUT_METHOD);
        for (InputMethodInfo app : imm.getEnabledInputMethodList()) {
            if (!app.getId().equals(current)) continue;
            for (InputMethodSubtype st : imm.getEnabledInputMethodSubtypeList(app, true)) {
                String tag = st.getLanguageTag();
                if (tag.isEmpty()) tag = st.getLocale().replace('_', '-');
                switch (Locale.forLanguageTag(tag).getLanguage()) {
                    case "zh": case "yue": case "ja": case "ko": case "vi":
                        return true;
                    default:
                }
            }
        }
        return false;
    }

    /** A hardware keyboard came or went; the keyboard's app hears of it at once. UI thread. */
    public void setHardwareKeyboard(boolean attached) {
        if (hardwareKeyboard == attached) return;
        hardwareKeyboard = attached;
        restartInput();
    }

    /** Letter-at-a-time typing on or off; the keyboard picks it up at once. UI thread. */
    public void setCharInput(boolean on) {
        if (charInput == on) return;
        charInput = on;
        restartInput();
    }

    private void restartInput() {
        InputMethodManager imm =
            (InputMethodManager) getContext().getSystemService(Context.INPUT_METHOD_SERVICE);
        if (imm != null) imm.restartInput(this);
    }
}
