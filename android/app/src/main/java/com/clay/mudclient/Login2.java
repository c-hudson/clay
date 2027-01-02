package com.clay.mudclient;

import java.io.ByteArrayOutputStream;
import java.nio.ByteBuffer;
import java.nio.charset.StandardCharsets;
import java.security.GeneralSecurityException;
import java.security.MessageDigest;
import java.security.SecureRandom;
import java.util.LinkedHashMap;
import java.util.Locale;
import java.util.Map;

import javax.crypto.Mac;
import javax.crypto.SecretKeyFactory;
import javax.crypto.spec.PBEKeySpec;
import javax.crypto.spec.SecretKeySpec;

/**
 * The login tied to the server's certificate, this app's half: src/login2.rs in Java, held to
 * it by tests/android/login2.txt (Login2Test). What it is for is said there. Nothing of
 * Android is used here, so that the test can run it.
 *
 * <p>{@link #answer} takes a second or so the first time for a password: never on the UI
 * thread or the page's.
 */
final class Login2 {
    static final int ITERATIONS = 600_000;
    /** The binding of a connection with no TLS: only ever this phone's own. */
    static final String PLAIN = "plain";

    final String kind;
    final String nonce;
    final String binding;
    /** The client's proof, for AuthRequest.login2. */
    final String proof;
    private final String serverProof;

    private static final int KEEP = 8;
    private static final Map<String, byte[]> keys = new LinkedHashMap<>();

    private Login2(String kind, byte[] key, String challenge, String nonce, String binding, String username)
            throws GeneralSecurityException {
        this.kind = kind;
        this.nonce = nonce;
        this.binding = binding;
        this.proof = proof("client", kind, key, challenge, nonce, binding, username);
        this.serverProof = proof("server", kind, key, challenge, nonce, binding, username);
    }

    /**
     * The answer to a server's challenge, or null when its offer makes no sense.
     *
     * @param kind   "password" (secret: the password's SHA-256 in hex) or "key" (the auth key)
     */
    static Login2 answer(String kind, String secret, String salt, String challenge, String binding, String username)
            throws GeneralSecurityException {
        byte[] nonce = new byte[32];
        new SecureRandom().nextBytes(nonce);
        return answer(kind, secret, salt, challenge, binding, username, hex(nonce));
    }

    static Login2 answer(String kind, String secret, String salt, String challenge, String binding, String username, String nonce)
            throws GeneralSecurityException {
        boolean password = kind.equals("password");
        if (challenge.isEmpty() || (password && !salt.matches("[0-9a-fA-F]{32}"))) return null;
        byte[] key = password ? passwordKey(secret, salt) : secret.getBytes(StandardCharsets.UTF_8);
        return new Login2(kind, key, challenge, nonce, binding, username);
    }

    /** Whether the server showed that it knows the secret, and that its certificate is the one
     *  this phone saw. Without it nothing it says is to be used. */
    boolean serverProved(String given) {
        return given != null && MessageDigest.isEqual(given.getBytes(StandardCharsets.UTF_8), serverProof.getBytes(StandardCharsets.UTF_8));
    }

    String serverProofForTest() {
        return serverProof;
    }

    /** One at a time, and kept: a reconnect is quick. */
    private static synchronized byte[] passwordKey(String hash, String salt) throws GeneralSecurityException {
        String id = salt + hash;
        byte[] key = keys.get(id);
        if (key == null) {
            PBEKeySpec spec = new PBEKeySpec(hash.toCharArray(), salt.getBytes(StandardCharsets.UTF_8), ITERATIONS, 256);
            key = SecretKeyFactory.getInstance("PBKDF2WithHmacSHA256").generateSecret(spec).getEncoded();
            if (keys.size() >= KEEP) keys.remove(keys.keySet().iterator().next());
            keys.put(id, key);
        }
        return key;
    }

    private static String proof(String side, String kind, byte[] key, String... parts) throws GeneralSecurityException {
        ByteArrayOutputStream all = new ByteArrayOutputStream();
        add(all, "clay-login2 " + side + " " + kind);
        for (String part : parts) add(all, part);
        Mac mac = Mac.getInstance("HmacSHA256");
        mac.init(new SecretKeySpec(key, "HmacSHA256"));
        return hex(mac.doFinal(all.toByteArray()));
    }

    private static void add(ByteArrayOutputStream all, String part) {
        byte[] bytes = part.getBytes(StandardCharsets.UTF_8);
        byte[] length = ByteBuffer.allocate(4).putInt(bytes.length).array();
        all.write(length, 0, length.length);
        all.write(bytes, 0, bytes.length);
    }

    private static String hex(byte[] bytes) {
        StringBuilder s = new StringBuilder();
        for (byte b : bytes) s.append(String.format(Locale.ROOT, "%02x", b));
        return s.toString();
    }
}
