package com.clay.mudclient;

import android.Manifest;
import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.pm.PackageManager;
import android.net.ConnectivityManager;
import android.net.Network;
import android.net.Uri;
import android.net.http.SslError;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.os.PowerManager;
import android.provider.Settings;
import android.webkit.ConsoleMessage;
import android.webkit.SslErrorHandler;
import android.webkit.WebChromeClient;
import android.webkit.WebResourceError;
import android.webkit.WebResourceRequest;
import android.webkit.WebSettings;
import android.webkit.WebView;
import android.webkit.JavascriptInterface;
import android.webkit.WebViewClient;
import android.widget.Toast;

import androidx.activity.OnBackPressedCallback;
import androidx.activity.result.ActivityResult;
import androidx.activity.result.ActivityResultLauncher;
import androidx.activity.result.contract.ActivityResultContracts;
import androidx.appcompat.app.AlertDialog;
import androidx.appcompat.app.AppCompatActivity;
import androidx.core.app.ActivityCompat;
import androidx.core.app.NotificationCompat;
import androidx.core.content.ContextCompat;

import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicReference;

public class MainActivity extends AppCompatActivity {
    private static final String PREFS_NAME = "ClayPrefs";
    private static final String KEY_SERVER_HOST = "serverHost";
    private static final String KEY_SERVER_PORT = "serverPort";
    private static final String KEY_USE_SECURE = "useSecure";
    private static final String KEY_SAVED_PASSWORD = "savedPassword";
    private static final String KEY_SAVED_USERNAME = "savedUsername";
    private static final String KEY_AUTH_KEY = "authKey";  // Device auth key for passwordless login
    private static final String KEY_WEB_PATH = "webPath";  // Server's stealth web_path prefix; blank = auto-detect
    private static final String KEY_ADVANCED_ENABLED = "advancedEnabled";
    private static final String KEY_REMOTE_HOSTNAME = "remoteHostname";
    private static final String KEY_CACHED_THEME_CSS = "cachedThemeCss";
    // The theme's background and lightness (AndroidInterface.setThemeAppearance), so the
    // system bars match the page from the first frame of the next start too.
    private static final String KEY_THEME_BG = "themeBg";
    private static final String KEY_THEME_LIGHT = "themeLight";
    private static final String KEY_SETUP_COMPLETE = "setupComplete";
    // Whether Clay runs its own server on-device ("local") or connects to one elsewhere
    // ("remote"). Unset on first launch until the user picks in the startup chooser; changeable
    // later from Settings. Purely a stored preference until later wiring (LocalServerManager,
    // WebView localhost injection) reads it.
    private static final String KEY_RUN_MODE = "runMode";
    private static final String RUN_MODE_LOCAL = "local";
    private static final String RUN_MODE_REMOTE = "remote";
    // SSH Connection Type for remote mode (see SshProxyManager) — reuses KEY_SERVER_HOST as
    // the SSH target host (the box you SSH into is the box running Clay), reached through its
    // SSH Pipe; KEY_SERVER_PORT (the Clay port) is Direct's alone.
    private static final String KEY_SSH_ENABLED = "sshEnabled";
    private static final String KEY_SSH_USER = "sshUser";
    private static final String KEY_SSH_PORT = "sshPort";
    private static final String KEY_SSH_PRIVATE_KEY = "sshPrivateKey";
    private static final String KEY_SSH_KEY_PASSPHRASE = "sshKeyPassphrase";
    private static final String KEY_SSH_PASSWORD = "sshPassword";
    // Whether the web client should force the on-screen keyboard visible on phone/tablet
    // layout (see keyboardForceEnabled()/setKeyboardForceActive() in app.js). Cached here
    // so the activity can pick an initial windowSoftInputMode before the first WebSocket
    // settings sync arrives — see setupWebView()/onCreate().
    private static final String KEY_KEYBOARD_ALWAYS_VISIBLE = "keyboardAlwaysVisible";

    // Minimal first-launch page — loads instantly, immediately hands off to the full app
    private static final String FIRST_LAUNCH_HTML =
        "<!DOCTYPE html><html><head>" +
        "<meta charset='UTF-8'>" +
        "<meta name='viewport' content='width=device-width,initial-scale=1'>" +
        "<style>*{margin:0;padding:0}body{background:#0f1b26;display:flex;" +
        "align-items:center;justify-content:center;min-height:100vh}</style>" +
        "</head><body>" +
        "<script>if(window.Android&&typeof Android.loadFullApp==='function')Android.loadFullApp();</script>" +
        "</body></html>";

    // Default dark theme CSS vars used on first launch before server provides real theme
    private static final String DEFAULT_THEME_CSS =
        "--theme-bg: #0f1b26;\n--theme-bg-deep: #0b1520;\n--theme-bg-surface: #17293a;\n" +
        "--theme-bg-elevated: #1e3448;\n--theme-bg-hover: #2f5570;\n--theme-fg: #eef3f7;\n" +
        "--theme-fg-secondary: #b8c9d6;\n--theme-fg-muted: #9ab3c6;\n--theme-fg-dim: #6f8aa0;\n" +
        "--theme-accent: #e8965f;\n--theme-accent-dim: #c97a46;\n--theme-highlight: #f0c674;\n" +
        "--theme-success: #7ecf8b;\n--theme-error: #ff7b7b;\n--theme-error-dim: #5f1f1f;\n" +
        "--theme-status-bar-bg: #284b63;\n--theme-menu-bar-bg: #1b3447;\n" +
        "--theme-selection-bg: #3a6a8e;\n--theme-link: #9ec5ea;\n--theme-prompt: #e8965f;\n" +
        "--theme-border-subtle: #1f3a4f;\n--theme-border-medium: #3b6584;\n" +
        "--theme-button-selected-bg: #eef3f7;\n--theme-button-selected-fg: #0f1b26;\n" +
        "--theme-more-indicator-bg: #5f1f1f;\n--theme-activity-bg: #f5e6b8;\n" +
        "--theme-ansi-0: #000000;\n--theme-ansi-1: #aa0000;\n--theme-ansi-2: #44aa44;\n" +
        "--theme-ansi-3: #aa5500;\n--theme-ansi-4: #0039aa;\n--theme-ansi-5: #aa22aa;\n" +
        "--theme-ansi-6: #1a92aa;\n--theme-ansi-7: #e8e4ec;\n--theme-ansi-8: #777777;\n" +
        "--theme-ansi-9: #ff8787;\n--theme-ansi-10: #4ce64c;\n--theme-ansi-11: #ded82c;\n" +
        "--theme-ansi-12: #295fcc;\n--theme-ansi-13: #cc58cc;\n--theme-ansi-14: #4ccce6;\n" +
        "--theme-ansi-15: #ffffff;\n";

    private static final String CHANNEL_ID_ALERTS = "clay_alerts";
    private static final String CHANNEL_ID_SERVICE = "clay_service";
    private static final int NOTIFICATION_PERMISSION_REQUEST = 1001;
    // Import Picture: the page's <input type="file"> (Menu > Import Picture) opens a
    // picture/media app; what it picks goes back to the page through this callback.
    private android.webkit.ValueCallback<Uri[]> pictureChooserCallback;
    private final ActivityResultLauncher<Intent> pictureChooser = registerForActivityResult(
        new ActivityResultContracts.StartActivityForResult(), this::onPicturesPicked);
    private final ActivityResultLauncher<Intent> batteryOptimizationRequest = registerForActivityResult(
        new ActivityResultContracts.StartActivityForResult(), result -> onBatteryOptimizationAnswered());
    private static final int KEEPALIVE_INTERVAL_MS = 60000; // 60 seconds (reduced from 30s for power savings)
    private static final long BACKGROUND_SHUTDOWN_MS = 60 * 60 * 1000; // 1 hour - auto-disconnect when in background

    private WebView webView;
    private android.widget.LinearLayout connectingOverlay;
    private android.widget.TextView connectingText;
    private android.widget.TextView connectingUrl;
    private android.widget.Button connectingCancelBtn;
    private volatile boolean connectCancelled = false;
    private boolean connectionFailed = false;
    private int notificationId = 1000;
    private boolean isConnected = false;
    private boolean isInitialLoadPending = false;
    private boolean permissionsHandled = false;
    private boolean notificationPermissionDone = false;
    private boolean batteryOptimizationDone = false;
    // Battery optimization exemption is requested lazily (Play Store restricts
    // REQUEST_IGNORE_BATTERY_OPTIMIZATIONS to apps that actually need it, and requesting it
    // unconditionally on every fresh install before any connection is made is the kind of
    // usage Google pushes back on) - it's now asked for the first time a persistent
    // background connection actually starts (see startBackgroundService() /
    // checkBatteryOptimization()), not during startPermissionFlow(). This callback carries
    // the "proceed with starting the connection" continuation across the round-trip to the
    // system's dialog (batteryOptimizationRequest).
    private Runnable pendingBatteryOptCallback = null;
    private boolean interfaceLoaded = false;
    private String loadedInterfaceUrl = null;
    // The local server, the SSH tunnel, and the "what did we last apply" snapshots used to be
    // Activity fields torn down in onDestroy(). They now live in ClaySession, scoped to the
    // process rather than to the UI — see that class for why. These accessors keep the call
    // sites below reading as they did.
    // Counts Activity creations within one process. >1 means the Activity was recreated while
    // the process survived (the case this bug was about); back to 1 after a real process death.
    private static int activityCreateCount = 0;

    // Lifecycle events waiting to be reported to the server (WsMessage::ReportClientLifecycle).
    //
    // Buffered rather than sent directly because the most diagnostic event of all - onCreate,
    // i.e. "the Activity was rebuilt" - happens before the WebView exists, let alone an
    // authenticated socket. JS drains this via takeLifecycleEvents() once connected. Static so
    // it survives the Activity recreation it is there to report; bounded so a client that never
    // connects cannot grow it without limit.
    private static final int LIFECYCLE_BUFFER_MAX = 40;
    private static final java.util.ArrayDeque<String> lifecycleEvents = new java.util.ArrayDeque<>();

    /**
     * Record a lifecycle transition: to logcat (for anyone who does have a cable) and to the
     * buffer above, so it reaches the server's ~/.clay/remote.log as CLIENT-LIFECYCLE.
     */
    /// Package-visible so NativeWebSocket can report a socket dying on its own - that death
    /// happens with no usable socket to send on, which is exactly what the buffer is for.
    static void recordLifecycle(String event, String detail) {
        android.util.Log.i("Clay", "LIFECYCLE " + event + ": " + detail);
        synchronized (lifecycleEvents) {
            if (lifecycleEvents.size() >= LIFECYCLE_BUFFER_MAX) {
                lifecycleEvents.pollFirst();
            }
            // Tab-separated: the JS side splits on it rather than needing a JSON parse.
            lifecycleEvents.addLast(event + "\t" + detail);
        }
    }

    /** A second window (WindowActivity): it uses the session, never starts or ends it. */
    protected boolean isWindowActivity() { return false; }

    /** /say and spoken output (app.js ServerSpeak): the WebView has no speechSynthesis. */
    private android.speech.tts.TextToSpeech tts;
    private boolean ttsReady = false;
    private final java.util.ArrayList<String> ttsPending = new java.util.ArrayList<>();

    private LocalServerManager localServerManager() { return ClaySession.localServer(); }
    private SshProxyManager sshProxyManager() { return ClaySession.sshProxy(); }
    // Registered in onResume()/unregistered in onPause() (only while in SSH remote mode) so a
    // WiFi<->cellular handoff (or any other default-network change) triggers an unconditional
    // SSH tunnel restart - see restartSshTunnel(). Non-null only while registered.
    private ConnectivityManager.NetworkCallback sshNetworkCallback;
    // Debounces restartSshTunnel() so a resume and a near-simultaneous network-change callback
    // don't both kick off a full restart at once.
    private volatile long lastSshTunnelRestartAt = 0;
    // Removed duplicate screenOffWakeLock - ClayForegroundService already holds one
    private Handler keepaliveHandler;
    private Runnable keepaliveRunnable;
    private Handler backgroundShutdownHandler;
    private Runnable backgroundShutdownRunnable;
    private final java.util.concurrent.ConcurrentHashMap<Integer, NativeWebSocket> nativeWebSockets =
        new java.util.concurrent.ConcurrentHashMap<>();
    // docs/design/PROTOCOL-ROADMAP.md Step 7: ordered-queue pull model replacing the old
    // base64-through-evaluateJavascript push-per-message relay. Each received text frame is
    // appended here (FIFO, thread-safe) instead of being carried as data inside an
    // evaluateJavascript() call — evaluateJavascript is documented as NOT guaranteeing that
    // back-to-back calls execute, in the WebView's JS engine, in the order they were issued,
    // which could reorder MUD output under load even though the OkHttp WebSocket itself
    // (NativeWebSocket.java) delivers frames in order. Now evaluateJavascript is used only to
    // send a content-free "go pull" signal (onNativeWsQueueReady); the JS side retrieves the
    // actual data via the synchronous drainWsQueue() @JavascriptInterface call below, which is
    // a direct Java method invocation from JS (not a fire-and-forget WebView-internal post) and
    // therefore has no reordering race. This also drops the ~33% base64 size inflation on this
    // hot path, since drainWsQueue() returns raw JSON text.
    private final java.util.concurrent.ConcurrentLinkedQueue<WsQueueItem> wsMessageQueue =
        new java.util.concurrent.ConcurrentLinkedQueue<>();

    /** One queued native WebSocket text frame awaiting pickup by drainWsQueue(). Carries the
     *  connection id alongside the message (mirroring the old per-message callback's (id, data)
     *  pair) so JS can keep discarding messages from a non-winning racing connection attempt,
     *  exactly as it already does for onNativeWebSocketMessageBase64. */
    private static final class WsQueueItem {
        final int id;
        final String message;
        WsQueueItem(int id, String message) {
            this.id = id;
            this.message = message;
        }
    }
    private Handler heartbeatHandler;
    private Runnable heartbeatRunnable;
    private int missedHeartbeats = 0;
    private static final int HEARTBEAT_INTERVAL_MS = 30000; // 30 seconds

    // Keyboard-force state (see setKeyboardForceActive() below). keyboardForceActive is the
    // last value JS resolved via keyboardForceEnabled() and pushed down to us; it already
    // accounts for the setting, device mode, AND hardware-keyboard presence, so we just obey
    // it. Seeded from the cached SharedPreferences value in onCreate() so the very first
    // frame (before any WebSocket settings sync) picks a reasonable soft-input mode instead
    // of defaulting to "off". hardwareKeyboardAttached is tracked independently in Java
    // (onConfigurationChanged is the only place that knows this) so that when JS tells us to
    // stop forcing, we know whether that's because the user turned the setting off (leave the
    // IME alone) or because a hardware keyboard just appeared (actively hide it).
    private boolean keyboardForceActive = true;
    // Volatile: the page reads it off the UI thread (hasHardwareKeyboard).
    private volatile boolean hardwareKeyboardAttached = false;

    // Whether a mouse is connected. The Configuration says when a keyboard comes or goes, but
    // nothing there says "mouse", so the input devices are scanned and InputManager reports the
    // changes. With a keyboard AND a mouse the page draws the desktop GUI's chrome (app.js
    // desktopInputAttached).
    private boolean mouseAttached = false;

    // The screen's turning (onScreenTurned): the orientation last seen, whether a turn is
    // still settling, and whether the WebView had the focus when it began.
    private int screenOrientation = android.content.res.Configuration.ORIENTATION_UNDEFINED;
    private boolean screenTurnSettling = false;
    private boolean screenTurnViewFocused = false;
    /** How long after a turn its relayout, and the keyboard's show and hide, have settled. */
    private static final int SCREEN_TURN_SETTLE_MS = 600;
    private android.hardware.input.InputManager inputManager;
    private final android.hardware.input.InputManager.InputDeviceListener inputDeviceListener =
        new android.hardware.input.InputManager.InputDeviceListener() {
            @Override public void onInputDeviceAdded(int deviceId) { refreshMouseAttached(); }
            @Override public void onInputDeviceRemoved(int deviceId) { refreshMouseAttached(); }
            @Override public void onInputDeviceChanged(int deviceId) { refreshMouseAttached(); }
        };

    /** A screen reader (TalkBack, or another that explores by touch) is running. */
    boolean isScreenReaderRunning() {
        android.view.accessibility.AccessibilityManager am =
            (android.view.accessibility.AccessibilityManager) getSystemService(Context.ACCESSIBILITY_SERVICE);
        return am != null && am.isEnabled() && am.isTouchExplorationEnabled();
    }

    // JavaScript interface for communication between web and Android
    /** Whether a WebSocket URL is this machine's `port` (the SSH proxy's local end). */
    static boolean urlTargetsLocalPort(String url, int port) {
        if (url == null || port <= 0) {
            return false;
        }
        try {
            java.net.URI uri = new java.net.URI(url);
            String host = uri.getHost();
            boolean local = "127.0.0.1".equals(host) || "localhost".equals(host) || "[::1]".equals(host) || "::1".equals(host);
            return local && uri.getPort() == port;
        } catch (java.net.URISyntaxException e) {
            return false;
        }
    }

    public class AndroidInterface {
        /**
         * Screen Reader mode (app.js receiveScreenReader): a screen reader is running, so an
         * interface that never chose turns the mode on, once.
         */
        @JavascriptInterface
        public boolean isScreenReaderOn() {
            return isScreenReaderRunning();
        }

        @JavascriptInterface
        public void openServerSettings() {
            runOnUiThread(() -> {
                webView.evaluateJavascript(
                    "if (typeof openSettingsPopup === 'function') openSettingsPopup('clay-server');",
                    null);
            });
        }

        @JavascriptInterface
        public void showFirstLaunchSetup() {
            runOnUiThread(() -> webView.evaluateJavascript(
                "if (typeof openSettingsPopup === 'function') openSettingsPopup('clay-server');", null));
        }

        @JavascriptInterface
        public void loadFullApp() {
            runOnUiThread(() -> loadInterface());
        }

        /**
         * /window, /window --grep, and the menu's New Window: a second window
         * (WindowActivity) showing the page with `query` (the browser's `?world=` /
         * `?grep=`), as its own task - beside this one in split screen when there is room.
         */
        @JavascriptInterface
        public void openWindow(String query) {
            runOnUiThread(() -> {
                Intent intent = new Intent(MainActivity.this, WindowActivity.class);
                intent.putExtra(WindowActivity.EXTRA_QUERY, query == null ? "" : query);
                intent.addFlags(Intent.FLAG_ACTIVITY_NEW_DOCUMENT | Intent.FLAG_ACTIVITY_MULTIPLE_TASK
                    | Intent.FLAG_ACTIVITY_LAUNCH_ADJACENT);
                startActivity(intent);
            });
        }

        /**
         * /quit (user ruling 2026-10-16): a window closes; the main window ends the app - its
         * other windows, the on-device server or SSH tunnel it started, and the foreground
         * service. Attached to a remote server, that server keeps running.
         */
        @JavascriptInterface
        public void quitApp() {
            runOnUiThread(() -> {
                if (isWindowActivity()) {
                    finishAndRemoveTask();
                    return;
                }
                WindowActivity.finishAll();
                isConnected = false;
                stopKeepalive();
                stopHeartbeat();
                cancelBackgroundShutdownTimer();
                stopService(new Intent(MainActivity.this, ClayForegroundService.class));
                ClaySession.shutdown();
                finishAndRemoveTask();
            });
        }

        /** Speak `text` with the system's text-to-speech (app.js ServerSpeak, /say). */
        @JavascriptInterface
        public void speak(String text) {
            if (text == null || text.trim().isEmpty()) return;
            runOnUiThread(() -> {
                if (tts == null) {
                    tts = new android.speech.tts.TextToSpeech(getApplicationContext(), status -> {
                        ttsReady = status == android.speech.tts.TextToSpeech.SUCCESS;
                        if (ttsReady) {
                            for (String pending : ttsPending) {
                                tts.speak(pending, android.speech.tts.TextToSpeech.QUEUE_ADD, null, null);
                            }
                        }
                        ttsPending.clear();
                    });
                }
                if (ttsReady) {
                    tts.speak(text, android.speech.tts.TextToSpeech.QUEUE_ADD, null, null);
                } else {
                    ttsPending.add(text);
                }
            });
        }

        @JavascriptInterface
        public void showNotification(String title, String message) {
            runOnUiThread(() -> {
                createNotificationChannel();

                // Create intent to open app when notification is tapped
                Intent intent = new Intent(MainActivity.this, MainActivity.class);
                intent.setFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_CLEAR_TOP);
                PendingIntent pendingIntent = PendingIntent.getActivity(
                    MainActivity.this, 0, intent,
                    PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE
                );

                NotificationCompat.Builder builder = new NotificationCompat.Builder(MainActivity.this, CHANNEL_ID_ALERTS)
                    .setSmallIcon(R.drawable.ic_notification)
                    .setContentTitle(title != null ? title : "Clay")
                    .setContentText(message != null ? message : "")
                    .setPriority(NotificationCompat.PRIORITY_HIGH)
                    .setAutoCancel(true)
                    .setContentIntent(pendingIntent);

                NotificationManager manager = getSystemService(NotificationManager.class);
                if (manager != null) {
                    manager.notify(notificationId++, builder.build());
                }
            });
        }

        @JavascriptInterface
        public void startBackgroundService() {
            if (isWindowActivity()) {
                // The main window's service already keeps the process alive; a window only
                // keeps its own connection checked.
                runOnUiThread(() -> {
                    isConnected = true;
                    startKeepalive();
                    startHeartbeat();
                });
                return;
            }
            runOnUiThread(() -> {
                // Request battery optimization exemption here, lazily, the first time a
                // persistent background connection actually starts - not unconditionally at
                // app startup (see checkBatteryOptimization()'s doc comment). No-ops
                // immediately if already granted/handled.
                checkBatteryOptimization(() -> {
                    Intent serviceIntent = new Intent(MainActivity.this, ClayForegroundService.class);
                    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                        startForegroundService(serviceIntent);
                    } else {
                        startService(serviceIntent);
                    }

                    // Mark as connected and start keepalive + heartbeat
                    isConnected = true;
                    startKeepalive();
                    startHeartbeat();
                });
            });
        }

        @JavascriptInterface
        public void stopBackgroundService() {
            // The session is the main window's: a window never ends it.
            if (isWindowActivity()) return;
            runOnUiThread(() -> {
                isConnected = false;
                stopKeepalive();
                stopHeartbeat();

                Intent serviceIntent = new Intent(MainActivity.this, ClayForegroundService.class);
                stopService(serviceIntent);
            });
        }

        /**
         * Lets app.js record a lifecycle event of its own, into the same buffer the Java
         * side uses (and therefore out to the server's remote.log as CLIENT-LIFECYCLE on
         * the next flush). Exists for the resume path: whether a return from background
         * reuses the live socket or throws it away and reconnects is a decision made
         * entirely in JS, from state only JS can see, and on a phone with no adb attached
         * the server log is the only place that answer can surface.
         */
        /// The installed APK's version, reported to the server at auth (AuthRequest.client_version)
        /// so a log pull can tell "the phone does not have this build yet" from "it has it and
        /// the thing being measured did not happen". The APK bundles its own web assets, so this
        /// is the version of both the app and the JS talking to the server.
        /** This app's build for /version's Local line in Run on Server (ClayVersion: the
         *  bundled Clay's own, "v1.7.11 (build ...) [android/aarch64]"). */
        @JavascriptInterface
        public String getVersionDetail() {
            return ClayVersion.detail(MainActivity.this, 3000);
        }

        @JavascriptInterface
        public String getAppVersion() {
            try {
                return getPackageManager().getPackageInfo(getPackageName(), 0).versionName;
            } catch (Exception e) {
                return "";
            }
        }

        /** Whether this app installs its own updates (clay.selfUpdate, AppUpdate). */
        @JavascriptInterface
        public boolean canUpdateApp() {
            return AppUpdate.available();
        }

        /** /update, the app's own half; its lines come back through showUpdateLine. */
        @JavascriptInterface
        public void updateApp(boolean force, boolean newest) {
            runOnUiThread(() -> AppUpdate.start(MainActivity.this, force, newest));
        }

        @JavascriptInterface
        public void recordClientEvent(String event, String detail) {
            if (event == null || event.isEmpty()) {
                return;
            }
            recordLifecycle(event, detail == null ? "" : detail);
        }

        /**
         * Drain the buffered lifecycle events for reporting to the server. Returns them
         * newline-separated ("event\tdetail" per line), empty string when there are none.
         * Draining (rather than peeking) means each event is reported exactly once even
         * across a reconnect.
         */
        @JavascriptInterface
        public String takeLifecycleEvents() {
            StringBuilder sb = new StringBuilder();
            synchronized (lifecycleEvents) {
                String e;
                while ((e = lifecycleEvents.pollFirst()) != null) {
                    if (sb.length() > 0) sb.append('\n');
                    sb.append(e);
                }
            }
            return sb.toString();
        }

        /**
         * Send the diagnostic logs out of the app via the system share sheet.
         *
         * They live in app-private internal storage (the bundled server runs with HOME set to
         * getFilesDir(), so its ~/.clay is under files/.clay/), which no file manager can reach
         * and which adb/root are otherwise the only ways into. Sharing is the one route off the
         * device that needs no cable and no developer tooling.
         *
         * Returns a short status for the UI: how many files are being shared, or why none are.
         */
        @JavascriptInterface
        public String shareLogs() {
            final java.util.ArrayList<android.net.Uri> uris = new java.util.ArrayList<>();
            final java.util.ArrayList<String> names = new java.util.ArrayList<>();
            java.io.File clayDir = new java.io.File(getFilesDir(), ".clay");
            java.io.File[] candidates = new java.io.File[] {
                new java.io.File(clayDir, "remote.log"),
                new java.io.File(clayDir, "debug.log"),
                new java.io.File(clayDir, "output.debug.log"),
                new java.io.File(getCacheDir(), "clay-local-server.log"),
            };
            for (java.io.File f : candidates) {
                if (!f.isFile() || f.length() == 0) continue;
                try {
                    uris.add(androidx.core.content.FileProvider.getUriForFile(
                        MainActivity.this, getPackageName() + ".fileprovider", f));
                    names.add(f.getName() + " (" + (f.length() / 1024) + " KB)");
                } catch (Exception e) {
                    android.util.Log.e("Clay", "shareLogs: cannot expose " + f, e);
                }
            }
            if (uris.isEmpty()) {
                // Not a failure: in remote mode there is no on-device server, so there are no
                // on-device logs - the lifecycle events went to the remote server's log instead.
                return "No logs on this device yet. In Connect-to-a-Server mode the diagnostics "
                     + "are written on the server you connect to, not here.";
            }
            runOnUiThread(new Runnable() {
                @Override
                public void run() {
                    try {
                        Intent send;
                        if (uris.size() == 1) {
                            send = new Intent(Intent.ACTION_SEND);
                            send.putExtra(Intent.EXTRA_STREAM, uris.get(0));
                        } else {
                            send = new Intent(Intent.ACTION_SEND_MULTIPLE);
                            send.putParcelableArrayListExtra(Intent.EXTRA_STREAM, uris);
                        }
                        send.setType("text/plain");
                        send.putExtra(Intent.EXTRA_SUBJECT, "Clay diagnostic logs");
                        send.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION);
                        // FLAG_GRANT_READ_URI_PERMISSION only reaches the app the user finally
                        // picks. The share sheet itself is a separate process that reads the
                        // URIs to build its preview, and without ClipData it is denied - Android
                        // logs "Could not read ... stream types. If a preview is desired, call
                        // Intent#setClipData()". Setting it grants the chooser the same access.
                        android.content.ClipData clip = android.content.ClipData.newUri(
                            getContentResolver(), "Clay logs", uris.get(0));
                        for (int i = 1; i < uris.size(); i++) {
                            clip.addItem(new android.content.ClipData.Item(uris.get(i)));
                        }
                        send.setClipData(clip);
                        startActivity(Intent.createChooser(send, "Share Clay logs"));
                    } catch (Exception e) {
                        android.util.Log.e("Clay", "shareLogs: share failed", e);
                        Toast.makeText(MainActivity.this, "Could not share logs: " + e.getMessage(),
                            Toast.LENGTH_LONG).show();
                    }
                }
            });
            return "Sharing " + android.text.TextUtils.join(", ", names);
        }

        @JavascriptInterface
        public void keepaliveAck() {
            // Called by JavaScript to acknowledge keepalive ping
            // This helps detect if the WebView is actually responsive
        }

        @JavascriptInterface
        public void savePassword(String password) {
            SharedPreferences prefs = getSharedPreferences(PREFS_NAME, MODE_PRIVATE);
            prefs.edit().putString(KEY_SAVED_PASSWORD, password).apply();
        }

        @JavascriptInterface
        public String getSavedPassword() {
            SharedPreferences prefs = getSharedPreferences(PREFS_NAME, MODE_PRIVATE);
            return prefs.getString(KEY_SAVED_PASSWORD, "");
        }

        @JavascriptInterface
        public void clearSavedPassword() {
            SharedPreferences prefs = getSharedPreferences(PREFS_NAME, MODE_PRIVATE);
            prefs.edit().remove(KEY_SAVED_PASSWORD).apply();
        }

        @JavascriptInterface
        public void clearAllPinnedCertificates() {
            CertPinning.clearAllPins(MainActivity.this);
        }

        @JavascriptInterface
        public void saveUsername(String username) {
            SharedPreferences prefs = getSharedPreferences(PREFS_NAME, MODE_PRIVATE);
            prefs.edit().putString(KEY_SAVED_USERNAME, username).apply();
        }

        @JavascriptInterface
        public String getSavedUsername() {
            SharedPreferences prefs = getSharedPreferences(PREFS_NAME, MODE_PRIVATE);
            return prefs.getString(KEY_SAVED_USERNAME, "");
        }

        @JavascriptInterface
        public void clearSavedUsername() {
            SharedPreferences prefs = getSharedPreferences(PREFS_NAME, MODE_PRIVATE);
            prefs.edit().remove(KEY_SAVED_USERNAME).apply();
        }

        // Device auth key methods for passwordless authentication
        @JavascriptInterface
        public void saveAuthKey(String key) {
            SharedPreferences prefs = getSharedPreferences(PREFS_NAME, MODE_PRIVATE);
            prefs.edit().putString(KEY_AUTH_KEY, key).apply();
        }

        @JavascriptInterface
        public String getAuthKey() {
            SharedPreferences prefs = getSharedPreferences(PREFS_NAME, MODE_PRIVATE);
            return prefs.getString(KEY_AUTH_KEY, "");
        }

        @JavascriptInterface
        public void clearAuthKey() {
            SharedPreferences prefs = getSharedPreferences(PREFS_NAME, MODE_PRIVATE);
            prefs.edit().remove(KEY_AUTH_KEY).apply();
        }

        // Server's stealth web_path prefix. Blank = auto-detect (probe /clay/ws then /ws).
        // Learned automatically from the server's settings payload (see app.js), and/or
        // set explicitly in Settings.
        @JavascriptInterface
        public void saveWebPath(String path) {
            SharedPreferences prefs = getSharedPreferences(PREFS_NAME, MODE_PRIVATE);
            prefs.edit().putString(KEY_WEB_PATH, path == null ? "" : path).apply();
        }

        @JavascriptInterface
        public String getWebPath() {
            SharedPreferences prefs = getSharedPreferences(PREFS_NAME, MODE_PRIVATE);
            return prefs.getString(KEY_WEB_PATH, "");
        }

        @JavascriptInterface
        public String getConnectionMode() {
            SharedPreferences prefs = getSharedPreferences(PREFS_NAME, MODE_PRIVATE);
            return prefs.getString("connectionMode", "auto");
        }

        @JavascriptInterface
        public void saveConnectionMode(String mode) {
            SharedPreferences prefs = getSharedPreferences(PREFS_NAME, MODE_PRIVATE);
            prefs.edit().putString("connectionMode", mode).apply();
        }

        // Run mode ("local" | "remote") — used by the web settings popup's Clay Server tab to
        // show/hide the remote fields and to persist a mode switch before calling reloadPage().
        @JavascriptInterface
        public String getRunMode() {
            SharedPreferences prefs = getSharedPreferences(PREFS_NAME, MODE_PRIVATE);
            return prefs.getString(KEY_RUN_MODE, RUN_MODE_REMOTE);
        }

        @JavascriptInterface
        public void setRunMode(String mode) {
            String sanitized = RUN_MODE_LOCAL.equals(mode) ? RUN_MODE_LOCAL : RUN_MODE_REMOTE;
            getSharedPreferences(PREFS_NAME, MODE_PRIVATE).edit()
                .putString(KEY_RUN_MODE, sanitized).apply();
        }

        // Run on This Phone's "Allow Other Devices" (LocalServerManager.KEY_LAN_*), for the Clay
        // Server tab: the saved values, and this phone's network addresses to tell other devices.
        @JavascriptInterface
        public String getLocalServerLan() {
            SharedPreferences prefs = getSharedPreferences(PREFS_NAME, MODE_PRIVATE);
            try {
                org.json.JSONObject o = new org.json.JSONObject();
                o.put("enabled", prefs.getBoolean(LocalServerManager.KEY_LAN_ENABLED, false));
                o.put("password", prefs.getString(LocalServerManager.KEY_LAN_PASSWORD, ""));
                o.put("port", prefs.getInt(LocalServerManager.KEY_LAN_PORT, LocalServerManager.PREFERRED_PORT));
                o.put("minPasswordLength", LocalServerManager.MIN_LAN_PASSWORD_LENGTH);
                o.put("addresses", new org.json.JSONArray(localNetworkAddresses()));
                return o.toString();
            } catch (org.json.JSONException e) {
                return "{}";
            }
        }

        // Saved as given only when usable (app.js checks first and says why); anything else
        // saves it off, never on with a weak password or a port the server can't have. Applied
        // by the reloadPage() that follows: a change restarts the local server.
        @JavascriptInterface
        public void saveLocalServerLan(boolean enabled, String password, int port) {
            String pw = password != null ? password : "";
            boolean usable = LocalServerManager.validLanPassword(pw) && LocalServerManager.validLanPort(port);
            SharedPreferences.Editor editor = getSharedPreferences(PREFS_NAME, MODE_PRIVATE).edit();
            editor.putBoolean(LocalServerManager.KEY_LAN_ENABLED, enabled && usable);
            editor.putString(LocalServerManager.KEY_LAN_PASSWORD, pw);
            if (LocalServerManager.validLanPort(port)) {
                editor.putInt(LocalServerManager.KEY_LAN_PORT, port);
            }
            editor.apply();
        }

        // Pushed by app.js's applyKeyboardForceState() whenever the resolved
        // keyboardForceEnabled() verdict changes (setting toggled, device mode changed,
        // or a hardware-keyboard notification round-tripped back through JS). `active`
        // already folds in the setting, device mode, and hardware-keyboard state — Java
        // just applies it. See applyKeyboardForce() below.
        @JavascriptInterface
        public void setKeyboardForceActive(boolean active) {
            getSharedPreferences(PREFS_NAME, MODE_PRIVATE).edit()
                .putBoolean(KEY_KEYBOARD_ALWAYS_VISIBLE, active).apply();
            runOnUiThread(() -> applyKeyboardForce(active));
        }

        /** Whether the bar over highlighted text offers Translate: the server the page is
         *  logged in to says so (InitialState.translate). */
        @JavascriptInterface
        public void setTranslateAvailable(boolean can) {
            runOnUiThread(() -> {
                if (webView instanceof ClayWebView) ((ClayWebView) webView).setCanTranslate(can);
            });
        }

        /** Whether a hardware keyboard is attached, for the page's own start: it used to take
         *  none for granted until onPageFinished said otherwise, and asked for the on-screen
         *  keyboard in between. Changes come as window.onHardwareKeyboardChanged. */
        @JavascriptInterface
        public boolean hasHardwareKeyboard() {
            return hardwareKeyboardAttached;
        }

        // SSH tunnel option (remote mode only) — see SshProxyManager and
        // MainActivity#buildVarInjectionScript's SSH branch. Credentials (key/passphrase/
        // password) are stored in the same plain SharedPreferences as the existing saved
        // Clay password/auth key (KEY_SAVED_PASSWORD/KEY_AUTH_KEY) — consistent with current
        // practice for this app, not a new weakness.
        @JavascriptInterface
        public boolean getSshEnabled() {
            SharedPreferences prefs = getSharedPreferences(PREFS_NAME, MODE_PRIVATE);
            return prefs.getBoolean(KEY_SSH_ENABLED, false);
        }

        @JavascriptInterface
        public void saveSshEnabled(boolean enabled) {
            getSharedPreferences(PREFS_NAME, MODE_PRIVATE).edit()
                .putBoolean(KEY_SSH_ENABLED, enabled).apply();
        }

        @JavascriptInterface
        public String getSshUser() {
            SharedPreferences prefs = getSharedPreferences(PREFS_NAME, MODE_PRIVATE);
            return prefs.getString(KEY_SSH_USER, "");
        }

        @JavascriptInterface
        public void saveSshUser(String user) {
            getSharedPreferences(PREFS_NAME, MODE_PRIVATE).edit()
                .putString(KEY_SSH_USER, user != null ? user.trim() : "").apply();
        }

        @JavascriptInterface
        public int getSshPort() {
            SharedPreferences prefs = getSharedPreferences(PREFS_NAME, MODE_PRIVATE);
            return prefs.getInt(KEY_SSH_PORT, 22);
        }

        @JavascriptInterface
        public void saveSshPort(int port) {
            getSharedPreferences(PREFS_NAME, MODE_PRIVATE).edit()
                .putInt(KEY_SSH_PORT, port > 0 ? port : 22).apply();
        }

        @JavascriptInterface
        public String getSshPrivateKey() {
            SharedPreferences prefs = getSharedPreferences(PREFS_NAME, MODE_PRIVATE);
            return prefs.getString(KEY_SSH_PRIVATE_KEY, "");
        }

        @JavascriptInterface
        public void saveSshPrivateKey(String key) {
            getSharedPreferences(PREFS_NAME, MODE_PRIVATE).edit()
                .putString(KEY_SSH_PRIVATE_KEY, key != null ? key : "").apply();
        }

        @JavascriptInterface
        public void clearSshPrivateKey() {
            getSharedPreferences(PREFS_NAME, MODE_PRIVATE).edit()
                .remove(KEY_SSH_PRIVATE_KEY).apply();
        }

        @JavascriptInterface
        public String getSshKeyPassphrase() {
            SharedPreferences prefs = getSharedPreferences(PREFS_NAME, MODE_PRIVATE);
            return prefs.getString(KEY_SSH_KEY_PASSPHRASE, "");
        }

        @JavascriptInterface
        public void saveSshKeyPassphrase(String passphrase) {
            getSharedPreferences(PREFS_NAME, MODE_PRIVATE).edit()
                .putString(KEY_SSH_KEY_PASSPHRASE, passphrase != null ? passphrase : "").apply();
        }

        @JavascriptInterface
        public void clearSshKeyPassphrase() {
            getSharedPreferences(PREFS_NAME, MODE_PRIVATE).edit()
                .remove(KEY_SSH_KEY_PASSPHRASE).apply();
        }

        @JavascriptInterface
        public String getSshPassword() {
            SharedPreferences prefs = getSharedPreferences(PREFS_NAME, MODE_PRIVATE);
            return prefs.getString(KEY_SSH_PASSWORD, "");
        }

        @JavascriptInterface
        public void saveSshPassword(String password) {
            getSharedPreferences(PREFS_NAME, MODE_PRIVATE).edit()
                .putString(KEY_SSH_PASSWORD, password != null ? password : "").apply();
            // A password saved in the Clay Server tab replaces one typed when asked.
            if (password != null && !password.isEmpty()) {
                ClaySession.setTypedSshPassword(null);
            }
        }

        @JavascriptInterface
        public void clearSshPassword() {
            getSharedPreferences(PREFS_NAME, MODE_PRIVATE).edit()
                .remove(KEY_SSH_PASSWORD).apply();
        }

        /**
         * The clipboard's text, for Paste in Clay's own input menu (app.js
         * clayPasteIntoInput): the page can't read the clipboard in a WebView. Read on the UI
         * thread, where the clipboard service is safe to create on every Android version.
         */
        @JavascriptInterface
        public String getClipboardText() {
            AtomicReference<String> text = new AtomicReference<>("");
            CountDownLatch done = new CountDownLatch(1);
            runOnUiThread(() -> {
                try {
                    android.content.ClipboardManager cm =
                        (android.content.ClipboardManager) getSystemService(Context.CLIPBOARD_SERVICE);
                    android.content.ClipData clip = cm == null ? null : cm.getPrimaryClip();
                    if (clip != null && clip.getItemCount() > 0) {
                        CharSequence t = clip.getItemAt(0).coerceToText(MainActivity.this);
                        if (t != null) text.set(t.toString());
                    }
                } catch (RuntimeException e) {
                    android.util.Log.w("Clay", "getClipboardText: " + e);
                } finally {
                    done.countDown();
                }
            });
            try {
                done.await(2, TimeUnit.SECONDS);
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
            }
            return text.get();
        }

        @JavascriptInterface
        public void showToast(String message) {
            runOnUiThread(() -> {
                Toast.makeText(MainActivity.this, message, Toast.LENGTH_SHORT).show();
            });
        }

        @JavascriptInterface
        public void showErrorBanner(String message) {
            runOnUiThread(() -> {
                Toast.makeText(MainActivity.this, "JS ERROR: " + message, Toast.LENGTH_LONG).show();
            });
        }

        @JavascriptInterface
        public void connectWebSocket(int id, String url) {
            runOnUiThread(() -> {
                // Block connections until the user has configured a remote server. Local mode
                // needs no such configuration — choosing it in the run-mode chooser is itself
                // "configured" (buildVarInjectionScript already points the WebView at the
                // locally-running server by the time this fires).
                SharedPreferences prefs = getSharedPreferences(PREFS_NAME, MODE_PRIVATE);
                boolean isLocalMode = RUN_MODE_LOCAL.equals(prefs.getString(KEY_RUN_MODE, RUN_MODE_REMOTE));
                if (!isLocalMode && !prefs.getBoolean(KEY_SETUP_COMPLETE, false)) {
                    webView.evaluateJavascript(
                        "if (typeof openSettingsPopup === 'function') openSettingsPopup('clay-server');",
                        null);
                    return;
                }

                NativeWebSocket ws = new NativeWebSocket(MainActivity.this, new NativeWebSocket.WebSocketCallback() {
                    @Override
                    public void onOpen() {
                        runOnUiThread(() -> {
                            webView.evaluateJavascript(
                                "if (typeof onNativeWebSocketOpen === 'function') onNativeWebSocketOpen(" + id + ");", null);
                        });
                    }

                    @Override
                    public void onMessage(String message) {
                        // docs/design/PROTOCOL-ROADMAP.md Step 7: enqueue, then send a content-free
                        // "go pull" signal instead of pushing the message itself through
                        // evaluateJavascript(). See the wsMessageQueue field doc comment for
                        // why: back-to-back evaluateJavascript calls carrying data can execute
                        // out of order inside the WebView, which used to be able to reorder MUD
                        // output under load. The signal call below never carries data, so even
                        // if two signal calls themselves got coalesced/reordered, the next
                        // drainWsQueue() still drains the FIFO queue in the exact order frames
                        // were received.
                        wsMessageQueue.add(new WsQueueItem(id, message));
                        webView.post(() -> webView.evaluateJavascript(
                            "if (typeof onNativeWsQueueReady === 'function') onNativeWsQueueReady();",
                            null
                        ));
                    }

                    @Override
                    public void onClose(int code, String reason) {
                        runOnUiThread(() -> {
                            String escaped = reason != null ? reason.replace("\"", "\\\"") : "";
                            webView.evaluateJavascript(
                                "if (typeof onNativeWebSocketClose === 'function') onNativeWebSocketClose(" + id + ", " + code + ", \"" + escaped + "\");", null);
                        });
                    }

                    @Override
                    public void onError(String error) {
                        runOnUiThread(() -> {
                            String escaped = error != null ? error.replace("\"", "\\\"") : "Unknown error";
                            webView.evaluateJavascript(
                                "if (typeof onNativeWebSocketError === 'function') onNativeWebSocketError(" + id + ", \"" + escaped + "\");", null);
                        });
                    }

                    @Override
                    public void onCertMismatch(String hostPort, String oldFingerprint, String newFingerprint) {
                        // Distinct from onError(): offers the same "trust new certificate"
                        // remedy every other Clay client gives for a TOFU pin mismatch
                        // (showCertMismatchDialog() in app.js) instead of a generic failure
                        // message with no way to proceed short of "Clear ALL Pinned
                        // Certificates". This mismatch is on the app's own connection to the
                        // Clay server itself (CertPinning, local OkHttp trust store) - not the
                        // server-to-MUD-world mismatch that dialog handles, so there's no live
                        // WebSocket to relay a TrustCertificate message over; re-pinning has to
                        // happen entirely locally, then retry.
                        runOnUiThread(() -> {
                            new AlertDialog.Builder(MainActivity.this)
                                .setTitle("TLS Certificate Changed")
                                .setMessage("The certificate for " + hostPort + " no longer matches the one "
                                    + "pinned on first connect. This could mean the server was reinstalled, "
                                    + "or that someone is intercepting your connection.\n\n"
                                    + "Old: " + oldFingerprint + "\nNew: " + newFingerprint)
                                .setCancelable(true)
                                .setNegativeButton("Cancel", (dialog, which) -> {
                                    webView.evaluateJavascript(
                                        "if (typeof onNativeWebSocketError === 'function') onNativeWebSocketError(" + id + ", \"Certificate verification failed\");",
                                        null);
                                })
                                .setPositiveButton("Trust New Certificate", (dialog, which) -> {
                                    CertPinning.trustNewFingerprint(MainActivity.this, hostPort, newFingerprint);
                                    NativeWebSocket retryWs = nativeWebSockets.get(id);
                                    // A certificate is never asked about through the SSH tunnel
                                    // (plain ws:// to its local end), so this is a direct connection.
                                    if (retryWs != null) {
                                        String retryAuthKey = getSharedPreferences(PREFS_NAME, MODE_PRIVATE)
                                            .getString(KEY_AUTH_KEY, "");
                                        retryWs.connect(url, retryAuthKey);
                                    }
                                })
                                .show();
                        });
                    }
                });

                nativeWebSockets.put(id, ws);
                String authKey = prefs.getString(KEY_AUTH_KEY, "");
                // Through this app's SSH tunnel: the proxy's token first (no knock).
                SshProxyManager proxy = sshProxyManager();
                byte[] proxyToken = proxy != null && proxy.isRunning() && urlTargetsLocalPort(url, proxy.getLocalPort())
                    ? proxy.getToken() : null;
                if (proxyToken != null) {
                    ws.connectThroughSshProxy(url, proxyToken);
                } else {
                    ws.connect(url, authKey);
                }
                android.util.Log.i("Clay", "connectWebSocket [" + id + "] " + url);
            });
        }

        @JavascriptInterface
        public void sendWebSocketMessage(int id, String message) {
            NativeWebSocket ws = nativeWebSockets.get(id);
            if (ws != null) ws.send(message);
        }

        @JavascriptInterface
        public void closeWebSocket(int id) {
            NativeWebSocket ws = nativeWebSockets.remove(id);
            if (ws != null) {
                ws.clearCallback();
                ws.close();
                android.util.Log.i("Clay", "closeWebSocket [" + id + "]");
            }
        }

        @JavascriptInterface
        public void closeOtherWebSockets(int winnerId) {
            for (java.util.Map.Entry<Integer, NativeWebSocket> entry : nativeWebSockets.entrySet()) {
                if (entry.getKey() != winnerId) {
                    entry.getValue().clearCallback();
                    entry.getValue().close();
                    android.util.Log.i("Clay", "closeWebSocket [" + entry.getKey() + "] (lost race to " + winnerId + ")");
                }
            }
            nativeWebSockets.entrySet().removeIf(e -> e.getKey() != winnerId);
        }

        @JavascriptInterface
        public boolean hasNativeWebSocket() {
            return true;
        }

        // docs/design/PROTOCOL-ROADMAP.md Step 7: pull side of the ordered-queue relay. Called by JS in
        // response to the onNativeWsQueueReady() "go pull" signal (see wsMessageQueue's doc
        // comment above and the onMessage() override in connectWebSocket()). Atomically drains
        // every message queued since the last drain and returns them as a JSON array of
        // [id, message] pairs, oldest first — a burst of N queued frames costs one JS<->Java
        // round trip instead of N evaluateJavascript calls, and ordering is now structurally
        // guaranteed by draining a single FIFO queue via a synchronous method call rather than
        // relying on evaluateJavascript's execution order. `message` is the raw JSON text
        // received from the WebSocket verbatim - no base64 needed on this path, since
        // evaluateJavascript is no longer used to carry the payload (org.json.JSONArray/
        // JSONObject handles all string escaping for safe embedding in the returned JSON text).
        @JavascriptInterface
        public String drainWsQueue() {
            org.json.JSONArray batch = new org.json.JSONArray();
            WsQueueItem item;
            while ((item = wsMessageQueue.poll()) != null) {
                org.json.JSONArray pair = new org.json.JSONArray();
                pair.put(item.id);
                pair.put(item.message);
                batch.put(pair);
            }
            return batch.toString();
        }

        // Called by app.js's connect() before every SSH-mode WS dial (see window.SSH_MODE,
        // injected by buildVarInjectionScript()). Returns true only if the tunnel process is
        // actually alive right now; if it's dead, kicks off restartSshTunnel() (fresh
        // ephemeral port pushed back via updateSshTunnelPort() -> forceReconnect()) and
        // returns false so app.js defers this cycle instead of dialing a dead port. Must stay
        // cheap/non-blocking — isRunning() is just a process.isAlive() check, no TCP probe
        // here (that would risk NetworkOnMainThread / adding latency to every reconnect
        // attempt). restartSshTunnel() is already safe to call off the UI thread (see its
        // other callers: the network-change callback above calls it directly too), so no
        // runOnUiThread hop is needed.
        @JavascriptInterface
        public boolean ensureSshTunnelReady() {
            SharedPreferences prefs = getSharedPreferences(PREFS_NAME, MODE_PRIVATE);
            if (!RUN_MODE_REMOTE.equals(prefs.getString(KEY_RUN_MODE, RUN_MODE_REMOTE))
                || !prefs.getBoolean(KEY_SSH_ENABLED, false)) {
                return true; // not in SSH mode - nothing to gate
            }
            if (ClaySession.isSshProxyRunning()) {
                return true;
            }
            android.util.Log.i("Clay", "ensureSshTunnelReady: tunnel down, triggering restart");
            restartSshTunnel(true);
            return false;
        }

        @JavascriptInterface
        public boolean isSettingsConfigured() {
            SharedPreferences prefs = getSharedPreferences(PREFS_NAME, MODE_PRIVATE);
            // app.js's connect() gates its entire flow on this before even attempting a
            // WebSocket — local mode needs no remote host/port configuration, so it always
            // counts as configured (same reasoning as the connectWebSocket() gate below).
            if (RUN_MODE_LOCAL.equals(prefs.getString(KEY_RUN_MODE, RUN_MODE_REMOTE))) {
                return true;
            }
            return prefs.getBoolean(KEY_SETUP_COMPLETE, false);
        }

        @JavascriptInterface
        public String getConnectionInfo() {
            SharedPreferences prefs = getSharedPreferences(PREFS_NAME, MODE_PRIVATE);
            // No host until the user gives one: a fresh install used to offer the
            // developer's own addresses here, filled into both Host boxes.
            String localHost = prefs.getString(KEY_SERVER_HOST, "");
            String remoteHost = prefs.getString(KEY_REMOTE_HOSTNAME, "");
            int port = prefs.getInt(KEY_SERVER_PORT, 9000);
            return "{\"localHost\":\"" + localHost.replace("\"", "") +
                   "\",\"remoteHost\":\"" + remoteHost.replace("\"", "") +
                   "\",\"port\":" + port + "}";
        }

        @JavascriptInterface
        public void saveConnectionSettings(String host, String port, String remoteHostname) {
            SharedPreferences prefs = getSharedPreferences(PREFS_NAME, MODE_PRIVATE);
            SharedPreferences.Editor editor = prefs.edit();
            editor.putString(KEY_SERVER_HOST, host != null ? host : "");
            try { editor.putInt(KEY_SERVER_PORT, Integer.parseInt(port != null ? port.trim() : "9000")); }
            catch (NumberFormatException e) { editor.putInt(KEY_SERVER_PORT, 9000); }
            String remote = remoteHostname != null ? remoteHostname.trim() : "";
            editor.putString(KEY_REMOTE_HOSTNAME, remote);
            editor.putBoolean(KEY_ADVANCED_ENABLED, !remote.isEmpty());
            editor.putBoolean(KEY_SETUP_COMPLETE, true);
            editor.apply();
        }

        @JavascriptInterface
        public void saveThemeCss(String cssVars) {
            getSharedPreferences(PREFS_NAME, MODE_PRIVATE).edit()
                .putString(KEY_CACHED_THEME_CSS, cssVars).apply();
        }

        /** The theme's background colour and whether it is a light theme (app.js
         *  applyThemeAppearance, from the page's own luminance rule): the system bars
         *  and the connecting overlay follow it, now and at the next cold start. */
        @JavascriptInterface
        public void setThemeAppearance(String bgHex, boolean light) {
            Integer color = parseHexColor(bgHex);
            if (color == null) return;
            getSharedPreferences(PREFS_NAME, MODE_PRIVATE).edit()
                .putInt(KEY_THEME_BG, color).putBoolean(KEY_THEME_LIGHT, light).apply();
            final int c = color;
            runOnUiThread(() -> applyThemeAppearance(c, light));
        }

        /** A live shell world is (or is no longer) current: the soft keyboard types a
         *  letter at a time there instead of composing words (ClayWebView). */
        @JavascriptInterface
        public void setShellKeyboard(boolean on) {
            runOnUiThread(() -> {
                if (webView instanceof ClayWebView) ((ClayWebView) webView).setCharInput(on);
            });
        }

        @JavascriptInterface
        public void openExternalUrl(String url) {
            runOnUiThread(() -> {
                try {
                    Intent intent = new Intent(Intent.ACTION_VIEW, android.net.Uri.parse(url));
                    startActivity(intent);
                } catch (Exception e) {
                    android.util.Log.w("Clay", "openExternalUrl failed: " + e.getMessage());
                }
            });
        }

        @JavascriptInterface
        public void reloadPage() {
            runOnUiThread(() -> {
                // Close all WebSocket connections
                for (NativeWebSocket ws : nativeWebSockets.values()) { ws.clearCallback(); ws.close(); }
                nativeWebSockets.clear();
                // Clear cache for a true hard refresh
                webView.clearCache(true);
                // A window reloads its own page; the session is the main window's.
                if (isWindowActivity()) {
                    loadWindowInterface();
                    return;
                }
                // Reload — restarts the local server first if the run mode just changed (see
                // saveSettingsAll()'s 'clay-server' tab in app.js, which calls this after saving),
                // otherwise just a normal reload/resync.
                reloadInterfaceRespectingRunMode();
            });
        }
    }

    /** "#rgb" or "#rrggbb" as an opaque ARGB int, or null. */
    private static Integer parseHexColor(String hex) {
        if (hex == null) return null;
        String h = hex.trim();
        if (!h.startsWith("#")) return null;
        h = h.substring(1);
        if (h.length() == 3) {
            h = "" + h.charAt(0) + h.charAt(0) + h.charAt(1) + h.charAt(1) + h.charAt(2) + h.charAt(2);
        }
        if (h.length() != 6) return null;
        try {
            return 0xFF000000 | Integer.parseInt(h, 16);
        } catch (NumberFormatException e) {
            return null;
        }
    }

    /** Let the page use the strip beside a camera on the screen's short edge, which in
     *  landscape was left black (user request 2026-12-13; no setting, Android only). The
     *  theme lets the window into it (windowLayoutInDisplayCutoutMode=shortEdges, which is
     *  enough on Android 9 and 10), but from Android 11 the window's own padding counts the
     *  camera's strip along with the status bar, the navigation bar and an adjustResize
     *  keyboard, so the page stayed out of it. Here the page's container takes the bars and
     *  the keyboard as padding itself and leaves the strip to the page; the camera hole then
     *  sits over a little of it. In portrait the camera is inside the status bar, so nothing
     *  changes there. The insets stop here, as they did when the window's own padding took
     *  them: passed on, they reached the views inside and woke an old listener on the WebView
     *  that put the keyboard straight back up whenever it went down, and the keyboard bounced
     *  at every tap (user report 2026-12-14, v1.8.14). The page follows the keyboard by its
     *  own size. */
    private void layOutBesideTheCamera() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) return;
        android.view.View content = findViewById(android.R.id.content);
        if (content == null) return;
        androidx.core.view.WindowCompat.setDecorFitsSystemWindows(getWindow(), false);
        androidx.core.view.ViewCompat.setOnApplyWindowInsetsListener(content, (v, insets) -> {
            androidx.core.graphics.Insets pad = insets.getInsets(
                androidx.core.view.WindowInsetsCompat.Type.systemBars()
                | androidx.core.view.WindowInsetsCompat.Type.ime());
            v.setPadding(pad.left, pad.top, pad.right, pad.bottom);
            return androidx.core.view.WindowInsetsCompat.CONSUMED;
        });
    }

    /** Paint the chrome around the page in the theme's colours: the status and navigation
     *  bars and the window ground in its background, with dark bar icons on a light theme,
     *  and the connecting overlay in the same ground with text that reads on it. Called
     *  from onCreate with the remembered theme and from the page whenever it changes. */
    private void applyThemeAppearance(int bg, boolean light) {
        android.view.Window w = getWindow();
        if (w == null) return;
        w.setStatusBarColor(bg);
        w.setNavigationBarColor(bg);
        w.getDecorView().setBackgroundColor(bg);
        android.view.View root = findViewById(android.R.id.content);
        if (root != null) root.setBackgroundColor(bg);
        androidx.core.view.WindowInsetsControllerCompat controller =
            new androidx.core.view.WindowInsetsControllerCompat(w, w.getDecorView());
        controller.setAppearanceLightStatusBars(light);
        controller.setAppearanceLightNavigationBars(light);
        if (connectingOverlay != null) connectingOverlay.setBackgroundColor(bg);
        int text = light ? 0xFF1F1B17 : 0xFFD0CCD6;
        int muted = light ? 0xFF6F655A : 0xFF908A9A;
        if (connectingText != null) connectingText.setTextColor(text);
        if (connectingUrl != null) connectingUrl.setTextColor(muted);
        if (connectingCancelBtn != null) connectingCancelBtn.setTextColor(text);
    }

    /** The theme remembered from the last run (none on a fresh install: the layout's
     *  dark defaults stay). */
    private void applyRememberedThemeAppearance() {
        SharedPreferences prefs = getSharedPreferences(PREFS_NAME, MODE_PRIVATE);
        if (!prefs.contains(KEY_THEME_BG)) return;
        applyThemeAppearance(prefs.getInt(KEY_THEME_BG, 0xFF0E1220), prefs.getBoolean(KEY_THEME_LIGHT, false));
    }

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        activityCreateCount++;
        recordLifecycle("onCreate", "activityCreateCount=" + activityCreateCount
            + " savedInstanceState=" + (savedInstanceState == null ? "null" : "present")
            + " localServerRunning=" + ClaySession.isLocalServerRunning()
            + " sshProxyRunning=" + ClaySession.isSshProxyRunning()
            + (activityCreateCount > 1
                ? " (Activity recreated, process survived)"
                : " (fresh process)"));
        setContentView(R.layout.activity_main);
        AppUpdate.cleanUp(this);
        layOutBesideTheCamera();
        getOnBackPressedDispatcher().addCallback(this, new OnBackPressedCallback(true) {
            @Override
            public void handleOnBackPressed() {
                onBack();
            }
        });

        // getNoBackupFilesDir() is never included in any backup (Auto Backup, ADB, OEM).
        // If this flag is absent it is a true fresh install — clear any restored prefs so
        // the first-launch setup page always appears when no real configuration has been done.
        java.io.File installFlag = new java.io.File(getNoBackupFilesDir(), "installed.v1");
        if (!installFlag.exists()) {
            getSharedPreferences(PREFS_NAME, MODE_PRIVATE).edit().clear().apply();
            try { installFlag.createNewFile(); } catch (java.io.IOException ignored) {}
        }

        // Create notification channels first
        createNotificationChannel();
        createServiceNotificationChannel();

        webView = findViewById(R.id.webView);
        connectingOverlay = findViewById(R.id.connectingOverlay);
        connectingText = findViewById(R.id.connectingText);
        connectingUrl = findViewById(R.id.connectingUrl);
        connectingCancelBtn = findViewById(R.id.connectingCancelBtn);
        applyRememberedThemeAppearance();
        connectingCancelBtn.setOnClickListener(v -> {
            connectCancelled = true;
            hideConnectingOverlay();
            webView.evaluateJavascript(
                "if (typeof openSettingsPopup === 'function') openSettingsPopup('clay-server');",
                null);
        });
        // Seed the keyboard-force state before the WebView is even configured: the setting
        // comes from cached prefs (real value arrives later via the first settings sync /
        // setKeyboardForceActive() call), but hardware-keyboard presence is knowable right
        // now from the current Configuration, so it's not left defaulting to "absent".
        hardwareKeyboardAttached = isHardwareKeyboardAttached(getResources().getConfiguration());
        screenOrientation = getResources().getConfiguration().orientation;
        // A screen reader moves the focus itself: never pull it back to the input for one.
        keyboardForceActive = getSharedPreferences(PREFS_NAME, MODE_PRIVATE).getBoolean(KEY_KEYBOARD_ALWAYS_VISIBLE, true) && !hardwareKeyboardAttached && !isScreenReaderRunning();
        if (webView instanceof ClayWebView) ((ClayWebView) webView).setHardwareKeyboard(hardwareKeyboardAttached);
        applyKeyboardForce(keyboardForceActive);
        mouseAttached = isMouseAttached();
        inputManager = (android.hardware.input.InputManager) getSystemService(Context.INPUT_SERVICE);
        if (inputManager != null) {
            inputManager.registerInputDeviceListener(inputDeviceListener, new Handler(Looper.getMainLooper()));
        }
        // /version's Local line in Run on Server asks the bundled Clay for its build: ask it
        // now, off the UI thread, so the first /version needn't wait for it.
        if (!RUN_MODE_LOCAL.equals(getSharedPreferences(PREFS_NAME, MODE_PRIVATE).getString(KEY_RUN_MODE, RUN_MODE_REMOTE))) {
            ClayVersion.warm(this);
        }

        setupWebView();

        // A second window: the session is already up (the main window started it) - just
        // the page, in window mode.
        if (isWindowActivity()) {
            loadWindowInterface();
            return;
        }

        // Start permission flow - will call proceedAfterPermissions when done
        isInitialLoadPending = true;
        startPermissionFlow();
    }

    /** This phone's IPv4 addresses on its networks (Wi-Fi, Ethernet, a hotspot): not loopback,
     *  not link-local. What another device types to reach Allow Other Devices. */
    private static java.util.List<String> localNetworkAddresses() {
        java.util.List<String> out = new java.util.ArrayList<>();
        try {
            java.util.Enumeration<java.net.NetworkInterface> ifs = java.net.NetworkInterface.getNetworkInterfaces();
            if (ifs == null) return out;
            for (java.net.NetworkInterface nif : java.util.Collections.list(ifs)) {
                if (!nif.isUp() || nif.isLoopback()) continue;
                for (java.net.InetAddress a : java.util.Collections.list(nif.getInetAddresses())) {
                    if (a instanceof java.net.Inet4Address && !a.isLoopbackAddress() && !a.isLinkLocalAddress()) {
                        String host = a.getHostAddress();
                        if (host != null && !out.contains(host)) out.add(host);
                    }
                }
            }
        } catch (java.net.SocketException e) {
            android.util.Log.w("Clay", "Listing network addresses failed: " + e.getMessage());
        }
        return out;
    }

    /** In Run on This Phone, the local server isn't running (its last start failed, e.g. its
     *  port was taken) or runs with another Allow Other Devices setting than the saved one, so
     *  it must (re)start to follow the saved settings. */
    private boolean localServerNeedsRestart(SharedPreferences prefs) {
        if (!RUN_MODE_LOCAL.equals(prefs.getString(KEY_RUN_MODE, RUN_MODE_REMOTE))) return false;
        LocalServerManager m = localServerManager();
        return m == null || !m.isRunning()
            || !LocalServerManager.configSnapshot(prefs).equals(m.startedConfig());
    }

    /** newConfig.keyboard != KEYBOARD_NOKEYS alone isn't enough — some devices report a
     *  QWERTY "keyboard" type even with none physically attached; hardKeyboardHidden is the
     *  actual "is it physically available right now" signal (NO = available/slid-out). */
    private static boolean isHardwareKeyboardAttached(android.content.res.Configuration cfg) {
        return cfg.keyboard != android.content.res.Configuration.KEYBOARD_NOKEYS
            && cfg.hardKeyboardHidden == android.content.res.Configuration.HARDKEYBOARDHIDDEN_NO;
    }

    /** A real (not virtual) input device that drives a mouse pointer: a USB or Bluetooth mouse,
     *  or a keyboard cover's trackpad. SOURCE_MOUSE shares its class bits with the touchscreen,
     *  so the whole value is compared, not any overlap. */
    private static boolean isMouseAttached() {
        for (int id : android.view.InputDevice.getDeviceIds()) {
            android.view.InputDevice dev = android.view.InputDevice.getDevice(id);
            if (dev == null || dev.isVirtual()) continue;
            int mouse = android.view.InputDevice.SOURCE_MOUSE;
            if ((dev.getSources() & mouse) == mouse) return true;
        }
        return false;
    }

    /** Re-scan after InputManager reports a device added, removed or changed; tell the page
     *  only when the answer changed. */
    private void refreshMouseAttached() {
        boolean attached = isMouseAttached();
        if (attached == mouseAttached) return;
        mouseAttached = attached;
        if (webView != null) {
            webView.evaluateJavascript(
                "if (typeof window.onHardwareMouseChanged === 'function') window.onHardwareMouseChanged("
                    + attached + ");", null);
        }
    }

    /** Apply (or release) the forced-visible soft keyboard state. Must run on the UI thread.
     *  `active` is the fully-resolved verdict from app.js's keyboardForceEnabled() (setting AND
     *  device mode AND !hardwareKeyboardPresent already folded in) — this method just obeys it,
     *  except it additionally actively hides the IME when force is off *because a hardware
     *  keyboard is attached* (hardwareKeyboardAttached, tracked independently in Java), as
     *  opposed to merely because the user turned the setting off, where the IME is left alone
     *  rather than being yanked out from under someone mid-interaction. With a hardware
     *  keyboard it is never forced, whatever the page last said, and the window's mode hides
     *  the IME whenever the window gets the focus: UNSPECIFIED with adjustResize lets Android
     *  put it up for the focused field when the window opens. A tap on a field is the page's
     *  part (app.js quietOnScreenKeyboard): a WebView can't be told not to ask for the IME. */
    private void applyKeyboardForce(boolean active) {
        active = active && !hardwareKeyboardAttached;
        keyboardForceActive = active;
        if (webView == null) return;
        androidx.core.view.WindowInsetsControllerCompat controller =
            new androidx.core.view.WindowInsetsControllerCompat(getWindow(), webView);
        if (active) {
            getWindow().setSoftInputMode(
                android.view.WindowManager.LayoutParams.SOFT_INPUT_STATE_ALWAYS_VISIBLE
                | android.view.WindowManager.LayoutParams.SOFT_INPUT_ADJUST_RESIZE);
            controller.show(androidx.core.view.WindowInsetsCompat.Type.ime());
        } else {
            getWindow().setSoftInputMode(
                (hardwareKeyboardAttached
                    ? android.view.WindowManager.LayoutParams.SOFT_INPUT_STATE_ALWAYS_HIDDEN
                    : android.view.WindowManager.LayoutParams.SOFT_INPUT_STATE_UNSPECIFIED)
                | android.view.WindowManager.LayoutParams.SOFT_INPUT_ADJUST_RESIZE);
            if (hardwareKeyboardAttached) {
                controller.hide(androidx.core.view.WindowInsetsCompat.Type.ime());
            }
        }
    }

    private void startPermissionFlow() {
        // Step 1: Check notification permission
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            if (ContextCompat.checkSelfPermission(this, Manifest.permission.POST_NOTIFICATIONS)
                    != PackageManager.PERMISSION_GRANTED) {
                // Need to request - callback will continue the flow
                ActivityCompat.requestPermissions(this,
                    new String[]{Manifest.permission.POST_NOTIFICATIONS},
                    NOTIFICATION_PERMISSION_REQUEST);
                return; // Wait for callback
            }
        }
        notificationPermissionDone = true;
        // Battery optimization exemption is no longer requested here - see
        // checkBatteryOptimization()'s doc comment. Startup proceeds straight to loading the
        // interface once notification permission is resolved.
        finishPermissionFlow();
    }

    // Requests exemption from battery optimization (Doze mode), lazily: only called the first
    // time the user actually starts a persistent background connection (from
    // startBackgroundService()), not unconditionally at app startup. `onDone` runs once the
    // exemption is either already granted, just granted/denied by the user, or unsupported on
    // this device - i.e. it's always eventually invoked exactly once per call.
    private void checkBatteryOptimization(Runnable onDone) {
        if (batteryOptimizationDone) {
            onDone.run();
            return;
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) {
            PowerManager pm = (PowerManager) getSystemService(POWER_SERVICE);
            String packageName = getPackageName();
            if (pm != null && !pm.isIgnoringBatteryOptimizations(packageName)) {
                // Need to request - answered in onBatteryOptimizationAnswered()
                Intent intent = new Intent();
                intent.setAction(Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS);
                intent.setData(Uri.parse("package:" + packageName));
                try {
                    pendingBatteryOptCallback = onDone;
                    batteryOptimizationRequest.launch(intent);
                    return; // Wait for the answer
                } catch (Exception e) {
                    // Device doesn't support this intent
                    Toast.makeText(this,
                        "Please disable battery optimization for Clay in Settings",
                        Toast.LENGTH_LONG).show();
                }
            }
        }
        batteryOptimizationDone = true;
        onDone.run();
    }

    private void finishPermissionFlow() {
        if (!permissionsHandled) {
            permissionsHandled = true;
            isInitialLoadPending = false;
            proceedAfterPermissions();
        }
    }

    @Override
    public void onRequestPermissionsResult(int requestCode, String[] permissions, int[] grantResults) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults);
        if (requestCode == NOTIFICATION_PERMISSION_REQUEST) {
            notificationPermissionDone = true;
            finishPermissionFlow();
        }
    }

    /** Import Picture: the chooser's answer. */
    private void onPicturesPicked(ActivityResult result) {
        // Every picked picture (several come as ClipData, which
        // FileChooserParams.parseResult ignores). A cancel must still answer, or the
        // page's file input never opens again.
        final android.webkit.ValueCallback<Uri[]> callback = pictureChooserCallback;
        pictureChooserCallback = null;
        if (callback == null) return;
        final java.util.List<Uri> picked = new java.util.ArrayList<>();
        Intent data = result.getData();
        if (result.getResultCode() == RESULT_OK && data != null) {
            if (data.getClipData() != null) {
                android.content.ClipData clip = data.getClipData();
                for (int i = 0; i < clip.getItemCount(); i++) {
                    picked.add(clip.getItemAt(i).getUri());
                }
            } else if (data.getData() != null) {
                picked.add(data.getData());
            }
        }
        if (picked.isEmpty()) {
            callback.onReceiveValue(null);
            return;
        }
        // The page reads a picture in slices, and WebView can't slice a File backed by
        // the photo picker's content:// link ("NotReadableError"): hand it a copy in
        // this app's cache instead, off the UI thread (a photo can be megabytes).
        new Thread(() -> {
            final Uri[] copies = copyPickedPictures(picked);
            runOnUiThread(() -> callback.onReceiveValue(copies));
        }).start();
    }

    /** The battery optimization dialog was answered, either way. */
    private void onBatteryOptimizationAnswered() {
        batteryOptimizationDone = true;
        Runnable callback = pendingBatteryOptCallback;
        pendingBatteryOptCallback = null;
        if (callback != null) {
            callback.run();
        }
    }

    /** Import Picture: the picked pictures copied into cache/picked/ (the last pick's
     *  copies are removed first), under their own names, as file:// links. */
    private Uri[] copyPickedPictures(java.util.List<Uri> sources) {
        java.io.File dir = new java.io.File(getCacheDir(), "picked");
        deleteTree(dir);
        java.util.List<Uri> out = new java.util.ArrayList<>();
        int n = 0;
        for (Uri uri : sources) {
            n++;
            String name = null;
            try (android.database.Cursor c = getContentResolver().query(uri,
                    new String[] { android.provider.OpenableColumns.DISPLAY_NAME }, null, null, null)) {
                if (c != null && c.moveToFirst()) name = c.getString(0);
            } catch (Exception ignored) { }
            if (name == null || name.isEmpty()) name = "picture";
            name = name.replace('/', '_');
            // A folder per picture keeps each one's own name (two picks may share one).
            java.io.File sub = new java.io.File(dir, String.valueOf(n));
            sub.mkdirs();
            java.io.File copy = new java.io.File(sub, name);
            try (java.io.InputStream in = getContentResolver().openInputStream(uri);
                 java.io.OutputStream os = new java.io.FileOutputStream(copy)) {
                if (in == null) continue;
                byte[] buf = new byte[64 * 1024];
                int r;
                while ((r = in.read(buf)) > 0) os.write(buf, 0, r);
                out.add(Uri.fromFile(copy));
            } catch (Exception e) {
                android.util.Log.w("Clay", "Import Picture: couldn't copy " + uri + ": " + e);
            }
        }
        return out.isEmpty() ? null : out.toArray(new Uri[0]);
    }

    private static void deleteTree(java.io.File f) {
        java.io.File[] children = f.listFiles();
        if (children != null) {
            for (java.io.File c : children) deleteTree(c);
        }
        f.delete();
    }

    // Guards against proceedAfterPermissions() running twice: onResume()/onNewIntent() can fire
    // while it's already in flight (e.g. the notification/battery permission dialogs themselves
    // cycle the Activity through onPause/onResume), which used to race a plain loadInterface()
    // call against the run-mode chooser — loading with stale/default vars and no mode decided
    // yet. checkAndLoadInterface() now routes through this method instead of loadInterface()
    // directly, and this flag makes repeat entry a safe no-op.
    private boolean runModeFlowStarted = false;
    // The run mode actually applied by the last completed proceedAfterPermissions() /
    // startLocalServerThenLoadInterface() / loadInterfaceForRemoteMode(). Compared against the
    // live pref in onNewIntent() (see reloadIfRunModeChanged()) to detect a mode switch made from
    // Settings, since that path reuses this Activity instance rather than a fresh onCreate().

    private void proceedAfterPermissions() {
        if (runModeFlowStarted) {
            return;
        }
        runModeFlowStarted = true;
        SharedPreferences prefs = getSharedPreferences(PREFS_NAME, MODE_PRIVATE);
        if (!prefs.contains(KEY_RUN_MODE)) {
            showRunModeChooser();
        } else if (RUN_MODE_LOCAL.equals(prefs.getString(KEY_RUN_MODE, RUN_MODE_REMOTE))) {
            startLocalServerThenLoadInterface();
        } else {
            loadInterfaceForRemoteMode();
        }
    }

    // First-launch chooser: run Clay's own server on this phone, or connect to one running
    // elsewhere. Not cancelable — the app needs an explicit choice before it can proceed.
    // Also reachable later from the clay-server settings tab to change the choice.
    private void showRunModeChooser() {
        new AlertDialog.Builder(this)
            .setTitle("How do you want to run Clay?")
            .setMessage("Clay can run entirely on this phone, with no separate server needed, " +
                "or connect to a Clay server running elsewhere. You can change this later in Settings.")
            .setCancelable(false)
            .setPositiveButton("Run on This Phone", (dialog, which) -> {
                getSharedPreferences(PREFS_NAME, MODE_PRIVATE).edit()
                    .putString(KEY_RUN_MODE, RUN_MODE_LOCAL).apply();
                startLocalServerThenLoadInterface();
            })
            .setNegativeButton("Connect to a Server", (dialog, which) -> {
                getSharedPreferences(PREFS_NAME, MODE_PRIVATE).edit()
                    .putString(KEY_RUN_MODE, RUN_MODE_REMOTE).apply();
                loadInterfaceForRemoteMode();
            })
            .show();
    }

    private void loadInterfaceForRemoteMode() {
        ClaySession.setLastAppliedRunMode(RUN_MODE_REMOTE);
        SharedPreferences prefs = getSharedPreferences(PREFS_NAME, MODE_PRIVATE);
        if (prefs.getBoolean(KEY_SSH_ENABLED, false)) {
            startSshProxyThenLoadInterface();
        } else {
            ClaySession.setLastAppliedSshConfigSnapshot(null);
            loadInterface();
        }
    }

    // How many total SSH connect attempts (each attempt = one raceSshProxyStart() call, itself
    // possibly racing two candidate hosts) before giving up and showing showSshFailedDialog().
    // No added delay between attempts - each attempt already has its own internal readiness
    // timeout (SshProxyManager.READY_TIMEOUT_MS), so a genuinely unreachable host still takes a
    // while overall, but nothing artificial is added on top of that.
    private static final int SSH_MAX_ATTEMPTS = 3;

    // Establishes the SSH tunnel (spawn + readiness poll, both blocking) on a worker thread,
    // then loads the WebView pointed at the local proxy port — mirrors
    // startLocalServerThenLoadInterface()'s structure exactly; buildVarInjectionScript() reads
    // sshProxyManager's local port once it's running, so the WebView must not load before this
    // completes. When "Remote Hostname" (the same Advanced field the direct/non-SSH path races
    // against "Server Host") is set and differs from "Server Host", races an SSH tunnel to BOTH
    // simultaneously via raceSshProxyStart() and keeps whichever comes up first — mirroring the
    // direct path's parallel host race in app.js (buildCandidates()/connect()/handleAttemptWin()).
    // Retries up to SSH_MAX_ATTEMPTS times; on total failure, does NOT fall back to a direct
    // connection (SSH being enabled means only SSH is ever attempted) - instead shows
    // showSshFailedDialog() with a real error and Retry/Cancel actions.
    private void startSshProxyThenLoadInterface() {
        SharedPreferences prefs = getSharedPreferences(PREFS_NAME, MODE_PRIVATE);
        ClaySession.setLastAppliedSshConfigSnapshot(sshConfigSnapshot(prefs));
        final String sshUser = prefs.getString(KEY_SSH_USER, "");
        final String sshHost = prefs.getString(KEY_SERVER_HOST, "");
        final String sshRemoteHost = prefs.getString(KEY_REMOTE_HOSTNAME, "");
        final int sshPort = prefs.getInt(KEY_SSH_PORT, 22);
        final String privateKeyPem = prefs.getString(KEY_SSH_PRIVATE_KEY, "");
        final String keyPassphrase = prefs.getString(KEY_SSH_KEY_PASSPHRASE, "");
        final String password = sshPasswordToUse(prefs);
        runOnUiThread(() -> showConnectingOverlay("Establishing SSH tunnel..."));
        new Thread(() -> {
            SshProxyManager winner = null;
            SshRaceResult lastResult = null;
            for (int attempt = 1; attempt <= SSH_MAX_ATTEMPTS && winner == null; attempt++) {
                lastResult = raceSshProxyStart(sshUser, sshHost, sshRemoteHost, sshPort,
                    privateKeyPem, keyPassphrase, password);
                winner = lastResult.winner;
                if (winner == null) {
                    android.util.Log.w("Clay", "SSH connect attempt " + attempt + "/"
                        + SSH_MAX_ATTEMPTS + " failed: " + lastResult.errors);
                }
                // A password is wanted: asking again with the same one would only count
                // against the account.
                if (winner == null && lastResult.passwordWanted) {
                    break;
                }
            }
            if (winner != null) {
                sshNewHostKeySeen = null;
                ClaySession.setSshProxy(winner);
                android.util.Log.i("Clay", "SSH proxy ready on port " + winner.getLocalPort());
                runOnUiThread(this::loadInterface);
            } else if (lastResult.passwordWanted) {
                ClaySession.setSshProxy(null);
                // The host key a first connection pinned is shown on every question until a
                // login succeeds (the later connections no longer see the host as new).
                if (lastResult.newHostKey != null) {
                    sshNewHostKeySeen = lastResult.newHostKey;
                }
                final boolean refused = lastResult.passwordRefused;
                final String hostKey = sshNewHostKeySeen;
                runOnUiThread(() -> {
                    hideConnectingOverlay();
                    showSshPasswordDialog(sshUser + "@" + sshHost, refused, hostKey);
                });
            } else {
                ClaySession.setSshProxy(null);
                final String message = summarizeSshErrors(lastResult.errors);
                runOnUiThread(() -> {
                    hideConnectingOverlay();
                    showSshFailedDialog(message);
                });
            }
        }, "ClaySshProxyStart").start();
    }

    /** Winning manager (or null) plus per-candidate error strings from a raceSshProxyStart() call. */
    private static class SshRaceResult {
        final SshProxyManager winner;
        final java.util.List<String> errors;
        // No winner because the SSH login wants a password (none given, or refused).
        boolean passwordWanted;
        boolean passwordRefused;
        String newHostKey;
        SshRaceResult(SshProxyManager winner, java.util.List<String> errors) {
            this.winner = winner;
            this.errors = errors;
        }

        SshRaceResult noting(SshProxyManager... managers) {
            for (SshProxyManager m : managers) {
                if (m.passwordWanted()) {
                    passwordWanted = true;
                    passwordRefused |= m.passwordRefused();
                    if (newHostKey == null) newHostKey = m.newHostKey();
                }
            }
            return this;
        }
    }

    /**
     * The SSH password a tunnel start uses: the one typed when the app asked, for the life of
     * this process, else the one saved in the Clay Server tab (empty for none).
     */
    // The host key's fingerprint a first SSH connection pinned, until a login succeeds.
    private volatile String sshNewHostKeySeen;

    private String sshPasswordToUse(SharedPreferences prefs) {
        String typed = ClaySession.typedSshPassword();
        return typed != null ? typed : prefs.getString(KEY_SSH_PASSWORD, "");
    }

    /**
     * The SSH login wants a password (user request 2026-12-12: none saved and no key accepted,
     * or the one given refused): asked here, as `ssh` asks on a terminal, with the host key's
     * fingerprint when this was the first connection to it. Kept for this process only
     * (ClaySession), never saved. Cancel does what the failure dialog's Cancel does.
     */
    private void showSshPasswordDialog(String login, boolean refused, String newHostKey) {
        final android.widget.EditText field = new android.widget.EditText(this) {
            @Override
            public android.view.inputmethod.InputConnection onCreateInputConnection(android.view.inputmethod.EditorInfo outAttrs) {
                android.view.inputmethod.InputConnection ic = super.onCreateInputConnection(outAttrs);
                if (hardwareKeyboardAttached) ClayWebView.keysOnly(outAttrs);
                return ic;
            }
        };
        field.setInputType(android.text.InputType.TYPE_CLASS_TEXT | android.text.InputType.TYPE_TEXT_VARIATION_PASSWORD);
        field.setHint("SSH password");
        int pad = (int) (20 * getResources().getDisplayMetrics().density);
        android.widget.FrameLayout box = new android.widget.FrameLayout(this);
        box.setPadding(pad, pad / 2, pad, 0);
        box.addView(field);
        StringBuilder message = new StringBuilder();
        if (newHostKey != null && !newHostKey.isEmpty()) {
            message.append("First connection to this host. Check its key's fingerprint before sending a password:\n")
                .append(newHostKey).append("\n\n");
        }
        if (refused) {
            message.append("Permission denied, please try again.");
        } else {
            message.append("No key was accepted and no SSH password is saved.");
        }
        AlertDialog dialog = new AlertDialog.Builder(this)
            .setTitle("Password for " + login)
            .setMessage(message.toString())
            .setView(box)
            .setCancelable(false)
            .setPositiveButton("Connect", (d, which) -> {
                String typed = field.getText().toString();
                if (!typed.isEmpty()) {
                    ClaySession.setTypedSshPassword(typed);
                }
                startSshProxyThenLoadInterface();
            })
            .setNegativeButton("Cancel", (d, which) -> loadInterface())
            .create();
        sshPasswordDialog = dialog;
        sshPasswordField = field;
        dialog.setOnDismissListener(d -> {
            if (sshPasswordDialog == dialog) {
                sshPasswordDialog = null;
                sshPasswordField = null;
            }
        });
        applySshPasswordKeyboard();
        dialog.show();
        field.requestFocus();
    }

    // The SSH password dialog while it is up, so a keyboard coming or going reaches it too.
    private AlertDialog sshPasswordDialog;
    private android.widget.EditText sshPasswordField;

    /** The on-screen keyboard comes up with the SSH password's question - typing is the one
     *  thing to do there - unless a hardware keyboard is attached, when neither the question,
     *  a tap on its field nor typing in it brings it up. */
    private void applySshPasswordKeyboard() {
        if (sshPasswordDialog == null || sshPasswordField == null) return;
        android.view.Window w = sshPasswordDialog.getWindow();
        if (w == null) return;
        boolean onScreen = !hardwareKeyboardAttached;
        sshPasswordField.setShowSoftInputOnFocus(onScreen);
        w.setSoftInputMode(onScreen
            ? android.view.WindowManager.LayoutParams.SOFT_INPUT_STATE_ALWAYS_VISIBLE
            : android.view.WindowManager.LayoutParams.SOFT_INPUT_STATE_ALWAYS_HIDDEN);
        if (!sshPasswordDialog.isShowing()) return;
        android.view.inputmethod.InputMethodManager imm =
            (android.view.inputmethod.InputMethodManager) getSystemService(Context.INPUT_METHOD_SERVICE);
        if (imm != null) imm.restartInput(sshPasswordField);
        androidx.core.view.WindowInsetsControllerCompat controller =
            new androidx.core.view.WindowInsetsControllerCompat(w, sshPasswordField);
        if (onScreen) controller.show(androidx.core.view.WindowInsetsCompat.Type.ime());
        else controller.hide(androidx.core.view.WindowInsetsCompat.Type.ime());
    }

    /**
     * Races SSH tunnel startup against up to two candidate hosts - "Server Host" and, when it's
     * set and differs, "Remote Hostname" - and returns whichever SshProxyManager comes up first,
     * having told the other to cancel(); on total failure, includes each candidate's
     * SshProxyManager.getLastError() for showSshFailedDialog(). Blocking - must be called off the
     * main thread (each SshProxyManager.start() call blocks internally).
     */
    private SshRaceResult raceSshProxyStart(String user, String hostA, String hostB, int sshPort,
                                             String key, String keyPass, String password) {
        boolean hasSecondCandidate = hostB != null && !hostB.isEmpty() && !hostB.equals(hostA);
        if (!hasSecondCandidate) {
            // No race needed - reuse the existing manager exactly as before this change (a
            // still-running instance with a matching target is a no-op inside start()).
            if (sshProxyManager() == null) {
                ClaySession.setSshProxy(new SshProxyManager(this));
            }
            SshProxyManager manager = sshProxyManager();
            boolean ok = manager.start(user, hostA, sshPort, key, keyPass, password);
            if (ok) {
                return new SshRaceResult(manager, null);
            }
            return new SshRaceResult(null,
                java.util.Collections.singletonList(hostA + ": " + manager.getLastError())).noting(manager);
        }

        SshProxyManager mgrA = new SshProxyManager(this);
        SshProxyManager mgrB = new SshProxyManager(this);
        AtomicReference<SshProxyManager> winnerRef = new AtomicReference<>();
        CountDownLatch latch = new CountDownLatch(2);
        final String[] errorA = new String[1];
        final String[] errorB = new String[1];

        Runnable attemptA = () -> {
            try {
                if (mgrA.start(user, hostA, sshPort, key, keyPass, password)) {
                    if (winnerRef.compareAndSet(null, mgrA)) {
                        mgrB.cancel();
                    } else {
                        mgrA.stop(); // lost a near-simultaneous tie, don't leak it
                    }
                } else {
                    errorA[0] = mgrA.getLastError();
                }
            } finally {
                latch.countDown();
            }
        };
        Runnable attemptB = () -> {
            try {
                if (mgrB.start(user, hostB, sshPort, key, keyPass, password)) {
                    if (winnerRef.compareAndSet(null, mgrB)) {
                        mgrA.cancel();
                    } else {
                        mgrB.stop();
                    }
                } else {
                    errorB[0] = mgrB.getLastError();
                }
            } finally {
                latch.countDown();
            }
        };
        new Thread(attemptA, "ClaySshProxyRaceA").start();
        new Thread(attemptB, "ClaySshProxyRaceB").start();
        try {
            // Defensive bound only - start() itself can't block longer than its own
            // READY_TIMEOUT_MS per candidate (a hung/unreachable connect just times out and
            // self-stops), so both threads should always finish well within this.
            latch.await(15, TimeUnit.SECONDS);
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
        }
        SshProxyManager winner = winnerRef.get();
        if (winner != null) {
            return new SshRaceResult(winner, null);
        }
        java.util.List<String> errors = new java.util.ArrayList<>();
        errors.add(hostA + ": " + (errorA[0] != null ? errorA[0] : "unknown"));
        errors.add(hostB + ": " + (errorB[0] != null ? errorB[0] : "unknown"));
        return new SshRaceResult(null, errors).noting(mgrA, mgrB);
    }

    /** Joins a raceSshProxyStart() failure's per-candidate errors into one dialog message. */
    private String summarizeSshErrors(java.util.List<String> errors) {
        if (errors == null || errors.isEmpty()) {
            return "SSH connection failed.";
        }
        return "Could not establish an SSH connection after " + SSH_MAX_ATTEMPTS + " attempts:\n\n"
            + String.join("\n\n", errors);
    }

    // Shown after every SSH attempt (all candidates, all SSH_MAX_ATTEMPTS retries) has failed.
    // Deliberately does NOT offer a "connect directly instead" option - SSH being enabled means
    // only SSH is ever attempted, matching the rest of this method's callers. Not cancelable
    // (back button) so the app doesn't end up in a half-connected, silently-blank state.
    private void showSshFailedDialog(String message) {
        new AlertDialog.Builder(this)
            .setTitle("SSH Connection Failed")
            .setMessage(message)
            .setCancelable(false)
            .setPositiveButton("Retry", (dialog, which) -> startSshProxyThenLoadInterface())
            .setNegativeButton("Cancel", (dialog, which) -> {
                // SettingsActivity.java (a separate, drifted settings screen) is gone - and
                // openSettingsPopup('clay-server') (what every other "need settings" path
                // uses) isn't reachable yet either, since the WebView has no page loaded at
                // this point in the SSH-tunnel-first startup flow (loadInterface() hasn't
                // run). Load the real interface instead, same as loadFullApp() does; its own
                // connection attempt will fail against the down tunnel and surface the
                // existing connection-log dialog, whose "Settings" button reaches the same
                // clay-server tab from there.
                loadInterface();
            })
            .show();
    }

    // --- SSH tunnel self-heal (network change / resume watchdog) ---
    //
    // The initial-connect flow above (startSshProxyThenLoadInterface/raceSshProxyStart) only
    // ever runs once, at launch or after a settings change. Nothing previously re-checked the
    // tunnel afterward, so a network change, sleep, or the remote SSH session simply dying left
    // the WebView redialing a dead 127.0.0.1:<port> forever with no way to notice or recover -
    // see ssh.rs's run_ssh_proxy_mode, which now exits the proxy process when a forward attempt
    // fails, making SshProxyManager.isRunning() an honest signal for the checks below.

    // Registered in onResume(), unregistered in onPause() - only while in SSH remote mode.
    // onAvailable() fires when the system's default network changes (e.g. WiFi->cellular
    // handoff, or reconnecting after being fully offline) and is itself strong enough evidence
    // that the old tunnel is stale to restart unconditionally, without waiting to see whether
    // isRunning() has caught up yet (it might not have: nothing has necessarily tried to use the
    // tunnel since the network changed, so the proxy process may not have noticed and exited).
    private void registerSshNetworkCallbackIfNeeded() {
        SharedPreferences prefs = getSharedPreferences(PREFS_NAME, MODE_PRIVATE);
        boolean sshActive = RUN_MODE_REMOTE.equals(prefs.getString(KEY_RUN_MODE, RUN_MODE_REMOTE))
            && prefs.getBoolean(KEY_SSH_ENABLED, false);
        if (!sshActive) {
            return;
        }
        ConnectivityManager cm = (ConnectivityManager) getSystemService(Context.CONNECTIVITY_SERVICE);
        if (cm == null) {
            return;
        }
        sshNetworkCallback = new ConnectivityManager.NetworkCallback() {
            @Override
            public void onAvailable(Network network) {
                // registerDefaultNetworkCallback() invokes this IMMEDIATELY with the network
                // that is already current - it is not purely a change notification. Since the
                // callback is registered in onResume and unregistered in onPause, every resume
                // produced one of these, and treating it as a handoff tore down a perfectly
                // good tunnel, moved it to a fresh random port, and forced a reconnect through
                // updateSshTunnelPort(). That is the "Reconnecting..." flash on every return to
                // the app, with the socket having been alive right up until this fired.
                //
                // So compare against the network the tunnel was actually built on, rather than
                // trusting the callback to mean "changed".
                long handle = network.getNetworkHandle();
                long previous = ClaySession.sshNetworkHandle();
                ClaySession.setSshNetworkHandle(handle);
                if (previous == 0L) {
                    // First sighting: the tunnel was just built for this network, so there is
                    // nothing to heal - only record it.
                    android.util.Log.i("Clay", "Default network recorded (" + handle + ")");
                    return;
                }
                if (previous == handle) {
                    android.util.Log.i("Clay", "Default network unchanged - keeping SSH tunnel");
                    return;
                }
                android.util.Log.i("Clay", "Default network changed - restarting SSH tunnel");
                restartSshTunnel(true);
            }
            // onLost() deliberately does nothing - there's nothing useful to reconnect to until
            // some network becomes the default again, which is what onAvailable() is for.
        };
        try {
            cm.registerDefaultNetworkCallback(sshNetworkCallback);
        } catch (RuntimeException e) {
            android.util.Log.w("Clay", "Could not register network callback", e);
            sshNetworkCallback = null;
        }
    }

    private void unregisterSshNetworkCallback() {
        if (sshNetworkCallback == null) {
            return;
        }
        ConnectivityManager cm = (ConnectivityManager) getSystemService(Context.CONNECTIVITY_SERVICE);
        if (cm != null) {
            try {
                cm.unregisterNetworkCallback(sshNetworkCallback);
            } catch (RuntimeException e) {
                // Already unregistered, or registration itself never actually succeeded - fine.
            }
        }
        sshNetworkCallback = null;
    }

    /**
     * Checks/restarts the SSH tunnel outside the normal user-initiated connect flow.
     * unconditional=true (network change): restart regardless of isRunning() - a network change
     * is strong enough evidence the old tunnel is stale even if the proxy process hasn't
     * technically exited yet. unconditional=false (app resume): only restart if isRunning() is
     * already false - avoids unnecessarily tearing down a tunnel that's still perfectly fine
     * just because the app came back to the foreground.
     *
     * Deliberately a single attempt, not the 3x retry loop startSshProxyThenLoadInterface() uses
     * for the user-visible initial connect - this is a background self-heal; if it fails, the
     * next network-change or resume event tries again, avoiding a tight retry loop against a
     * still-unreachable remote. Fully silent either way (log-only on both success and failure)
     * per the initial-connect dialog being reserved for that user-visible flow - a self-heal
     * shouldn't interrupt the user with a Toast every time the tunnel quietly recovers.
     */
    private void restartSshTunnel(boolean unconditional) {
        restartSshTunnel(unconditional, false);
    }

    // isRetryAttempt=true marks the one bounded follow-up scheduled below on failure - it must
    // NOT itself schedule another follow-up, or a genuinely unreachable remote turns this into
    // an unbounded retry loop (exactly what the single-attempt design above is meant to avoid).
    private void restartSshTunnel(boolean unconditional, boolean isRetryAttempt) {
        SharedPreferences prefs = getSharedPreferences(PREFS_NAME, MODE_PRIVATE);
        if (!RUN_MODE_REMOTE.equals(prefs.getString(KEY_RUN_MODE, RUN_MODE_REMOTE))
            || !prefs.getBoolean(KEY_SSH_ENABLED, false)) {
            return; // not in SSH mode - nothing to watch/restart
        }
        if (sshProxyManager() == null) {
            return; // never started (still on the first-connect flow) - nothing to restart
        }
        if (!unconditional && sshProxyManager().isRunning()) {
            return; // still healthy
        }
        long now = System.currentTimeMillis();
        if (now - lastSshTunnelRestartAt < 2000) {
            android.util.Log.i("Clay", "SSH tunnel restart debounced");
            return;
        }
        lastSshTunnelRestartAt = now;

        final String sshUser = prefs.getString(KEY_SSH_USER, "");
        final String sshHost = prefs.getString(KEY_SERVER_HOST, "");
        final String sshRemoteHost = prefs.getString(KEY_REMOTE_HOSTNAME, "");
        final int sshPort = prefs.getInt(KEY_SSH_PORT, 22);
        final String privateKeyPem = prefs.getString(KEY_SSH_PRIVATE_KEY, "");
        final String keyPassphrase = prefs.getString(KEY_SSH_KEY_PASSPHRASE, "");
        final String password = sshPasswordToUse(prefs);

        android.util.Log.i("Clay", "SSH tunnel watchdog: restarting (unconditional=" + unconditional + ")");
        // Tear down whatever's there first - required for the unconditional case (the manager
        // may still report isRunning()==true, and raceSshProxyStart()'s single-candidate path
        // would otherwise short-circuit via SshProxyManager.start()'s own "already running"
        // check and skip restarting entirely) and harmless/idempotent otherwise.
        sshProxyManager().stop();

        new Thread(() -> {
            SshRaceResult result = raceSshProxyStart(sshUser, sshHost, sshRemoteHost, sshPort,
                privateKeyPem, keyPassphrase, password);
            if (result.winner != null) {
                ClaySession.setSshProxy(result.winner);
                final int newPort = result.winner.getLocalPort();
                android.util.Log.i("Clay", "SSH tunnel watchdog: restarted OK on port " + newPort);
                // No Toast here (removed - a background self-heal shouldn't interrupt the user
                // with a "reconnected" notification every time; the log line above is enough for
                // debugging). Still need to hop onto the UI thread for the JS call below.
                runOnUiThread(() -> {
                    if (webView != null) {
                        webView.evaluateJavascript(
                            "if (typeof updateSshTunnelPort === 'function') updateSshTunnelPort(" + newPort + ");",
                            null);
                    }
                });
            } else {
                android.util.Log.w("Clay", "SSH tunnel watchdog: restart failed: " + result.errors);
                // Silent - no dialog/toast for a background self-heal failure (that's reserved
                // for the initial-connect flow); the next network-change or resume event retries.
                if (!isRetryAttempt) {
                    // One bounded follow-up, not a loop (isRetryAttempt above prevents this
                    // retry from scheduling another) - covers the common "radio still
                    // re-associating right at resume" case, where the very first attempt is
                    // likely to fail transiently even though the remote is genuinely reachable.
                    // Handler(Looper.getMainLooper()) can be constructed from any thread; the
                    // posted callback itself runs on the main looper.
                    new Handler(Looper.getMainLooper()).postDelayed(
                        () -> restartSshTunnel(true, true), 8000);
                }
            }
        }, "ClaySshWatchdogRestart").start();
    }

    // Fingerprint of everything that determines the running SshProxyManager's target/creds —
    // used by reloadInterfaceRespectingRunMode() to detect a settings change that requires
    // killing and restarting the tunnel (unlike plain remote mode, where a host/port change
    // just needs a normal WS reconnect with fresh vars — the SSH tunnel is a subprocess that
    // can't be redirected without a fresh --target=/env). Includes KEY_REMOTE_HOSTNAME since
    // raceSshProxyStart() now races it as a second SSH candidate alongside KEY_SERVER_HOST.
    private String sshConfigSnapshot(SharedPreferences prefs) {
        return prefs.getString(KEY_SSH_USER, "") + "|" + prefs.getString(KEY_SERVER_HOST, "") + "|"
            + prefs.getString(KEY_REMOTE_HOSTNAME, "") + "|"
            + prefs.getInt(KEY_SSH_PORT, 22) + "|"
            + prefs.getString(KEY_SSH_PRIVATE_KEY, "") + "|" + prefs.getString(KEY_SSH_KEY_PASSPHRASE, "") + "|"
            + prefs.getString(KEY_SSH_PASSWORD, "");
    }

    // Starts the bundled Clay server (spawn + readiness poll, both blocking) on a worker thread,
    // then loads the WebView — buildVarInjectionScript() reads the local server's port/password
    // once it's running, so the WebView must not load (and race to connect) before this
    // completes. Proceeds to loadInterface() either way; if the server failed to start, app.js
    // will simply fail to connect, the same UX as an unreachable remote host.
    private void startLocalServerThenLoadInterface() {
        ClaySession.setLastAppliedRunMode(RUN_MODE_LOCAL);
        if (localServerManager() == null) {
            ClaySession.setLocalServer(new LocalServerManager(this));
        }
        final LocalServerManager manager = localServerManager();
        runOnUiThread(() -> showConnectingOverlay("Starting local server..."));
        new Thread(() -> {
            boolean ready = manager.start();
            android.util.Log.i("Clay", "Local server " + (ready ? "ready" : "FAILED to start")
                + " on port " + manager.getPort());
            String error = ready ? null : manager.lastError();
            runOnUiThread(() -> {
                if (error != null) Toast.makeText(this, error, Toast.LENGTH_LONG).show();
                loadInterface();
            });
        }, "ClayLocalServerStart").start();
    }

    private void createNotificationChannel() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            NotificationChannel channel = new NotificationChannel(
                CHANNEL_ID_ALERTS,
                "Clay Alerts",
                NotificationManager.IMPORTANCE_HIGH
            );
            channel.setDescription("Notifications from Clay MUD client");

            NotificationManager manager = getSystemService(NotificationManager.class);
            if (manager != null) {
                manager.createNotificationChannel(channel);
            }
        }
    }

    private void createServiceNotificationChannel() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            NotificationChannel channel = new NotificationChannel(
                CHANNEL_ID_SERVICE,
                "Clay Service",
                NotificationManager.IMPORTANCE_LOW
            );
            channel.setDescription("Keeps Clay connected in the background");
            channel.setShowBadge(false);  // Don't show badge for service notification

            NotificationManager manager = getSystemService(NotificationManager.class);
            if (manager != null) {
                manager.createNotificationChannel(channel);
            }
        }
    }

    private void startKeepalive() {
        // Idempotent: cancel any already-running chain first. Without this, calling
        // startBackgroundService() again while already connected (e.g. forceReconnect()'s
        // callback-suppression path, which skips stopBackgroundService()) would leave the
        // old runnable's self-rescheduling loop running forever alongside the new one -
        // each call stacking another uncancelled keepalive chain.
        stopKeepalive();
        if (keepaliveHandler == null) {
            keepaliveHandler = new Handler(Looper.getMainLooper());
        }

        keepaliveRunnable = new Runnable() {
            @Override
            public void run() {
                if (isConnected && webView != null) {
                    // Ping the JavaScript to keep the WebSocket alive
                    // This also wakes up the WebView if it was suspended
                    webView.evaluateJavascript(
                        "if (typeof keepalivePing === 'function') { keepalivePing(); Android.keepaliveAck(); }",
                        null
                    );
                    keepaliveHandler.postDelayed(this, KEEPALIVE_INTERVAL_MS);
                }
            }
        };

        keepaliveHandler.postDelayed(keepaliveRunnable, KEEPALIVE_INTERVAL_MS);
    }

    private void stopKeepalive() {
        if (keepaliveHandler != null && keepaliveRunnable != null) {
            keepaliveHandler.removeCallbacks(keepaliveRunnable);
            keepaliveRunnable = null;
        }
    }

    private void startHeartbeat() {
        // Idempotent for the same reason as startKeepalive() above.
        stopHeartbeat();
        if (heartbeatHandler == null) {
            heartbeatHandler = new Handler(Looper.getMainLooper());
        }

        missedHeartbeats = 0;
        heartbeatRunnable = new Runnable() {
            @Override
            public void run() {
                if (isConnected && webView != null) {
                    webView.evaluateJavascript(
                        "typeof heartbeatAck === 'function' && heartbeatAck()",
                        value -> {
                            if (value != null && value.contains("ok")) {
                                missedHeartbeats = 0;
                            } else {
                                missedHeartbeats++;
                                if (missedHeartbeats >= 2) {
                                    android.util.Log.w("Clay", "WebView unresponsive (" + missedHeartbeats + " missed heartbeats), triggering resync");
                                    missedHeartbeats = 0;
                                    webView.evaluateJavascript(
                                        "if (typeof triggerResync === 'function') triggerResync();",
                                        null
                                    );
                                }
                            }
                        }
                    );
                    heartbeatHandler.postDelayed(this, HEARTBEAT_INTERVAL_MS);
                }
            }
        };

        heartbeatHandler.postDelayed(heartbeatRunnable, HEARTBEAT_INTERVAL_MS);
    }

    private void stopHeartbeat() {
        if (heartbeatHandler != null && heartbeatRunnable != null) {
            heartbeatHandler.removeCallbacks(heartbeatRunnable);
            heartbeatRunnable = null;
        }
    }

    private void startBackgroundShutdownTimer() {
        // Always arm the timer on backgrounding, even if not connected right now.
        // isConnected only flips true once JS reports a fully authenticated session
        // (see app.js's InitialState handler) and flips false on any disconnect or
        // failed connection attempt - including the brief gap between retries in an
        // in-progress reconnect loop (handleAttemptFailure()'s setTimeout(connect, 2000)
        // still calls stopBackgroundService() first). Bailing out here when that gap
        // happened to line up with onStop() previously left backgrounding completely
        // untimed for the rest of the background period, even once a reconnect
        // succeeded - the runnable below re-checks isConnected when it actually fires
        // and reschedules itself if there's nothing to time out yet, rather than this
        // one-shot check silently deciding "never" up front.
        if (backgroundShutdownHandler == null) {
            backgroundShutdownHandler = new Handler(Looper.getMainLooper());
        }

        // Cancel any existing timer
        cancelBackgroundShutdownTimer();

        backgroundShutdownRunnable = new Runnable() {
            @Override
            public void run() {
                if (isConnected) {
                    android.util.Log.i("Clay", "Background timeout reached (1 hour), disconnecting to save power");
                    // Stop the foreground service and disconnect
                    isConnected = false;
                    stopKeepalive();
                    stopHeartbeat();

                    Intent serviceIntent = new Intent(MainActivity.this, ClayForegroundService.class);
                    stopService(serviceIntent);

                    // Close all WebSocket connections
                    for (NativeWebSocket ws : nativeWebSockets.values()) { ws.clearCallback(); ws.close(); }
                    nativeWebSockets.clear();

                    // Also tear down the SSH tunnel (if any) rather than leaving it running
                    // unmanaged for the whole backgrounded period - matches the "disconnecting
                    // to save power" intent above, and avoids a zombie tunnel that isRunning()
                    // would report as healthy on resume (see restartSshTunnel()'s doc comment).
                    if (sshProxyManager() != null) {
                        sshProxyManager().stop();
                    }

                    // Notify JavaScript that we disconnected due to timeout
                    if (webView != null) {
                        webView.evaluateJavascript(
                            "if (typeof onBackgroundTimeout === 'function') onBackgroundTimeout();",
                            null
                        );
                    }
                } else if (backgroundShutdownHandler != null) {
                    // Not connected right now (e.g. mid-retry, or gave up entirely) - nothing
                    // to time out yet, but keep checking in case a reconnect succeeds later
                    // in the background period instead of leaving this check permanently dead.
                    backgroundShutdownHandler.postDelayed(this, BACKGROUND_SHUTDOWN_MS);
                }
            }
        };

        backgroundShutdownHandler.postDelayed(backgroundShutdownRunnable, BACKGROUND_SHUTDOWN_MS);
        android.util.Log.i("Clay", "Background shutdown timer started (1 hour)");
    }

    private void cancelBackgroundShutdownTimer() {
        if (backgroundShutdownHandler != null && backgroundShutdownRunnable != null) {
            backgroundShutdownHandler.removeCallbacks(backgroundShutdownRunnable);
            backgroundShutdownRunnable = null;
            android.util.Log.i("Clay", "Background shutdown timer cancelled");
        }
    }

    private void setupWebView() {
        WebSettings webSettings = webView.getSettings();
        webSettings.setJavaScriptEnabled(true);
        webSettings.setDomStorageEnabled(true);
        webSettings.setMixedContentMode(WebSettings.MIXED_CONTENT_ALWAYS_ALLOW);
        // WebView's default minimum font size is 8px, which would silently floor the
        // font slider's 7px setting (MIN_WEB_FONT_SIZE in main.rs).
        webSettings.setMinimumFontSize(1);
        webSettings.setMinimumLogicalFontSize(1);

        // Add JavaScript interface for Android communication
        webView.addJavascriptInterface(new AndroidInterface(), "Android");

        // No listener on the WebView's window insets: they never reach it (they stop at the
        // page's container, layOutBesideTheCamera, as they stopped at the window's own padding
        // before). One that showed the keyboard whenever the insets said it was down, while
        // Keyboard Always Visible was in force, made the keyboard bounce at every tap once
        // v1.8.14 let them through (user report 2026-12-14).

        final MainActivity activity = this;

        webView.setWebViewClient(new WebViewClient() {
            @Override
            public android.webkit.WebResourceResponse shouldInterceptRequest(WebView view, WebResourceRequest request) {
                String url = request.getUrl().toString();

                // Intercept HTTPS requests to handle certificate issues.
                // Skip well-known CDNs (fonts, etc.) — let WebView handle them natively.
                if (url.startsWith("https://") &&
                    !url.contains("fonts.googleapis.com") &&
                    !url.contains("fonts.gstatic.com")) {
                    Exception lastException = null;
                    // Retry up to 3 times for transient connection failures
                    for (int attempt = 1; attempt <= 3; attempt++) {
                        // Create fresh client for each attempt to avoid connection reuse issues
                        okhttp3.OkHttpClient freshClient = activity.createHttpsInterceptClient();
                        try {
                            okhttp3.Request okRequest = new okhttp3.Request.Builder()
                                .url(url)
                                .build();
                            okhttp3.Response response = freshClient.newCall(okRequest).execute();

                            if (!response.isSuccessful()) {
                                final String errMsg = "HTTP " + response.code() + ": " + url;
                                android.util.Log.e("Clay", errMsg);
                                response.close();
                                // Return error response instead of falling back
                                return new android.webkit.WebResourceResponse(
                                    "text/plain", "UTF-8",
                                    response.code(), response.message(),
                                    new java.util.HashMap<>(),
                                    new java.io.ByteArrayInputStream(errMsg.getBytes())
                                );
                            }

                            String contentType = response.header("Content-Type", "text/html");
                            String mimeType = contentType.split(";")[0].trim();
                            String encoding = "UTF-8";

                            if (contentType.contains("charset=")) {
                                encoding = contentType.split("charset=")[1].trim();
                            }

                            byte[] bodyBytes = response.body().bytes();
                            response.close();
                            String shortUrl = url.length() > 40 ? "..." + url.substring(url.length() - 37) : url;
                            android.util.Log.d("Clay", "OK " + shortUrl + " (" + bodyBytes.length + "b, attempt " + attempt + ")");

                            return new android.webkit.WebResourceResponse(
                                mimeType,
                                encoding,
                                200, "OK",
                                new java.util.HashMap<>(),
                                new java.io.ByteArrayInputStream(bodyBytes)
                            );
                        } catch (Exception e) {
                            lastException = e;
                            android.util.Log.w("Clay", "Attempt " + attempt + " failed for " + url + ": " + e.getMessage());
                            if (attempt < 3) {
                                try { Thread.sleep(500 * attempt); } catch (InterruptedException ie) { }
                            }
                        }
                    }
                    // All retries failed
                    final String errMsg = "Failed after 3 attempts: " + (lastException != null ? lastException.getMessage() : "unknown");
                    android.util.Log.e("Clay", errMsg);
                    return new android.webkit.WebResourceResponse(
                        "text/plain", "UTF-8",
                        500, "Error",
                        new java.util.HashMap<>(),
                        new java.io.ByteArrayInputStream(errMsg.getBytes())
                    );
                }
                return super.shouldInterceptRequest(view, request);
            }

            @Override
            public void onReceivedError(WebView view, WebResourceRequest request, WebResourceError error) {
                super.onReceivedError(view, request, error);
                String msg = "Error " + error.getErrorCode() + " on " + request.getUrl();
                android.util.Log.w("Clay", msg + " main=" + request.isForMainFrame());
                if (request.isForMainFrame()) {
                    connectionFailed = true;
                    runOnUiThread(() -> {
                        hideConnectingOverlay();
                        loadInterface();
                    });
                }
            }

            @Override
            public void onReceivedSslError(WebView view, SslErrorHandler handler, SslError error) {
                // Accept all SSL errors (expired, hostname mismatch, untrusted, etc.)
                // This allows the app to work even with certificate issues
                android.util.Log.w("Clay", "SSL error " + error.getPrimaryError() + " on " + error.getUrl() + " - proceeding");
                handler.proceed();
            }

            @Override
            public void onPageFinished(WebView view, String url) {
                super.onPageFinished(view, url);
                connectionFailed = false;
                hideConnectingOverlay();
                android.util.Log.i("Clay", "Page loaded: " + url);
                // Inject template variables that were NOT substituted at load time (loadUrl path)
                String varScript = buildVarInjectionScript();
                view.evaluateJavascript(varScript, unused -> {
                    // Tell JS the current hardware-keyboard state right away, before the first
                    // settings sync — otherwise app.js's hardwareKeyboardPresent stays at its
                    // false default until the next onConfigurationChanged fires (which may
                    // never happen this session if no keyboard is ever attached/detached).
                    view.evaluateJavascript(
                        "if (typeof window.onHardwareKeyboardChanged === 'function') window.onHardwareKeyboardChanged("
                            + hardwareKeyboardAttached + ");", null);
                    view.evaluateJavascript(
                        "if (typeof window.onHardwareMouseChanged === 'function') window.onHardwareMouseChanged("
                            + mouseAttached + ");", null);
                    // connect() AFTER vars are injected so buildCandidates() sees them
                    view.postDelayed(() -> view.evaluateJavascript(
                        "if (typeof connect === 'function') connect();", null), 300);
                });
            }

            @Override
            public boolean shouldOverrideUrlLoading(WebView view, WebResourceRequest request) {
                String url = request.getUrl().toString();

                // Check if this is the Clay server URL
                if (loadedInterfaceUrl != null) {
                    try {
                        java.net.URI serverUri = new java.net.URI(loadedInterfaceUrl);
                        java.net.URI requestUri = new java.net.URI(url);

                        // If same host and port, let WebView handle it
                        if (serverUri.getHost().equals(requestUri.getHost()) &&
                            serverUri.getPort() == requestUri.getPort()) {
                            return false;
                        }
                    } catch (Exception e) {
                        android.util.Log.w("Clay", "Error parsing URL: " + e.getMessage());
                    }
                }

                // External URL - open in default browser
                android.util.Log.i("Clay", "Opening external URL: " + url);
                Intent intent = new Intent(Intent.ACTION_VIEW, android.net.Uri.parse(url));
                startActivity(intent);
                return true;
            }
        });

        webView.setWebChromeClient(new WebChromeClient() {
            @Override
            public boolean onConsoleMessage(ConsoleMessage cm) {
                android.util.Log.i("ClayJS",
                    cm.message() + " @ " + cm.sourceId() + ":" + cm.lineNumber());
                return true;
            }

            // Import Picture: the page's file input. A WebView opens nothing for it unless
            // the app does - here a chooser of the apps that give pictures (a gallery,
            // photos, files).
            @Override
            public boolean onShowFileChooser(WebView view, android.webkit.ValueCallback<Uri[]> callback,
                                             FileChooserParams params) {
                if (pictureChooserCallback != null) {
                    pictureChooserCallback.onReceiveValue(null);
                }
                pictureChooserCallback = callback;
                Intent pick = new Intent(Intent.ACTION_GET_CONTENT);
                pick.addCategory(Intent.CATEGORY_OPENABLE);
                pick.setType("image/*");
                pick.putExtra(Intent.EXTRA_ALLOW_MULTIPLE,
                    params != null && params.getMode() == FileChooserParams.MODE_OPEN_MULTIPLE);
                try {
                    pictureChooser.launch(Intent.createChooser(pick, "Share Picture"));
                } catch (android.content.ActivityNotFoundException e) {
                    pictureChooserCallback = null;
                    callback.onReceiveValue(null);
                    Toast.makeText(MainActivity.this, "No app to pick a picture with", Toast.LENGTH_SHORT).show();
                    return false;
                }
                return true;
            }
        });
    }

    /** Load the web interface from bundled APK assets. Template vars injected via JS in onPageFinished. */
    /** A window's page: the main page with the browser's window-mode query (WindowActivity). */
    private void loadWindowInterface() {
        connectionFailed = false;
        String query = getIntent().getStringExtra(WindowActivity.EXTRA_QUERY);
        String url = "file:///android_asset/web/index.html" + (query == null ? "" : query);
        webView.loadUrl(url);
        interfaceLoaded = true;
        loadedInterfaceUrl = url;
    }

    private void loadInterface() {
        connectionFailed = false;
        runOnUiThread(() -> {
            webView.loadUrl("file:///android_asset/web/index.html");
            interfaceLoaded = true;
            loadedInterfaceUrl = "file:///android_asset/web/index.html";
        });
    }

    /** Build a JS snippet that sets window.WS_* vars and applies the saved theme. */
    private String buildVarInjectionScript() {
        String appVersion;
        try {
            appVersion = getPackageManager().getPackageInfo(getPackageName(), 0).versionName;
        } catch (PackageManager.NameNotFoundException e) {
            appVersion = "";
        }
        if (appVersion == null) appVersion = "";
        SharedPreferences prefs = getSharedPreferences(PREFS_NAME, MODE_PRIVATE);
        boolean isLocalMode = RUN_MODE_LOCAL.equals(prefs.getString(KEY_RUN_MODE, RUN_MODE_REMOTE))
            && ClaySession.isLocalServerRunning();
        boolean isSshProxyMode = !isLocalMode && prefs.getBoolean(KEY_SSH_ENABLED, false)
            && ClaySession.isSshProxyRunning();

        String localHost;
        String remoteHost;
        int port;
        String mode;
        String autoPasswordScript;
        String webPathScript;
        if (isLocalMode) {
            localHost = jsStr("127.0.0.1");
            remoteHost = jsStr("");  // no remote candidate to race against in local mode
            port = localServerManager().getPort();
            mode = jsStr("non_secure");  // plain ws only — local server is loopback, unencrypted
            autoPasswordScript = "window.AUTO_PASSWORD=" + jsStr(localServerManager().getPasswordHash()) + ";";
            // Leave window.WEB_PATH unset (not the possibly-stale value saved from a previous
            // remote server) — the local server always uses the default "clay" web_path, and
            // wsPathCandidates() already probes /clay/ws then /ws when WEB_PATH is unset.
            webPathScript = "";
        } else if (isSshProxyMode) {
            // The WebView connects to the local SSH-forwarding proxy, not the real remote host
            // directly — identical shape to local mode (loopback, unencrypted locally, since SSH
            // already encrypts everything up to that point; no remote candidate to race
            // against). NO auto-password: the proxy reaches the server's SSH Pipe, whose hello
            // offers peer_login, and app.js, seeing SSH_MODE, logs in with no credential (and
            // never with a password: the pipe is the only way in over SSH).
            localHost = jsStr("127.0.0.1");
            remoteHost = jsStr("");
            port = sshProxyManager().getLocalPort();
            mode = jsStr("non_secure");
            autoPasswordScript = "";
            webPathScript = "";
        } else {
            localHost = jsStr(prefs.getString(KEY_SERVER_HOST, ""));
            remoteHost = jsStr(prefs.getString(KEY_REMOTE_HOSTNAME, ""));
            port = prefs.getInt(KEY_SERVER_PORT, 9000);
            mode = jsStr(prefs.getString("connectionMode", "auto"));
            autoPasswordScript = "";
            String webPath = prefs.getString(KEY_WEB_PATH, "");
            // Only inject window.WEB_PATH when we have a known non-empty value. Emitting an
            // empty string would mean "legacy mode" and wrongly disable the Android probe
            // path in wsPathCandidates(); leaving it unset (the bundled asset's raw
            // '{{WEB_PATH}}' placeholder) is correctly treated as "unset" by injectedWebPath()
            // in app.js, which engages the /clay/ws then /ws probe.
            webPathScript = webPath.isEmpty() ? "" : "window.WEB_PATH=" + jsStr(webPath) + ";";
        }
        // The page saves the whole `:root { ... }` rule it has (app.js saveThemeCss) while
        // DEFAULT_THEME_CSS is the bare declarations; both are injected as declarations
        // below. Wrapping a saved rule again produced `:root{:root { ... }}`, which no
        // engine accepts, so a cached theme never applied at a cold start - the page sat
        // on style.css's fallback greys until the server's InitialState arrived.
        String theme = prefs.getString(KEY_CACHED_THEME_CSS, DEFAULT_THEME_CSS).trim();
        if (theme.startsWith(":root")) {
            theme = theme.replaceFirst("^:root\\s*\\{", "").replaceFirst("\\}\\s*$", "");
        }
        theme = theme.replace("\\", "\\\\").replace("'", "\\'")
                     .replace("\r", "").replace("\n", " ");
        return "window.WS_HOST=" + localHost + ";" +
               "window.WS_LOCAL_HOST=" + localHost + ";" +
               "window.WS_REMOTE_HOST=" + remoteHost + ";" +
               "window.WS_PORT=" + port + ";" +
               "window.WS_PROTOCOL='wss';" +
               "window.CLIENT_VERSION=" + jsStr(appVersion) + ";" +
               "window.CONNECTION_MODE=" + mode + ";" +
               // Tells app.js's connect() to gate each dial on Android.ensureSshTunnelReady()
               // before opening a socket to the tunneled loopback port — explicit boolean
               // (not just inferred from CONNECTION_MODE/host) so a stale true never survives
               // a switch back to local/remote mode across reloads.
               "window.SSH_MODE=" + isSshProxyMode + ";" +
               "window.SHOW_CONNECTION_WINDOW=true;" +
               webPathScript +
               autoPasswordScript +
               "(function(){var s=document.getElementById('theme-vars');" +
               "if(s)s.textContent=':root{" + theme + "}';}());";
    }

    /** Wrap a string as a JS single-quoted literal with minimal escaping. */
    /** A line of /update's in this window's output (app.js showUpdateStatus). */
    void showUpdateLine(String line) {
        if (webView == null) return;
        webView.evaluateJavascript("if (typeof showUpdateStatus === 'function') showUpdateStatus("
            + jsStr(line.replaceAll("[\\r\\n\\u2028\\u2029]+", " ")) + ");", null);
    }

    /** Run on this device: the Clay is this app's own (LocalServerManager). */
    boolean runsClayHere() {
        return RUN_MODE_LOCAL.equals(getSharedPreferences(PREFS_NAME, MODE_PRIVATE).getString(KEY_RUN_MODE, RUN_MODE_REMOTE));
    }

    private static String jsStr(String s) {
        if (s == null) s = "";
        return "'" + s.replace("\\", "\\\\").replace("'", "\\'") + "'";
    }

    private void showConnectingOverlay(String urlText) {
        connectingOverlay.setVisibility(android.view.View.VISIBLE);
        connectingText.setText("Connecting...");
        connectingUrl.setText(urlText);
        webView.setVisibility(android.view.View.INVISIBLE);
    }

    private void hideConnectingOverlay() {
        connectingOverlay.setVisibility(android.view.View.GONE);
        webView.setVisibility(android.view.View.VISIBLE);
        // The page gets the window's focus back (user report 2026-12-18). The overlay made the
        // WebView INVISIBLE, which took its focus, and nothing gave it back: the page stood
        // without focus until a tap, so Keyboard Always Visible put the keyboard up typing into
        // nothing (inputType 0) - the first key was lost, and the first tap re-attached the
        // keyboard to the input, putting it down and up again - and a hardware keyboard's
        // keys went nowhere. Focusing the view shows no keyboard by itself.
        webView.requestFocus();
        if (keyboardForceActive) applyKeyboardForce(true);
    }

    /**
     * Creates an OkHttpClient for intercepting arbitrary third-party HTTPS requests the
     * WebView's JS makes (e.g. GMCP media URLs a MUD server sends — see
     * shouldInterceptRequest() below). Unlike NativeWebSocket's connection to a
     * user-configured Clay server, this fetches arbitrary internet content picked by
     * whatever server the user connected to, so it deliberately uses standard platform CA-chain
     * + hostname validation rather than trust-on-first-use pinning or accept-all: there is no
     * single "known host" relationship here to pin against, and blindly trusting self-signed
     * certificates for arbitrary third-party URLs would let a malicious server point this at an
     * internal/spoofed HTTPS endpoint. Normal websites' CDNs/image hosts already use CA-signed
     * certificates, so this should not affect legitimate content.
     */
    private okhttp3.OkHttpClient createHttpsInterceptClient() {
        // Disable connection pooling to avoid stale connection issues across retries.
        return new okhttp3.OkHttpClient.Builder()
            .connectTimeout(15, java.util.concurrent.TimeUnit.SECONDS)
            .readTimeout(30, java.util.concurrent.TimeUnit.SECONDS)
            .writeTimeout(15, java.util.concurrent.TimeUnit.SECONDS)
            .connectionPool(new okhttp3.ConnectionPool(0, 1, java.util.concurrent.TimeUnit.MILLISECONDS)) // No pooling
            .retryOnConnectionFailure(true)
            .build();
    }

    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        // Called when activity is brought to front via FLAG_ACTIVITY_CLEAR_TOP (e.g. a
        // notification tap), reusing this same instance rather than a fresh onCreate().
        recordLifecycle("onNewIntent", "interfaceLoaded=" + interfaceLoaded
            + " localServerRunning=" + ClaySession.isLocalServerRunning()
            + " sshProxyRunning=" + ClaySession.isSshProxyRunning());
        if (!interfaceLoaded) {
            checkAndLoadInterface();
            return;
        }
        // The interface is already up. Coming back to a running app is a resume, not a reason to
        // rebuild it: reloadInterfaceRespectingRunMode() clears interfaceLoaded and reloads the
        // WebView, which is a full visible restart. Only do that when the run mode or SSH config
        // has actually changed (or the tunnel died) - reloadInterfaceRespectingRunMode() already
        // makes exactly that distinction, so ask it first and otherwise just resume the way an
        // ordinary onResume does.
        if (runModeOrSshConfigChanged()) {
            reloadInterfaceRespectingRunMode();
        } else {
            android.util.Log.i("Clay", "onNewIntent: nothing changed, resuming without reload");
            checkAndLoadInterface();
        }
    }

    /**
     * True when the saved run mode / SSH configuration no longer matches what the running local
     * server or tunnel was started with, or when SSH is enabled but its tunnel has since died,
     * or when the local server isn't running with the saved Allow Other Devices setting.
     * Extracted so onNewIntent can ask the question without committing to a reload; the reload
     * path itself re-derives the same answer.
     */
    private boolean runModeOrSshConfigChanged() {
        SharedPreferences prefs = getSharedPreferences(PREFS_NAME, MODE_PRIVATE);
        String currentMode = prefs.getString(KEY_RUN_MODE, RUN_MODE_REMOTE);
        String lastMode = ClaySession.lastAppliedRunMode();
        if (lastMode != null && !currentMode.equals(lastMode)) {
            return true;
        }
        if (localServerNeedsRestart(prefs)) {
            return true;
        }
        boolean sshEnabledNow = RUN_MODE_REMOTE.equals(currentMode) && prefs.getBoolean(KEY_SSH_ENABLED, false);
        String currentSshSnapshot = sshEnabledNow ? sshConfigSnapshot(prefs) : null;
        String lastSshSnapshot = ClaySession.lastAppliedSshConfigSnapshot();
        boolean sshChanged = lastSshSnapshot != null
            ? !lastSshSnapshot.equals(currentSshSnapshot)
            : currentSshSnapshot != null;
        if (sshChanged) {
            return true;
        }
        // SSH config unchanged, but the tunnel itself may have died while we were away.
        return sshEnabledNow && !ClaySession.isSshProxyRunning();
    }

    // Reloads the WebView. If the run mode changed since it was last applied, or the SSH tunnel
    // target/creds changed while still in use (from the web settings popup's "clay-server" tab
    // — see reloadPage() below), tears down the old local server/SSH
    // proxy/WebSockets first and re-enters the run-mode decision fresh via
    // proceedAfterPermissions(). Otherwise this is just a normal reload (e.g. a manual resync,
    // or an unrelated remote-settings change) — the fast path, since restarting an
    // already-running local server or SSH tunnel would lose its in-memory world state / drop
    // the session for no reason.
    private void reloadInterfaceRespectingRunMode() {
        interfaceLoaded = false;
        loadedInterfaceUrl = null;
        SharedPreferences prefs = getSharedPreferences(PREFS_NAME, MODE_PRIVATE);
        String currentMode = prefs.getString(KEY_RUN_MODE, RUN_MODE_REMOTE);
        String lastMode = ClaySession.lastAppliedRunMode();
        boolean modeChanged = lastMode != null && !currentMode.equals(lastMode);

        boolean sshEnabledNow = RUN_MODE_REMOTE.equals(currentMode) && prefs.getBoolean(KEY_SSH_ENABLED, false);
        String currentSshSnapshot = sshEnabledNow ? sshConfigSnapshot(prefs) : null;
        String lastSshSnapshot = ClaySession.lastAppliedSshConfigSnapshot();
        boolean sshChanged = lastSshSnapshot != null
            ? !lastSshSnapshot.equals(currentSshSnapshot)
            : currentSshSnapshot != null;

        boolean localChanged = localServerNeedsRestart(prefs);

        if (modeChanged || sshChanged || localChanged) {
            android.util.Log.i("Clay", "Run mode, SSH or local server config changed, reloading");
            // A genuine mode/config change makes the running server or tunnel wrong, so this
            // is one of the few places a real teardown is correct.
            ClaySession.shutdown();
            runModeFlowStarted = false;
            proceedAfterPermissions();
        } else {
            // SSH config is unchanged, but the tunnel itself may have died since it was last
            // started (e.g. a background-idle drop) - buildVarInjectionScript() decides
            // isSshProxyMode from the SSH proxy's isRunning() at page-load time, so calling
            // loadInterface() straight through here would silently fall back to a direct
            // (non-SSH) connection instead of reconnecting the tunnel. Route through the same
            // 3x-retry startup flow a fresh launch uses instead, so resync repairs the tunnel
            // (with its existing "Retry" dialog on genuine failure) rather than abandoning it.
            boolean sshNeedsRestart = sshEnabledNow
                && !ClaySession.isSshProxyRunning();
            if (sshNeedsRestart) {
                android.util.Log.i("Clay", "SSH enabled but tunnel not running, restarting before reload");
                runModeFlowStarted = false;
                proceedAfterPermissions();
            } else {
                loadInterface();
            }
        }
    }

    @Override
    protected void onResume() {
        super.onResume();
        recordLifecycle("onResume", "interfaceLoaded=" + interfaceLoaded
            + " localServerRunning=" + ClaySession.isLocalServerRunning()
            + " sshProxyRunning=" + ClaySession.isSshProxyRunning());
        AppUpdate.onResume(this);

        // A window: back on screen, counted as a viewer again, its connection checked. The
        // session (the tunnel, the network watch, the shutdown timer) is the main window's.
        if (isWindowActivity()) {
            notifyVisibility(true);
            if (webView != null) {
                webView.onResume();
            }
            if (!interfaceLoaded) {
                loadWindowInterface();
            } else if (webView != null) {
                webView.evaluateJavascript(
                    "if (typeof checkConnectionOnResume === 'function') checkConnectionOnResume();", null);
            }
            return;
        }

        // Cancel background shutdown timer since user is back
        cancelBackgroundShutdownTimer();

        // Watch for network changes (WiFi<->cellular etc.) while in the foreground, and check
        // whether the SSH tunnel survived whatever happened while we were paused/asleep - both
        // feed into restartSshTunnel(). See that method and the field doc on sshNetworkCallback.
        registerSshNetworkCallbackIfNeeded();
        restartSshTunnel(false);

        // Back on screen: we count as a viewer again and claim whatever accumulated while
        // we were away (see notifyVisibility / WsMessage::ClientVisibility).
        notifyVisibility(true);

        // Always resume WebView timers/JS execution (may have been paused in onPause)
        if (webView != null) {
            webView.onResume();
        }

        // Don't interfere if initial delayed load is pending
        if (isInitialLoadPending) {
            return;
        }

        checkAndLoadInterface();
    }

    private void checkAndLoadInterface() {
        if (!interfaceLoaded) {
            android.util.Log.i("Clay", "Loading interface: not yet loaded");
            // Route through the run-mode decision (chooser / local / remote), not loadInterface()
            // directly — runModeFlowStarted makes this a no-op if that's already in flight, and
            // a real fallback if this is somehow the first thing to reach it.
            proceedAfterPermissions();
        } else if (webView != null) {
            // Interface loaded - always verify connection health on resume.
            missedHeartbeats = 0;
            webView.evaluateJavascript(
                "if (typeof checkConnectionOnResume === 'function') checkConnectionOnResume();",
                null
            );
        }
    }

    @Override
    protected void onPause() {
        super.onPause();
        // Recorded before notifyVisibility() below, because that is what drives the JS flush -
        // so this event ships with the same round trip rather than waiting for the next one.
        // Gives the server log a clear "left the app" marker to pair each return against.
        recordLifecycle("onPause", "interfaceLoaded=" + interfaceLoaded
            + " localServerRunning=" + ClaySession.isLocalServerRunning()
            + " sshProxyRunning=" + ClaySession.isSshProxyRunning());
        unregisterSshNetworkCallback();
        // Tell the server we're no longer on screen so it releases our ▶ new-text markers
        // and stops counting us as a viewer - text arriving while we're backgrounded is then
        // genuinely new when we come back. Backgrounding is NOT a disconnect here (the socket
        // deliberately stays open below), so the server cannot infer it: it has to be told.
        // Sent before the WebView is paused, or the JS would never run.
        notifyVisibility(false);
        // Don't pause WebView if connected - we want to keep receiving notifications
        // The WebView will continue running in the background with the foreground service
        if (!isConnected && webView != null) {
            webView.onPause();
        }
    }

    /// Drive app.js's ClientVisibility signal from the Android lifecycle. The WebView's own
    /// `visibilitychange` event is not reliable for app-level backgrounding (the page stays
    /// "visible" while the activity is not), which is why this is wired to onPause/onResume.
    private void notifyVisibility(final boolean visible) {
        if (webView == null || !interfaceLoaded) {
            return;
        }
        final String js = "if (typeof sendClientVisibility === 'function') sendClientVisibility("
                + (visible ? "true" : "false") + ");";
        webView.post(new Runnable() {
            @Override
            public void run() {
                try {
                    webView.evaluateJavascript(js, null);
                } catch (Exception e) {
                    // Non-fatal: the next InitialState re-establishes our state anyway.
                }
            }
        });
    }

    @Override
    protected void onStop() {
        super.onStop();
        // A window never ends the session (it is the main window's to time out).
        if (isWindowActivity()) return;
        // WebView continues running if connected (foreground service keeps process alive)
        // Start background shutdown timer to save power after 1 hour
        startBackgroundShutdownTimer();
    }

    @Override
    public void onWindowFocusChanged(boolean hasFocus) {
        super.onWindowFocusChanged(hasFocus);
        // Replaces what the manifest's old stateAlwaysVisible used to guarantee on its own:
        // re-show the IME whenever this window regains focus (e.g. returning from another app
        // via the recents list), but only while force is actually active.
        if (hasFocus && keyboardForceActive) {
            applyKeyboardForce(true);
        }
    }

    /** The screen turned (user report 2026-12-19: on an S20 FE with a Bluetooth keyboard,
     *  turning it from portrait to landscape lost the input's focus - the on-screen keyboard
     *  came up and went down, and keys went nowhere until a tap on the input). The emulator
     *  keeps the focus through a turn, with a hardware keyboard or without, so what takes it
     *  there is not known; the turn is made harmless whichever it is. The page is told the
     *  turn began (it notes whether its input had the focus), and once the turn has settled
     *  the WebView takes the focus back if the turn took it, and the page puts it back in the
     *  input if the turn left it nowhere - what a tap on the input did. What was found goes to
     *  the server's remote.log as CLIENT-LIFECYCLE screenTurned. */
    private void onScreenTurned() {
        if (webView == null) return;
        if (!screenTurnSettling) {
            screenTurnSettling = true;
            screenTurnViewFocused = webView.hasFocus();
            webView.evaluateJavascript(
                "if (typeof window.onScreenTurning === 'function') window.onScreenTurning();", null);
        }
        webView.removeCallbacks(screenTurnSettled);
        webView.postDelayed(screenTurnSettled, SCREEN_TURN_SETTLE_MS);
    }

    private final Runnable screenTurnSettled = new Runnable() {
        @Override public void run() {
            screenTurnSettling = false;
            if (webView == null || isFinishing()) return;
            boolean overlay = connectingOverlay != null
                && connectingOverlay.getVisibility() == android.view.View.VISIBLE;
            boolean focused = webView.hasFocus();
            android.view.View now = getCurrentFocus();
            boolean refocus = screenTurnViewFocused && !focused && !overlay;
            if (refocus) webView.requestFocus();
            androidx.core.view.WindowInsetsCompat insets = androidx.core.view.ViewCompat.getRootWindowInsets(webView);
            boolean imeShown = insets != null && insets.isVisible(androidx.core.view.WindowInsetsCompat.Type.ime());
            String detail = (screenOrientation == android.content.res.Configuration.ORIENTATION_LANDSCAPE ? "landscape" : "portrait")
                + " view focus " + (screenTurnViewFocused ? "had" : "had not") + ", now "
                + (focused ? "has" : (now == null ? "none" : now.getClass().getSimpleName()))
                + (refocus ? ", given back" : "")
                + "; hardware keyboard " + hardwareKeyboardAttached
                + "; on-screen keyboard " + (imeShown ? "shown" : "hidden");
            webView.evaluateJavascript(
                "if (typeof window.onScreenTurned === 'function') window.onScreenTurned(" + jsStr(detail) + ");", null);
        }
    };

    @Override
    public void onConfigurationChanged(android.content.res.Configuration newConfig) {
        super.onConfigurationChanged(newConfig);
        if (newConfig.orientation != screenOrientation) {
            screenOrientation = newConfig.orientation;
            onScreenTurned();
        }
        // The manifest already declares configChanges="...|keyboard|keyboardHidden", which is
        // what routes hardware keyboard attach/detach here instead of recreating the activity.
        boolean attached = isHardwareKeyboardAttached(newConfig);
        if (attached == hardwareKeyboardAttached) return;
        hardwareKeyboardAttached = attached;
        // Attached: hide immediately rather than waiting for JS to round-trip a new
        // setKeyboardForceActive(false) call — the user just started typing on a real
        // keyboard, the on-screen one should get out of the way now. Detached: the window
        // stops hiding it; the page then says whether to put it up.
        if (webView instanceof ClayWebView) ((ClayWebView) webView).setHardwareKeyboard(attached);
        applyKeyboardForce(false);
        applySshPasswordKeyboard();
        if (webView != null) {
            webView.evaluateJavascript(
                "if (typeof window.onHardwareKeyboardChanged === 'function') window.onHardwareKeyboardChanged("
                    + attached + ");", null);
        }
    }

    @Override
    protected void onDestroy() {
        recordLifecycle("onDestroy", "isFinishing=" + isFinishing()
            + " changingConfigurations=" + isChangingConfigurations()
            + " localServerRunning=" + ClaySession.isLocalServerRunning()
            + " sshProxyRunning=" + ClaySession.isSshProxyRunning());
        stopKeepalive();
        stopHeartbeat();
        cancelBackgroundShutdownTimer();
        unregisterSshNetworkCallback(); // normally already done in onPause(); safe/idempotent
        if (inputManager != null) {
            inputManager.unregisterInputDeviceListener(inputDeviceListener);
        }
        if (tts != null) {
            tts.shutdown();
            tts = null;
        }
        // Deliberately does NOT stop the local server or the SSH tunnel. Android destroys and
        // recreates Activities routinely - Back, a notification tap, or an OEM reclaiming a
        // backgrounded Activity - and tearing the session down here meant every one of those
        // killed the bundled server (losing all in-memory world state) and dropped the tunnel,
        // so returning to the app had to rebuild both and looked like a cold start. They are
        // owned by ClaySession now and are stopped only when the session genuinely ends: the
        // notification's Disconnect action, stopBackgroundService(), the background-shutdown
        // timeout, or a real run-mode/SSH-config change.
        super.onDestroy();
    }

    /** Back, from the callback onCreate() registers. */
    private void onBack() {
        if (webView != null && webView.canGoBack()) {
            webView.goBack();
            return;
        }
        // A window: Back closes it (the session stays, with the main window).
        if (isWindowActivity()) {
            finishAndRemoveTask();
            return;
        }
        // Background the task rather than finishing the Activity. Back's default would
        // finish it, and Clay is a session app kept alive by a foreground service - Back means
        // "put it away", not "end my session". Finishing also ran onDestroy(), which used to
        // take the local server and SSH tunnel with it. Matches what Home already does, so both
        // routes out of the app now behave identically.
        moveTaskToBack(true);
    }
}
