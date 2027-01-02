package com.clay.mudclient;

import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageInfo;
import android.content.pm.PackageManager;
import android.content.pm.Signature;
import android.net.Uri;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;
import android.provider.Settings;
import android.util.Log;

import androidx.core.content.FileProvider;
import androidx.lifecycle.Lifecycle;

import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.lang.ref.WeakReference;
import java.security.MessageDigest;
import java.util.Arrays;
import java.util.HashSet;
import java.util.Locale;
import java.util.Set;
import java.util.concurrent.TimeUnit;

import okhttp3.OkHttpClient;
import okhttp3.Request;
import okhttp3.Response;

/**
 * {@code /update}, the app's own half (src/selfupdate.rs has the rest): finds the release on
 * GitHub, downloads its clay-android.apk, checks it and hands it to Android's installer, which
 * always asks the user. In the app only with clay.selfUpdate=true (android/gradle.properties);
 * src/noselfupdate has the same class doing nothing, for a store that updates its apps itself.
 *
 * <p>One update at a time, for the whole process: the state is static, touched on the UI thread
 * only. Android's setting and its installer can be opened only from the screen, so a step that
 * comes due while the app is away waits for {@link #onResume}.
 */
final class AppUpdate {
    private static final String TAG = "ClayUpdate";
    private static final String RELEASES = "https://api.github.com/repos/c-hudson/clay/releases?per_page=100";
    private static final String DOWNLOADS = "https://github.com/c-hudson/clay/releases/download/";
    private static final String ASSET = "clay-android.apk";
    private static final String APK_TYPE = "application/vnd.android.package-archive";
    /** The APK's folder under the cache dir (res/xml/update_paths.xml). */
    private static final String DIR = "update";
    /** More than any Clay app: a download never fills the phone. */
    private static final long MAX_SIZE = 300L * 1024 * 1024;

    private enum Stage {
        IDLE,
        /** Asking GitHub, or downloading: a thread is at work. */
        WORKING,
        /** Android's "install unknown apps" setting has to be opened. */
        ASK_PERMISSION,
        /** It is open; the user's return decides. */
        PERMISSION_ASKED,
        /** Downloaded and checked: the installer has to be opened. */
        READY
    }

    /** The release being installed. */
    private static final class Found {
        String version;
        String url;
        long size;
        /** GitHub's SHA-256 of the file, lower-case hex; null where it gives none. */
        String sha256;
        File apk;
    }

    /** A line for the user: why there is no update. */
    private static final class Refused extends Exception {
        Refused(String line) { super(line); }
    }

    private static final Handler ui = new Handler(Looper.getMainLooper());
    private static Stage stage = Stage.IDLE;
    private static Found found;
    private static boolean cleaned;
    /** The window /update was typed in. */
    private static WeakReference<MainActivity> asker = new WeakReference<>(null);

    private AppUpdate() {}

    static boolean available() { return true; }

    /** An earlier run's download goes, once per process. */
    static void cleanUp(Context context) {
        if (cleaned) return;
        cleaned = true;
        final File dir = new File(context.getCacheDir(), DIR);
        new Thread(() -> deleteAllBut(dir, null), "clay-update-clean").start();
    }

    /** /update [-f] [--newest], on the UI thread. */
    static void start(MainActivity activity, boolean force, boolean newest) {
        if (stage != Stage.IDLE) {
            activity.showUpdateLine("An update is already in progress.");
            return;
        }
        asker = new WeakReference<>(activity);
        stage = Stage.WORKING;
        final Context app = activity.getApplicationContext();
        work(() -> {
            final Found f = find(app, force, newest);
            ui.post(() -> {
                found = f;
                if (app.getPackageManager().canRequestPackageInstalls()) {
                    download(app);
                } else {
                    stage = Stage.ASK_PERMISSION;
                    goOnIfOnScreen();
                }
            });
        });
    }

    /** The user is back in a window: from Android's setting, or from anywhere. */
    static void onResume(MainActivity activity) {
        MainActivity a = asker.get();
        if (a != null && a != activity && !a.isDestroyed()) return;
        asker = new WeakReference<>(activity);
        if (stage == Stage.PERMISSION_ASKED) {
            if (activity.getPackageManager().canRequestPackageInstalls()) {
                download(activity.getApplicationContext());
            } else {
                end("not updated: Android doesn't let Clay install apps. Type /update to be asked again.");
            }
        } else {
            goOn(activity);
        }
    }

    private static void goOnIfOnScreen() {
        MainActivity a = asker.get();
        if (a != null && a.getLifecycle().getCurrentState().isAtLeast(Lifecycle.State.RESUMED)) goOn(a);
    }

    /** The step that needs the screen, if one is due. */
    private static void goOn(MainActivity activity) {
        try {
            if (stage == Stage.ASK_PERMISSION) {
                stage = Stage.PERMISSION_ASKED;
                say("allow Clay to install apps in the setting that opens, then come back here. If Android closes Clay meanwhile, type /update again.");
                activity.startActivity(new Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES,
                    Uri.parse("package:" + activity.getPackageName())));
            } else if (stage == Stage.READY) {
                Uri apk = FileProvider.getUriForFile(activity, activity.getPackageName() + ".update", found.apk);
                end("Android asks before it installs v" + found.version + ". Clay closes while it is replaced; open it again afterwards."
                    + (activity.runsClayHere() ? " The connections of this device's Clay end." : ""));
                Intent install = new Intent(Intent.ACTION_VIEW);
                install.setDataAndType(apk, APK_TYPE);
                install.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION);
                activity.startActivity(install);
            }
        } catch (RuntimeException e) {
            Log.e(TAG, "cannot open Android's screen", e);
            end("Android didn't open its installer: " + e.getMessage());
        }
    }

    private static void download(Context app) {
        stage = Stage.WORKING;
        final Found f = found;
        say("updating Clay to v" + f.version + " from v" + installedVersion(app));
        work(() -> {
            fetch(app, f);
            ui.post(() -> {
                stage = Stage.READY;
                goOnIfOnScreen();
            });
        });
    }

    private interface Step {
        void run() throws Exception;
    }

    private static void work(Step step) {
        Thread t = new Thread(() -> {
            try {
                step.run();
            } catch (Refused e) {
                ui.post(() -> end(e.getMessage()));
            } catch (IOException e) {
                Log.w(TAG, "no answer", e);
                ui.post(() -> end("Failed to get the update: " + e));
            } catch (Exception e) {
                Log.e(TAG, "update failed", e);
                ui.post(() -> end("update failed: " + e));
            }
        }, "clay-update");
        t.setDaemon(true);
        t.start();
    }

    private static void say(String line) {
        MainActivity a = asker.get();
        if (a != null) a.showUpdateLine("This app: " + line);
    }

    private static void end(String line) {
        stage = Stage.IDLE;
        say(line);
    }

    private static OkHttpClient client() {
        return new OkHttpClient.Builder()
            .connectTimeout(20, TimeUnit.SECONDS)
            .readTimeout(30, TimeUnit.SECONDS)
            .build();
    }

    private static Response get(String url) throws IOException, Refused {
        Response r = client().newCall(new Request.Builder().url(url).header("User-Agent", "clay-mud-client").build()).execute();
        if (r.isSuccessful() && r.body() != null) return r;
        int code = r.code();
        r.close();
        throw new Refused("Failed to get the update: HTTP " + code + " from GitHub");
    }

    /** The release `/update` asks for, when it can be installed over this app. */
    private static Found find(Context app, boolean force, boolean newest) throws IOException, JSONException, Refused {
        JSONArray releases;
        try (Response r = get(RELEASES)) {
            releases = new JSONArray(r.body().string());
        }
        String[] tags = new String[releases.length()];
        boolean[] drafts = new boolean[releases.length()];
        for (int i = 0; i < tags.length; i++) {
            tags[i] = releases.getJSONObject(i).optString("tag_name");
            drafts[i] = releases.getJSONObject(i).optBoolean("draft");
        }
        int at = ReleasePick.pick(tags, drafts, newest);
        if (at < 0) throw new Refused(newest ? "No releases found on GitHub" : "No stable release found on GitHub");
        Found f = new Found();
        f.version = ReleasePick.version(tags[at]);
        String here = installedVersion(app);
        if (!force && !ReleasePick.isNewer(f.version, here)) {
            throw new Refused("Already up to date (current: v" + here + ", " + (newest ? "newest" : "latest stable") + ": v" + f.version + ")");
        }
        if (ReleasePick.isNewer(here, f.version)) {
            throw new Refused("Android doesn't install an older version (v" + f.version + ") over a newer one (v" + here
                + "). Uninstalling Clay first would lose its settings.");
        }
        JSONArray assets = releases.getJSONObject(at).getJSONArray("assets");
        for (int i = 0; i < assets.length(); i++) {
            JSONObject a = assets.getJSONObject(i);
            if (!ASSET.equals(a.optString("name"))) continue;
            f.url = a.getString("browser_download_url");
            f.size = a.getLong("size");
            String digest = a.optString("digest");
            if (digest.startsWith("sha256:")) f.sha256 = digest.substring(7).toLowerCase(Locale.ROOT);
            if (!f.url.startsWith(DOWNLOADS) || f.size <= 0 || f.size > MAX_SIZE) throw new Refused("GitHub's answer for v" + f.version + " isn't a Clay app");
            f.apk = new File(new File(app.getCacheDir(), DIR), "clay-" + f.version.replaceAll("[^0-9A-Za-z.]", "_") + ".apk");
            return f;
        }
        throw new Refused("v" + f.version + " has no Android app in its release");
    }

    /** The APK on disk, whole and Clay's own: the one from before if it still is, else
     *  downloaded now. */
    private static void fetch(Context app, Found f) throws Exception {
        File dir = f.apk.getParentFile();
        deleteAllBut(dir, f.apk);
        if (!f.apk.isFile() || !isWhole(f, f.apk)) {
            if (!dir.isDirectory() && !dir.mkdirs()) throw new Refused("no room for the download");
            File part = new File(dir, "download.part");
            try (Response r = get(f.url); InputStream in = r.body().byteStream(); OutputStream out = new FileOutputStream(part)) {
                byte[] buf = new byte[64 * 1024];
                long got = 0;
                for (int n; (n = in.read(buf)) > 0; ) {
                    got += n;
                    if (got > f.size) break;
                    out.write(buf, 0, n);
                }
                if (got != f.size) throw new Refused("Download size mismatch (got " + got + " bytes, expected " + f.size + ")");
            }
            if (!isWhole(f, part)) {
                part.delete();
                throw new Refused("the download is damaged (its checksum isn't GitHub's); nothing was installed");
            }
            f.apk.delete();
            if (!part.renameTo(f.apk)) throw new Refused("the download could not be kept");
        }
        String problem = problemWith(app, f);
        if (problem != null) {
            f.apk.delete();
            throw new Refused(problem + "; nothing was installed");
        }
    }

    private static boolean isWhole(Found f, File file) throws Exception {
        if (file.length() != f.size) return false;
        if (f.sha256 == null) return true;
        MessageDigest md = MessageDigest.getInstance("SHA-256");
        try (InputStream in = new FileInputStream(file)) {
            byte[] buf = new byte[64 * 1024];
            for (int n; (n = in.read(buf)) > 0; ) md.update(buf, 0, n);
        }
        StringBuilder hex = new StringBuilder();
        for (byte b : md.digest()) hex.append(String.format(Locale.ROOT, "%02x", b));
        return f.sha256.contentEquals(hex);
    }

    /** Why the APK is not an update of this app, or null. Android checks the key again itself:
     *  this says it in words before its installer opens. */
    private static String problemWith(Context app, Found f) throws PackageManager.NameNotFoundException {
        PackageManager pm = app.getPackageManager();
        int flags = signingFlags();
        PackageInfo theirs = pm.getPackageArchiveInfo(f.apk.getPath(), flags);
        if (theirs == null) return "the download isn't an Android app";
        if (!app.getPackageName().equals(theirs.packageName)) return "the download is another app (" + theirs.packageName + ")";
        if (!f.version.split("-", 2)[0].equals(theirs.versionName)) return "the download is v" + theirs.versionName + ", not v" + f.version;
        Set<Signature> ours = signers(pm.getPackageInfo(app.getPackageName(), flags));
        Set<Signature> taken = signersAndBefore(theirs);
        // Some Androids don't read an APK file's certificates; their installer still does.
        if (!ours.isEmpty() && !taken.isEmpty() && !taken.containsAll(ours)) {
            return "the release is signed with another key than this app";
        }
        return null;
    }

    @SuppressWarnings("deprecation")
    private static int signingFlags() {
        return Build.VERSION.SDK_INT >= Build.VERSION_CODES.P ? PackageManager.GET_SIGNING_CERTIFICATES : PackageManager.GET_SIGNATURES;
    }

    @SuppressWarnings("deprecation")
    private static Set<Signature> signers(PackageInfo p) {
        Signature[] s = Build.VERSION.SDK_INT < Build.VERSION_CODES.P ? p.signatures
            : p.signingInfo == null ? null : p.signingInfo.getApkContentsSigners();
        return s == null ? new HashSet<>() : new HashSet<>(Arrays.asList(s));
    }

    /** The APK's key, and the ones it proves it replaced (tools/sign-apk.sh): an app signed
     *  with any of them can be updated to it. Before Android 9 there is no such proof. */
    private static Set<Signature> signersAndBefore(PackageInfo p) {
        Set<Signature> all = signers(p);
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P && p.signingInfo != null && !p.signingInfo.hasMultipleSigners()) {
            Signature[] history = p.signingInfo.getSigningCertificateHistory();
            if (history != null) all.addAll(Arrays.asList(history));
        }
        return all;
    }

    private static String installedVersion(Context app) {
        try {
            return app.getPackageManager().getPackageInfo(app.getPackageName(), 0).versionName;
        } catch (PackageManager.NameNotFoundException e) {
            throw new IllegalStateException(e);
        }
    }

    private static void deleteAllBut(File dir, File keep) {
        File[] files = dir.listFiles();
        if (files == null) return;
        for (File f : files) {
            if (!f.equals(keep)) f.delete();
        }
    }
}
