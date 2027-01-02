package com.clay.mudclient;

import java.nio.file.Files;
import java.nio.file.Paths;

/** login2.txt through Login2.java (src/login2.rs runs it, and the same table through its own). */
public class Login2Test {
    public static void main(String[] args) throws Exception {
        int cases = 0;
        for (String line : Files.readAllLines(Paths.get(args[0]))) {
            if (line.isEmpty() || line.startsWith("#")) continue;
            cases++;
            String[] w = line.trim().split("\\s+");
            for (int i = 0; i < w.length; i++) if (w[i].equals("-")) w[i] = "";
            Login2 got = Login2.answer(w[0], w[1], w[2], w[3], w[5], w[6], w[4]);
            if (!got.proof.equals(w[7])) throw new AssertionError(line + ": client " + got.proof);
            if (!got.serverProofForTest().equals(w[8])) throw new AssertionError(line + ": server " + got.serverProofForTest());
            if (!got.serverProved(w[8]) || got.serverProved(w[7]) || got.serverProved("") || got.serverProved(null)) throw new AssertionError(line + ": serverProved");
        }
        if (Login2.answer("password", "k", "short", "c", "x", "") != null) throw new AssertionError("a salt that is none");
        System.out.println(cases + " cases");
    }
}
