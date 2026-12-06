package com.amurcanov.tgwsproxy

import android.content.Context
import android.util.Log
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject
import java.net.HttpURLConnection
import java.net.URL

const val UPDATE_CHECK_NEVER = -1
const val DEFAULT_UPDATE_CHECK_INTERVAL_HOURS = 12
private const val UPDATE_LOG_TAG = "TgWsProxy"
// Репозиторий, из которого приложение берёт обновления и на который ведут ссылки в UI.
const val PROJECT_REPO = "CKBOPEU/tg-ws-proxy-android"
const val PROJECT_REPO_URL = "https://github.com/$PROJECT_REPO"
private const val RELEASE_MANIFEST_URL = "$PROJECT_REPO_URL/releases/latest/download/update.json"
private const val MANIFEST_MAX_BYTES = 8192
private const val MAX_APK_BYTES = 128L * 1024 * 1024
private val STABLE_RELEASE_TAG = Regex("""v[0-9]+(?:\.[0-9]+){2}""")
private val APK_SHA256 = Regex("[0-9a-f]{64}")
private const val GITHUB_RELEASES_URL = "https://api.github.com/repos/$PROJECT_REPO/releases?per_page=30"
private const val GITHUB_API_RATE_LIMIT_FALLBACK_MS = 30L * 60L * 1000L
private val VERSION_NUMBER_REGEX = Regex("\\d+(?:\\.\\d+)*")
@Volatile
private var githubApiCooldownUntilMs = 0L

fun updateIntervalHoursToMillis(hours: Int): Long? = when {
    hours <= 0 -> null
    else -> hours * 60L * 60L * 1000L
}

fun updateIntervalLabel(context: Context, hours: Int): String = when (hours) {
    7 -> context.getString(R.string.interval_7h)
    24 -> context.getString(R.string.interval_24h)
    48 -> context.getString(R.string.interval_48h)
    UPDATE_CHECK_NEVER -> context.getString(R.string.interval_never)
    else -> context.getString(R.string.interval_hours, hours)
}

fun updateIntervalLabel(hours: Int): String = when (hours) {
    7 -> "7 h"
    24 -> "24 h"
    48 -> "48 h"
    UPDATE_CHECK_NEVER -> "Never"
    else -> "$hours h"
}

data class AppReleaseInfo(
    val versionTag: String,
    val downloadUrl: String,
    val digest: String,
    val size: Long
)

const val UPDATE_DIALOG_ACTION_POSTPONED = "postponed"
const val UPDATE_DIALOG_ACTION_UPDATE = "update"

// A successful empty result means that the fork has no installable release yet.
suspend fun fetchLatestReleaseInfo(): Result<AppReleaseInfo?> = withContext(Dispatchers.IO) {
    runCatching {
        // Stable releases publish a small descriptor alongside the signed APK.
        // Fall back to the API while migrating and when a manifest is unavailable.
        fetchReleaseManifest()?.let { return@runCatching it }
        val releases = JSONArray(requireNotNull(fetchGitHubApi(GITHUB_RELEASES_URL)))
        var best: AppReleaseInfo? = null
        for (i in 0 until releases.length()) {
            val release = releases.getJSONObject(i)
            if (release.optBoolean("draft") || release.optBoolean("prerelease")) continue
            val tag = release.optString("tag_name")
            if (!STABLE_RELEASE_TAG.matches(tag)) continue
            val assetName = "tg-ws-proxy-${tag.drop(1)}-universal.apk"
            val url = "$PROJECT_REPO_URL/releases/download/$tag/$assetName"
            val assets = release.optJSONArray("assets") ?: continue
            for (index in 0 until assets.length()) {
                val asset = assets.getJSONObject(index)
                if (asset.optString("name") != assetName || asset.optString("browser_download_url") != url) continue
                val digest = asset.optString("digest")
                val size = asset.optLong("size")
                if (!digest.startsWith("sha256:") || !APK_SHA256.matches(digest.removePrefix("sha256:")) || size !in 1L..MAX_APK_BYTES) continue
                if (best == null || isNewerVersion(best.versionTag, tag)) {
                    best = AppReleaseInfo(tag, url, digest.removePrefix("sha256:"), size)
                }
            }
        }
        best
    }
}

private fun fetchReleaseManifest(): AppReleaseInfo? {
    val body = fetchHttpText(
        url = RELEASE_MANIFEST_URL, sourceLabel = "Release manifest",
        accept = "application/json", maxBytes = MANIFEST_MAX_BYTES
    ) ?: return null
    val info = runCatching {
        val json = JSONObject(body)
        val schema = json.opt("schema")
        val tag = json.opt("tag") as? String ?: return@runCatching null
        val digest = json.opt("sha256") as? String ?: return@runCatching null
        val size = when (val value = json.opt("size")) {
            is Int -> value.toLong()
            is Long -> value
            else -> return@runCatching null
        }
        if (schema != 1 || !STABLE_RELEASE_TAG.matches(tag) ||
            !APK_SHA256.matches(digest) || size !in 1L..MAX_APK_BYTES) return@runCatching null

        // Never accept a download URL supplied by the descriptor.
        val apkName = "tg-ws-proxy-${tag.drop(1)}-universal.apk"
        AppReleaseInfo(tag, "$PROJECT_REPO_URL/releases/download/$tag/$apkName", digest, size)
    }.getOrNull()
    if (info == null) Log.w(UPDATE_LOG_TAG, "[WARN] Update check: invalid release manifest")
    return info
}

fun isNewerVersion(local: String, remote: String): Boolean {
    val localParts = versionParts(local)
    val remoteParts = versionParts(remote)
    if (remoteParts.isEmpty()) return false

    val maxLen = maxOf(localParts.size, remoteParts.size)

    for (i in 0 until maxLen) {
        val l = localParts.getOrElse(i) { 0 }
        val r = remoteParts.getOrElse(i) { 0 }
        if (r > l) return true
        if (r < l) return false
    }

    // Номера совпали: стабильная 1.3.0 новее беты 1.3.0-beta.1 / сборки 1.3.0-dev.N.
    return isPreReleaseTag(local) && !isPreReleaseTag(remote)
}

private fun fetchGitHubApi(url: String): String? {
    val now = System.currentTimeMillis()
    if (now < githubApiCooldownUntilMs) {
        return null
    }

    return fetchHttpText(
        url = url,
        sourceLabel = "GitHub API",
        accept = "application/vnd.github+json",
        isGitHubApi = true
    )
}

private fun fetchHttpText(
    url: String,
    sourceLabel: String,
    accept: String,
    isGitHubApi: Boolean = false,
    maxBytes: Int = 2 * 1024 * 1024
): String? {
    var conn: HttpURLConnection? = null
    return try {
        conn = URL(url).openConnection() as HttpURLConnection
        applyNoCacheHeaders(conn)
        conn.requestMethod = "GET"
        conn.setRequestProperty("Accept", accept)
        if (isGitHubApi) {
            conn.setRequestProperty("X-GitHub-Api-Version", "2022-11-28")
        }
        conn.setRequestProperty("User-Agent", "TGWSProxyAndroid/${BuildConfig.VERSION_NAME}")
        conn.connectTimeout = 8_000
        conn.readTimeout = 8_000

        val responseCode = conn.responseCode
        check(conn.url.protocol == "https") { "Non-HTTPS update response" }
        val stream = if (responseCode in 200..299) conn.inputStream else conn.errorStream
        val response = stream?.use { input ->
            val limit = if (responseCode in 200..299) maxBytes else 8192
            val out = java.io.ByteArrayOutputStream()
            val buffer = ByteArray(4096)
            while (true) {
                val count = input.read(buffer)
                if (count < 0) break
                check(out.size() + count <= limit) { "Update response too large" }
                out.write(buffer, 0, count)
            }
            out.toString(Charsets.UTF_8.name())
        }.orEmpty()

        if (responseCode in 200..299) {
            if (isGitHubApi) {
                githubApiCooldownUntilMs = 0L
            }
            response
        } else {
            if (isGitHubApi) {
                noteGitHubApiCooldown(conn, responseCode, response)
            }
            Log.w(
                UPDATE_LOG_TAG,
                "[WARN] Update check: $sourceLabel returned HTTP $responseCode"
            )
            null
        }
    } catch (e: Exception) {
        Log.w(UPDATE_LOG_TAG, "[WARN] Update check: $sourceLabel request failed", e)
        null
    } finally {
        conn?.disconnect()
    }
}

private fun applyNoCacheHeaders(conn: HttpURLConnection) {
    conn.useCaches = false
    conn.setRequestProperty("Cache-Control", "no-cache, no-store, max-age=0")
    conn.setRequestProperty("Pragma", "no-cache")
    conn.setRequestProperty("Expires", "0")
}

private fun noteGitHubApiCooldown(conn: HttpURLConnection, responseCode: Int, response: String) {
    if (responseCode != HttpURLConnection.HTTP_FORBIDDEN && responseCode != 429) {
        return
    }

    val now = System.currentTimeMillis()
    val retryAfterUntil = conn
        .getHeaderField("Retry-After")
        ?.trim()
        ?.toLongOrNull()
        ?.takeIf { it > 0L }
        ?.let { now + it * 1000L }
    val rateLimitResetUntil = conn
        .getHeaderField("X-RateLimit-Reset")
        ?.trim()
        ?.toLongOrNull()
        ?.takeIf { it > 0L }
        ?.let { it * 1000L }
    val fallbackUntil = now + if (response.contains("rate limit", ignoreCase = true)) {
        GITHUB_API_RATE_LIMIT_FALLBACK_MS
    } else {
        5L * 60L * 1000L
    }

    val cooldownUntil = listOfNotNull(retryAfterUntil, rateLimitResetUntil)
        .filter { it > now }
        .minOrNull()
        ?: fallbackUntil

    if (cooldownUntil > githubApiCooldownUntilMs) {
        githubApiCooldownUntilMs = cooldownUntil
        Log.w(
            UPDATE_LOG_TAG,
            "[WARN] Update check: GitHub API cooldown ${(cooldownUntil - now) / 1000}s after HTTP $responseCode"
        )
    }
}

private fun versionParts(version: String): List<Int> {
    val normalized = VERSION_NUMBER_REGEX.find(version.trim())?.value ?: return emptyList()
    return normalized.split(".").mapNotNull { it.toIntOrNull() }
}

private fun isPreReleaseTag(tag: String): Boolean {
    val number = VERSION_NUMBER_REGEX.find(tag)?.value ?: return false
    return tag.substringAfter(number, "").startsWith("-")
}
