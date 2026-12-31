package com.clay.mudclient;

import java.nio.file.Files;
import java.nio.file.Paths;

/** release-pick.txt through ReleasePick.java (src/platform.rs runs it, and the same table through its own). */
public class ReleasePickTest {
    public static void main(String[] args) throws Exception {
        int cases = 0;
        for (String line : Files.readAllLines(Paths.get(args[0]))) {
            if (line.isEmpty() || line.startsWith("#")) continue;
            cases++;
            String[] w = line.trim().split("\\s+");
            String got;
            if (w[0].equals("newer")) {
                got = String.valueOf(ReleasePick.isNewer(w[2], w[3]));
            } else {
                int n = w.length - 2;
                String[] tags = new String[n];
                boolean[] drafts = new boolean[n];
                for (int i = 0; i < n; i++) {
                    drafts[i] = w[i + 2].startsWith("!");
                    tags[i] = drafts[i] ? w[i + 2].substring(1) : w[i + 2];
                }
                int at = ReleasePick.pick(tags, drafts, w[0].equals("newest"));
                got = at < 0 ? "-" : tags[at];
            }
            if (!got.equals(w[1])) throw new AssertionError(line + ": got " + got);
        }
        System.out.println(cases + " cases");
    }
}
