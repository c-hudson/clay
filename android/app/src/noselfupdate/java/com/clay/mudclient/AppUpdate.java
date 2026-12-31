package com.clay.mudclient;

import android.content.Context;

/**
 * The app without its own update (clay.selfUpdate=false, android/gradle.properties): a store
 * updates it. The same methods as src/selfupdate's, doing nothing; the page asks
 * {@link #available} first (app.js proceedOwnUpdate).
 */
final class AppUpdate {
    private AppUpdate() {}

    static boolean available() { return false; }

    static void cleanUp(Context context) {}

    static void start(MainActivity activity, boolean force, boolean newest) {}

    static void onResume(MainActivity activity) {}
}
