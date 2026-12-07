package com.amurcanov.tgwsproxy;

import static com.amurcanov.tgwsproxy.ProxyConnectionHint.Decision.*;

public final class ConnectionHintTest {
    private static void expect(String name, ProxyConnectionHint.Decision expected,
                               ProxyConnectionHint.Decision actual) {
        if (expected != actual) {
            throw new AssertionError(name + ": expected " + expected + ", got " + actual);
        }
    }

    public static void main(String[] args) {
        var hint = new ProxyConnectionHint();
        expect("start", KEEP, hint.sample(0, 0, 0, 0));
        expect("below threshold", KEEP, hint.sample(40_000, 7, 0, 0));
        expect("minute boundary, no established route", SHOW, hint.sample(60_000, 8, 0, 0));
        expect("cooldown", KEEP, hint.sample(62_000, 20, 0, 0));
        expect("route reestablished", CLEAR, hint.sample(64_000, 20, 0, 1));
        expect("idle established route", KEEP, hint.sample(70_000, 45, 0, 1));
        expect("proven data transfer", KEEP, hint.sample(73_000, 60, 200, 0));
        expect("one rejection after recovery", KEEP, hint.sample(76_000, 61, 200, 0));

        var expiry = new ProxyConnectionHint();
        expiry.sample(0, 0, 0, 0);
        expiry.sample(10_000, 7, 0, 0);
        expiry.sample(40_000, 7, 0, 0);
        expect("old failures expire", KEEP, expiry.sample(70_000, 8, 0, 0));
        expect("fresh failures reach threshold", SHOW, expiry.sample(73_000, 15, 0, 0));
        expect("counter reset clears", CLEAR, expiry.sample(76_000, 0, 0, 0));

        var suspended = new ProxyConnectionHint();
        suspended.sample(0, 0, 0, 0);
        expect("unknown timing during long sleep", KEEP, suspended.sample(100_000, 8, 0, 0));
        expect("pending sockets are not passed as established", SHOW, suspended.sample(103_000, 16, 0, 0));
        expect("traffic alone clears", CLEAR, suspended.sample(106_000, 16, 1, 0));
        System.out.println("Connection hint regression cases passed");
    }
}
