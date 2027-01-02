package com.clay.mudclient;

import org.json.JSONException;
import org.json.JSONObject;

import java.security.GeneralSecurityException;

/**
 * The login tied to the server's certificate for the page, which can't see the certificate:
 * src/hostlogin.rs in Java, step for step (what each frame is for is said there), over
 * {@link Login2}. One per connection; {@link NativeWebSocket} passes every message through
 * it.
 */
final class HostLogin {
    /** What becomes of a message. */
    static final class Pass {
        static final Pass DROP = new Pass(null, false);
        /** Goes on, or null: nothing does. */
        final String text;
        /** The text is for the page, and the connection is to be closed. */
        final boolean stop;

        private Pass(String text, boolean stop) {
            this.text = text;
            this.stop = stop;
        }
    }

    /** The certificate this connection showed; pins it once the server has proved itself. */
    private final CertPinning.Seen seen;
    /** No TLS: this phone's own server, or the SSH tunnel's local end. */
    private final boolean local;
    private String challenge = "";
    private String salt;
    private Login2 sent;
    private volatile boolean done;

    HostLogin(CertPinning.Seen seen, boolean local) {
        this.seen = seen;
        this.local = local;
    }

    private boolean unknown() {
        return !seen.known && !local;
    }

    private String binding() {
        return seen.fingerprint == null ? Login2.PLAIN : seen.fingerprint;
    }

    synchronized Pass fromServer(String text) {
        if (done) return new Pass(text, false);
        JSONObject msg;
        try {
            msg = new JSONObject(text);
        } catch (JSONException e) {
            return unknown() ? Pass.DROP : new Pass(text, false);
        }
        try {
            switch (msg.optString("type")) {
                case "ServerHello":
                    challenge = msg.optString("challenge");
                    JSONObject offer = msg.optJSONObject("login2");
                    salt = offer == null || offer.isNull("salt") ? null : offer.optString("salt");
                    msg.put("host_login", salt != null ? "new" : unknown() ? "ask" : "old");
                    msg.put("host_cert", unknown() ? new JSONObject().put("host", seen.hostPort).put("fingerprint", seen.fingerprint).put("why", ASK) : JSONObject.NULL);
                    return new Pass(msg.toString(), false);
                case "AuthResponse":
                    return answered(msg, text);
                default:
                    return unknown() ? Pass.DROP : new Pass(text, false);
            }
        } catch (JSONException e) {
            return Pass.DROP;
        }
    }

    /** login2.rs `verdict`. */
    private Pass answered(JSONObject msg, String text) throws JSONException {
        String proof = msg.isNull("login2_proof") ? null : msg.optString("login2_proof");
        if (!msg.optBoolean("success")) {
            String error = msg.isNull("error") || msg.optString("error").isEmpty() ? "The server refused the login." : msg.optString("error");
            if (unknown()) {
                error = error.replaceAll("\\.+$", "") + ". This is the first connection to " + seen.hostPort + ": either the password or key is wrong, or someone is intercepting it."
                    + " The certificate's fingerprint is " + seen.fingerprint + ".";
            }
            return new Pass(msg.put("error", error).toString(), false);
        }
        if (sent != null && !"".equals(proof)) {
            if (!sent.serverProved(proof)) return stop(NO_PROOF);
        } else if (unknown()) {
            return Pass.DROP; // let in by address, by a server this phone doesn't know
        }
        seen.trust();
        done = true;
        return new Pass(text, false);
    }

    /** Takes a second or so for a password's login: never on the UI thread. */
    Pass fromPage(String text) {
        boolean mayLogIn = !done && text.contains("\"AuthRequest\"");
        if (!mayLogIn && !isOwn(text)) return new Pass(text, false);
        JSONObject msg;
        try {
            msg = new JSONObject(text);
        } catch (JSONException e) {
            return new Pass(text, false);
        }
        switch (msg.optString("type")) {
            case "HostTrust":
                seen.trust();
                return Pass.DROP;
            case "HostLogin":
                return logIn(msg);
            case "AuthRequest":
                boolean filled = !text(msg, "password_hash").isEmpty() || !text(msg, "auth_key").isEmpty();
                return unknown() && filled ? Pass.DROP : new Pass(text, false);
            default:
                return new Pass(text, false);
        }
    }

    /** Whether a message of the page's may be one of the host's own frames. */
    static boolean isOwn(String text) {
        return text.contains("\"HostLogin\"") || text.contains("\"HostTrust\"");
    }

    private Pass logIn(JSONObject msg) {
        JSONObject request = msg.optJSONObject("request");
        String saltNow, challengeNow;
        synchronized (this) {
            saltNow = salt;
            challengeNow = challenge;
        }
        if (saltNow == null || request == null) return Pass.DROP;
        try {
            Login2 made = Login2.answer("key".equals(msg.optString("kind")) ? "key" : "password", msg.optString("secret"),
                saltNow, challengeNow, binding(), text(request, "username"));
            if (made == null) return stop(BAD_OFFER);
            request.put("type", "AuthRequest").put("password_hash", "").put("auth_key", JSONObject.NULL)
                .put("login2", new JSONObject().put("kind", made.kind).put("nonce", made.nonce).put("binding", made.binding).put("proof", made.proof));
            synchronized (this) {
                sent = made;
            }
            return new Pass(request.toString(), false);
        } catch (GeneralSecurityException | JSONException e) {
            return stop("This phone couldn't make the login: " + e.getMessage());
        }
    }

    private static String text(JSONObject msg, String key) {
        return msg.isNull(key) ? "" : msg.optString(key);
    }

    private static Pass stop(String why) {
        try {
            return new Pass(new JSONObject().put("type", "AuthResponse").put("success", false).put("error", why).put("host_stopped", true).toString(), true);
        } catch (JSONException e) {
            return Pass.DROP;
        }
    }

    // src/login2.rs NO_PROOF, BAD_OFFER and ASK, word for word (tests.rs holds them to it).
    static final String NO_PROOF = "The server took the login but couldn't prove it knows the password itself. Someone may be intercepting this connection; nothing more was sent to it.";
    static final String BAD_OFFER = "The server's login offer makes no sense; nothing was sent to it.";
    static final String ASK = "This Clay has never been connected to from here, and it offers only the login of older Clays, which someone in between could pass on and be logged in with. Updating it to v1.8.29 or later removes this question.";
}
