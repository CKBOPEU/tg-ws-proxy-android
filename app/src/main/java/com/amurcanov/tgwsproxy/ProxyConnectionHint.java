package com.amurcanov.tgwsproxy;

import java.util.ArrayDeque;

/** Detects a run of rejected local handshakes without signs of a working connection. */
final class ProxyConnectionHint {
    enum Decision { KEEP, SHOW, CLEAR }

    private static final long WINDOW_MS = 60_000L;
    private static final long COOLDOWN_MS = 30 * WINDOW_MS;
    private static final int REJECTED_THRESHOLD = 8;

    private static final class Sample {
        final long at;
        final int count;

        Sample(long at, int count) {
            this.at = at;
            this.count = count;
        }
    }

    private final ArrayDeque<Sample> rejected = new ArrayDeque<>();
    private int rejectedInWindow;
    private long previousAt = -1;
    private long previousBad;
    private long previousTraffic;
    private long lastShownAt = -1;
    private boolean shown;

    Decision sample(long now, long bad, long traffic, int establishedRoutes) {
        boolean initialized = previousAt >= 0;
        boolean reset = initialized &&
            (now < previousAt || bad < previousBad || traffic < previousTraffic);
        boolean working = establishedRoutes > 0 ||
            (initialized && !reset && traffic > previousTraffic);
        boolean longGap = initialized && !reset && now - previousAt > WINDOW_MS;
        long badDelta = initialized && !reset ? bad - previousBad : 0;
        previousAt = now;
        previousBad = bad;
        previousTraffic = traffic;

        if (!initialized || reset || working || longGap) {
            rejected.clear();
            rejectedInWindow = 0;
            if ((working || reset) && shown) {
                shown = false;
                return Decision.CLEAR;
            }
            return Decision.KEEP;
        }

        // Retire old samples without resetting all recent failures at a fixed boundary.
        while (!rejected.isEmpty() && now - rejected.peekFirst().at >= WINDOW_MS) {
            rejectedInWindow -= rejected.removeFirst().count;
        }
        if (badDelta > 0) {
            int count = (int) Math.min(badDelta, REJECTED_THRESHOLD);
            rejected.addLast(new Sample(now, count));
            rejectedInWindow += count;
        }
        if (rejectedInWindow >= REJECTED_THRESHOLD &&
            (lastShownAt < 0 || now - lastShownAt >= COOLDOWN_MS)) {
            lastShownAt = now;
            shown = true;
            return Decision.SHOW;
        }
        return Decision.KEEP;
    }
}
