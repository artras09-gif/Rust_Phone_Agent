package io.phonehub.usb

import android.content.ContentValues
import android.content.Context
import android.database.sqlite.SQLiteDatabase
import android.database.sqlite.SQLiteOpenHelper
import java.security.MessageDigest

internal class CommandJournal(context: Context) : SQLiteOpenHelper(context, "commands.db", null, 1) {
    override fun onCreate(db: SQLiteDatabase) {
        db.execSQL("CREATE TABLE commands (id TEXT PRIMARY KEY NOT NULL, digest BLOB NOT NULL, result TEXT)")
    }

    override fun onUpgrade(db: SQLiteDatabase, oldVersion: Int, newVersion: Int) =
        error("Unsupported command journal upgrade")

    fun execute(id: String, command: String, action: () -> String): String {
        require(validId(id))
        val digest = MessageDigest.getInstance("SHA-256").digest(command.toByteArray())
        val db = writableDatabase
        val added = db.insertWithOnConflict("commands", null, ContentValues().apply {
            put("id", id)
            put("digest", digest)
        }, SQLiteDatabase.CONFLICT_IGNORE)
        if (added == -1L) {
            db.rawQuery("SELECT digest, result FROM commands WHERE id = ?", arrayOf(id)).use {
                check(it.moveToFirst() && MessageDigest.isEqual(digest, it.getBlob(0))) {
                    "Идентификатор уже принадлежит другой команде"
                }
                return it.getString(1) ?: error("Результат команды неизвестен")
            }
        }
        val result = action()
        check(db.update("commands", ContentValues().apply { put("result", result) },
            "id = ?", arrayOf(id)) == 1)
        return result
    }

    fun applied(ids: List<String>): List<String> {
        require(ids.size in 1..16 && ids.all(::validId))
        val marks = ids.joinToString(",") { "?" }
        val result = mutableListOf<String>()
        readableDatabase.rawQuery("SELECT id FROM commands WHERE result IS NOT NULL AND id IN ($marks)",
            ids.toTypedArray()).use { cursor ->
            while (cursor.moveToNext()) result.add(cursor.getString(0))
        }
        return result
    }

    private fun validId(id: String): Boolean =
        id.length == 32 && id.all { char -> char in '0'..'9' || char in 'a'..'f' }
}
