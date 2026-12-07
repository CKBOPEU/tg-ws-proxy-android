package com.amurcanov.tgwsproxy;

/** Detects a run of rejected local handshakes without signs of a working connection. */
final class ProxyConnectionHint {
    enum Decision { KEEP, SHOW, CLEAR }

    private static final long WINDOW_MS = 60_000L;
    private static final long COOLDOWN_MS = 30 * WINDOW_MS;
    private static final long REJECTED_THRESHOLD = 8;

    private long windowStartedAt = -1;
    private long badAtWindowStart;
    private long previousGood;
    private long previousTraffic;
    private long previousBad;
    private long lastShownAt = -1;
    private boolean shown;

    Decision sample(long now, long bad, long good, long traffic, int active) {
        boolean initialized = windowStartedAt >= 0;
        boolean reset = initialized &&
            (bad < previousBad || good < previousGood || traffic < previousTraffic);
        boolean working = active > 0 ||
            (initialized && !reset && (good > previousGood || traffic > previousTraffic));
        previousBad = bad;
        previousGood = good;
        previousTraffic = traffic;

        if (!initialized || reset || working || now - windowStartedAt >= WINDOW_MS) {
            windowStartedAt = now;
            badAtWindowStart = bad;
            if ((working || reset) && shown) {
                shown = false;
                return Decision.CLEAR;
            }
            return Decision.KEEP;
        }
        if (bad - badAtWindowStart >= REJECTED_THRESHOLD &&
            (lastShownAt < 0 || now - lastShownAt >= COOLDOWN_MS)) {
            lastShownAt = now;
            shown = true;
            return Decision.SHOW;
        }
        return Decision.KEEP;
    }
}
