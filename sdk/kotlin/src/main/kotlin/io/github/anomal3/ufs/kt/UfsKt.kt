package io.github.anomal3.ufs.kt

import com.google.gson.JsonArray
import com.google.gson.JsonElement
import com.google.gson.JsonObject
import io.github.anomal3.ufs.Storage
import io.github.anomal3.ufs.Ufs
import kotlinx.coroutines.channels.awaitClose
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.callbackFlow
import kotlinx.coroutines.future.await
import java.io.Closeable
import java.util.function.Consumer

/**
 * UFS for Kotlin (JVM and Android): suspend functions and a [Flow] of events over the Java SDK.
 *
 * ```kotlin
 * UfsClient.open { startSync(true) }.use { ufs ->
 *     val v = ufs.createVault(UfsStorage.webdav(url, user, pass, "nextcloud"), "Home", password)
 *     ufs.addKnownFolder(v["vault"].asString, "desktop")
 *     ufs.events.collect { println("${it.name} ${it.data}") }
 * }
 * ```
 */
class UfsClient private constructor(
    /** The underlying Java client. */
    val inner: Ufs,
) : Closeable {
    companion object {
        fun open(configure: Ufs.Config.() -> Unit = {}): UfsClient = UfsClient(Ufs.open(Ufs.Config().apply(configure)))

        val nativeVersion: String get() = Ufs.nativeVersion()
    }

    /** All events of this client; the Java handler is removed when the collection ends. */
    val events: Flow<Ufs.Event> = callbackFlow {
        val handler = Consumer<Ufs.Event> { trySend(it) }
        inner.onEvent(handler)
        awaitClose { inner.removeEventHandler(handler) }
    }

    /** Runs any command of docs/api.md on a UFS thread and suspends until it finishes. */
    suspend fun call(cmd: String, vararg args: Pair<String, Any?>): JsonElement? =
        inner.callAsync(cmd, jsonArgs(*args)).await()

    /** Blocking variant for quick commands. */
    fun callBlocking(cmd: String, vararg args: Pair<String, Any?>): JsonElement? = inner.call(cmd, jsonArgs(*args))

    private fun JsonElement?.obj(): JsonObject = if (this == null || isJsonNull) JsonObject() else asJsonObject
    private fun JsonElement?.arr(): JsonArray = if (this == null || isJsonNull) JsonArray() else asJsonArray

    private fun secret(password: String?, recoveryPhrase: String?): Array<Pair<String, Any?>> {
        require((password == null) != (recoveryPhrase == null)) { "give exactly one of password / recoveryPhrase" }
        return arrayOf("password" to password, "recovery_phrase" to recoveryPhrase)
    }

    // ---- vaults

    /** Returns {vault, recovery_phrase}: show the 24 words and ask the user to write them down. */
    suspend fun createVault(storage: JsonObject, name: String, password: String, deviceName: String? = null): JsonObject =
        call("vault.create", "storage" to storage, "name" to name, "password" to password, "device_name" to deviceName).obj()

    /** Connects this computer to an existing vault with the password or the recovery phrase (exactly one); returns its id. */
    suspend fun openVault(storage: JsonObject, password: String? = null, recoveryPhrase: String? = null, deviceName: String? = null): String =
        call("vault.open", "storage" to storage, *secret(password, recoveryPhrase), "device_name" to deviceName).obj()["vault"].asString

    /** Unlocks a registered vault whose key is lost on this computer (exactly one of password / recoveryPhrase). */
    suspend fun unlockVault(vault: String, password: String? = null, recoveryPhrase: String? = null) {
        call("vault.unlock", "vault" to vault, *secret(password, recoveryPhrase))
    }

    suspend fun vaults(): JsonArray = call("vault.list").arr()

    /** One element of [vaults]. */
    suspend fun vault(vault: String): JsonObject = call("vault.get", "vault" to vault).obj()

    /** New access data (token, app password, moved server); kept only if it opens the same vault. */
    suspend fun setStorage(vault: String, storage: JsonObject) {
        call("vault.set_storage", "vault" to vault, "storage" to storage)
    }

    /** Disconnects this computer from the vault (data in the storage is not touched). */
    suspend fun forgetVault(vault: String) {
        call("vault.forget", "vault" to vault)
    }

    suspend fun changePassword(vault: String, newPassword: String) {
        call("vault.change_password", "vault" to vault, "new_password" to newPassword)
    }

    /** Returns the new 24-word recovery phrase; the old one stops working. */
    suspend fun renewRecoveryPhrase(vault: String): String =
        call("vault.renew_recovery", "vault" to vault).obj()["recovery_phrase"].asString

    suspend fun devices(vault: String): JsonArray = call("vault.devices", "vault" to vault).arr()

    suspend fun capacity(vault: String): JsonObject = call("vault.capacity", "vault" to vault).obj()

    /** {kind, location, has_vault, capacity}: checks access before creating a vault. */
    suspend fun testStorage(storage: JsonObject): JsonObject = call("storage.test", "storage" to storage).obj()

    // ---- folders

    suspend fun knownFolders(): JsonArray = call("known_folders.list").arr()

    suspend fun folders(vault: String): JsonArray = call("folder.list", "vault" to vault).arr()

    /** Returns the folder id. */
    suspend fun addFolder(vault: String, localPath: String, name: String? = null, settings: JsonObject? = null): String =
        call("folder.add", "vault" to vault, "local_path" to localPath, "name" to name, "settings" to settings).obj()["folder"].asString

    /** known: desktop, documents, downloads, pictures, music, videos. Returns the folder id. */
    suspend fun addKnownFolder(vault: String, known: String, name: String? = null): String =
        call("folder.add", "vault" to vault, "known" to known, "name" to name).obj()["folder"].asString

    /** Returns a question id when the local folder already has files, otherwise null. */
    suspend fun connectFolder(vault: String, folder: String, localPath: String? = null): String? {
        val r = call("folder.connect", "vault" to vault, "folder" to folder, "local_path" to localPath).obj()
        return if (r["result"]?.asString == "needs_answer") r["question"].asString else null
    }

    suspend fun disconnectFolder(vault: String, folder: String) {
        call("folder.disconnect", "vault" to vault, "folder" to folder)
    }

    suspend fun pauseFolder(vault: String, folder: String, paused: Boolean) {
        call("folder.pause", "vault" to vault, "folder" to folder, "paused" to paused)
    }

    suspend fun setFolderSettings(vault: String, folder: String, settings: JsonObject) {
        call("folder.settings", "vault" to vault, "folder" to folder, "settings" to settings)
    }

    // ---- sync and settings

    /** Result is keyed by vault id: {ok, report | error}. */
    suspend fun syncNow(vault: String? = null) = call("sync.now", "vault" to vault)

    suspend fun startSync() {
        call("sync.start")
    }

    suspend fun stopSync() {
        call("sync.stop")
    }

    suspend fun syncStatus(): JsonObject = call("sync.status").obj()

    suspend fun settings(): JsonObject = call("settings.get").obj()

    /** Changes the given settings fields; returns the new settings. */
    suspend fun setSettings(changes: Map<String, Any?>): JsonObject =
        call("settings.set", *changes.map { it.key to it.value }.toTypedArray()).obj()

    // ---- questions

    suspend fun questions(vault: String? = null) = call("questions.list", "vault" to vault)!!.asJsonArray

    suspend fun answer(vault: String, question: String, choice: String, applyToSimilar: Boolean = false) =
        call("questions.answer", "vault" to vault, "question" to question, "choice" to choice, "apply_to_similar" to applyToSimilar)

    // ---- history

    /** [{id, folder, path, reason, time_ms, size}]. */
    suspend fun history(vault: String, folder: String? = null, path: String? = null): JsonArray =
        call("history.list", "vault" to vault, "folder" to folder, "path" to path).arr()

    /** Copies a version back into its folder; returns the restored path. */
    suspend fun restore(vault: String, versionId: Long): String =
        call("history.restore", "vault" to vault, "id" to versionId).obj()["path"].asString

    override fun close() = inner.close()
}

private val gson = com.google.gson.Gson()

internal fun jsonArgs(vararg args: Pair<String, Any?>): JsonObject = JsonObject().apply {
    for ((k, v) in args) if (v != null) add(k, if (v is JsonElement) v else gson.toJsonTree(v))
}

/** Same storage helpers as the Java SDK. */
typealias UfsStorage = Storage
