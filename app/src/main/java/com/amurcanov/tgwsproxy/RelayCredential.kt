package com.amurcanov.tgwsproxy

import android.content.Context
import java.io.DataInputStream
import java.io.File
import java.net.URL
import javax.net.ssl.HttpsURLConnection
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext

object RelayCredential {
    enum class Result { READY, LIMITED, UNAVAILABLE }
    private const val endpoint = "https://aerolink-beta.kopytovdv1999.workers.dev/v1/credential"
    // The server expires keys after 14 days. Renew on the next foreground start after day 13.
    private const val localLifetime = 13L * 24 * 60 * 60 * 1000
    private val format = Regex("[0-9a-f]{64}")
    private val mutex = Mutex()

    private fun file(context: Context) = File(context.noBackupFilesDir, "openbeta.credential")

    fun read(context: Context): String = runCatching {
        val path = file(context)
        if (path.length() !in 66L..90L) return ""
        val fields = path.readText().split('\n')
        if (fields.size != 2) return ""
        val age = System.currentTimeMillis() - (fields[0].toLongOrNull() ?: return "")
        if (age !in 0 until localLifetime) return ""
        fields[1].takeIf(format::matches).orEmpty()
    }.getOrDefault("")

    suspend fun provision(context: Context): Result = mutex.withLock {
        withContext(Dispatchers.IO) {
            if (read(context).isNotEmpty()) return@withContext Result.READY
            try {
                val connection = URL(endpoint).openConnection() as HttpsURLConnection
                try {
                    connection.requestMethod = "POST"
                    connection.instanceFollowRedirects = false
                    connection.useCaches = false
                    connection.connectTimeout = 5000
                    connection.readTimeout = 5000
                    when (connection.responseCode) {
                        429 -> Result.LIMITED
                        201 -> {
                            if (!connection.contentType.orEmpty().startsWith("text/plain")) return@withContext Result.UNAVAILABLE
                            val bytes = ByteArray(64)
                            val validLength = DataInputStream(connection.inputStream).use {
                                it.readFully(bytes)
                                it.read() == -1
                            }
                            val token = String(bytes, Charsets.US_ASCII)
                            if (!validLength || !format.matches(token)) return@withContext Result.UNAVAILABLE
                            val dest = file(context)
                            val temp = File(context.noBackupFilesDir, "openbeta.credential.tmp")
                            temp.writeText("${System.currentTimeMillis()}\n$token")
                            if (temp.renameTo(dest)) Result.READY else {
                                temp.delete()
                                Result.UNAVAILABLE
                            }
                        }
                        else -> Result.UNAVAILABLE
                    }
                } finally {
                    connection.disconnect()
                }
            } catch (e: CancellationException) {
                throw e
            } catch (_: Exception) {
                Result.UNAVAILABLE
            }
        }
    }
}
