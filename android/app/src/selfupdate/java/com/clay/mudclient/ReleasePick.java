package com.clay.mudclient;

/**
 * Which GitHub release an update installs: the rules of src/platform.rs ({@code pick_release},
 * {@code is_stable_version}, {@code is_newer_version}). {@code X.Y.0} is a stable version and
 * any other an alpha; the choice goes by version number, never by the list's order or GitHub's
 * pre-release mark. tests/android/release-pick.txt is run through both, so they can't drift -
 * which is why nothing here is Android's.
 */
final class ReleasePick {
    private ReleasePick() {}

    /** The index of the release to install, or -1: the highest version, or the highest stable
     *  one unless {@code newest}. Drafts and tags that aren't versions are skipped. */
    static int pick(String[] tags, boolean[] drafts, boolean newest) {
        int best = -1;
        for (int i = 0; i < tags.length; i++) {
            String v = version(tags[i]);
            if (drafts[i] || v == null || (!newest && !isStable(v))) continue;
            if (best < 0 || isNewer(v, version(tags[best]))) best = i;
        }
        return best;
    }

    /** The version of a tag of the form vX.Y.Z or vX.Y.Z-suffix, else null. */
    static String version(String tag) {
        return tag != null && tag.matches("v[0-9]{1,9}\\.[0-9]{1,9}\\.[0-9]{1,9}(-.*)?") ? tag.substring(1) : null;
    }

    static boolean isStable(String version) {
        return version.matches("[0-9]+\\.[0-9]+\\.0+");
    }

    static boolean isNewer(String remote, String current) {
        String[] r = remote.split("-", 2), c = current.split("-", 2);
        String[] rp = r[0].split("\\."), cp = c[0].split("\\.");
        for (int i = 0; i < Math.max(rp.length, cp.length); i++) {
            long a = i < rp.length ? Long.parseLong(rp[i]) : 0;
            long b = i < cp.length ? Long.parseLong(cp[i]) : 0;
            if (a != b) return a > b;
        }
        // The same numbers: a release is newer than its pre-release.
        return r.length == 1 && c.length == 2;
    }
}
