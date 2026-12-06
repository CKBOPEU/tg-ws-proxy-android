package com.amurcanov.tgwsproxy

import android.content.Context
import android.content.pm.PackageManager
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import java.io.File
import java.net.HttpURLConnection
import java.net.URL
import java.security.MessageDigest

@Suppress("DEPRECATION")
suspend fun prepareUpdate(context: Context, release: AppReleaseInfo): File = withContext(Dispatchers.IO) {
    val directory = File(context.cacheDir, "updates").apply { mkdirs() }
    val temp = File.createTempFile("download-", ".apk", directory)
    val connection = URL(release.downloadUrl).openConnection() as HttpURLConnection
    try {
        connection.connectTimeout = 12_000
        connection.readTimeout = 30_000
        check(connection.responseCode == 200 && connection.url.protocol == "https")
        val digest = MessageDigest.getInstance("SHA-256")
        var size = 0L
        connection.inputStream.use { input ->
            temp.outputStream().use { output ->
                val buffer = ByteArray(32 * 1024)
                while (true) {
                    val count = input.read(buffer)
                    if (count < 0) break
                    size += count
                    check(size <= release.size)
                    digest.update(buffer, 0, count)
                    output.write(buffer, 0, count)
                }
            }
        }
        check(size == release.size && digest.digest().joinToString("") { "%02x".format(it) } == release.digest)
        val pm = context.packageManager
        val archive = requireNotNull(pm.getPackageArchiveInfo(temp.path, PackageManager.GET_SIGNATURES))
        val current = pm.getPackageInfo(context.packageName, PackageManager.GET_SIGNATURES)
        check(archive.packageName == context.packageName && archive.versionName == release.versionTag.drop(1))
        check(archive.versionCode >= current.versionCode)
        check(!archive.signatures.isNullOrEmpty() && archive.signatures!!.toSet() == current.signatures?.toSet())
        File(directory, "${release.digest}.apk").also { check(temp.renameTo(it)) }
    } finally {
        connection.disconnect()
        temp.delete()
    }
}
