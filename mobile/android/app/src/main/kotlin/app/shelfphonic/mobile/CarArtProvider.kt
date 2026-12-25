package app.shelfphonic.mobile

import android.content.ContentProvider
import android.content.ContentValues
import android.database.Cursor
import android.net.Uri
import android.os.ParcelFileDescriptor
import java.io.File
import java.io.FileNotFoundException

/**
 * Cover pictures for Android Auto and the media session. Any app may call this, so it opens
 * one kind of name in one folder, for reading, and does nothing else. The names are made
 * in lib/car/car_art.dart, which also fills and empties the folder.
 */
class CarArtProvider : ContentProvider() {
    private val name = Regex("[0-9a-f]{32}\\.jpg")

    override fun onCreate() = true

    override fun openFile(uri: Uri, mode: String): ParcelFileDescriptor {
        val file = uri.pathSegments.singleOrNull()
        if (mode != "r" || file == null || !name.matches(file)) throw FileNotFoundException()
        val folder = File(requireNotNull(context).filesDir, "car_art")
        return ParcelFileDescriptor.open(File(folder, file), ParcelFileDescriptor.MODE_READ_ONLY)
    }

    override fun getType(uri: Uri) = "image/*"

    override fun query(
        uri: Uri,
        projection: Array<out String>?,
        selection: String?,
        selectionArgs: Array<out String>?,
        sortOrder: String?,
    ): Cursor? = null

    override fun insert(uri: Uri, values: ContentValues?): Uri? = null

    override fun delete(uri: Uri, selection: String?, selectionArgs: Array<out String>?) = 0

    override fun update(
        uri: Uri,
        values: ContentValues?,
        selection: String?,
        selectionArgs: Array<out String>?,
    ) = 0
}
