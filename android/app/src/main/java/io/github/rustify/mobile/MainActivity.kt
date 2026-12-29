package io.github.rustify.mobile

import android.Manifest
import android.content.Intent
import android.content.pm.PackageManager
import android.graphics.Color
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.provider.OpenableColumns
import androidx.activity.OnBackPressedCallback
import androidx.activity.result.contract.ActivityResultContracts
import androidx.core.app.ActivityCompat
import androidx.core.content.ContextCompat
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsControllerCompat
import com.google.androidgamesdk.GameActivity
import java.io.File
import java.util.concurrent.Executors

class MainActivity : GameActivity() {
    private val ioExecutor = Executors.newSingleThreadExecutor()

    private val mediaPicker = registerForActivityResult(
        ActivityResultContracts.OpenDocument()
    ) { uri: Uri? ->
        if (uri == null) {
            nativeOnMediaPicked("")
            return@registerForActivityResult
        }
        ioExecutor.execute {
            val savedPath = copyMediaToAppStorage(uri)
            nativeOnMediaPicked(savedPath ?: "")
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)

        // Edge-to-edge Liquid Glass behind status bar and gesture navigation bar.
        WindowCompat.setDecorFitsSystemWindows(window, false)
        @Suppress("DEPRECATION")
        window.statusBarColor = Color.TRANSPARENT
        @Suppress("DEPRECATION")
        window.navigationBarColor = Color.TRANSPARENT
        WindowInsetsControllerCompat(window, window.decorView).apply {
            isAppearanceLightStatusBars = false
            isAppearanceLightNavigationBars = false
        }

        // Request media notification permission on Android 13+ so lockscreen controls appear.
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
            ContextCompat.checkSelfPermission(this, Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
        ) {
            ActivityCompat.requestPermissions(this, arrayOf(Manifest.permission.POST_NOTIFICATIONS), 1001)
        }

        onBackPressedDispatcher.addCallback(this, object : OnBackPressedCallback(true) {
            override fun handleOnBackPressed() {
                nativeOnMediaAction(ACTION_BACK)
            }
        })
    }

    @Suppress("unused")
    fun openUrl(url: String) {
        runOnUiThread {
            try {
                val intent = Intent(Intent.ACTION_VIEW, Uri.parse(url)).apply {
                    addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                }
                startActivity(intent)
            } catch (_: Exception) {
            }
        }
    }

    @Suppress("unused")
    fun showError(message: String) {
        runOnUiThread {
            try {
                android.app.AlertDialog.Builder(this)
                    .setTitle("Rustify — Erro ao iniciar")
                    .setMessage(message)
                    .setPositiveButton("Copiar") { _, _ ->
                        val cm = getSystemService(CLIPBOARD_SERVICE) as? android.content.ClipboardManager
                        cm?.setPrimaryClip(android.content.ClipData.newPlainText("Rustify error", message))
                    }
                    .setNegativeButton("Fechar", null)
                    .show()
            } catch (_: Exception) {
            }
        }
    }

    @Suppress("unused")
    fun pickBackgroundMedia() {
        runOnUiThread {
            try {
                mediaPicker.launch(arrayOf("image/gif", "image/png", "image/jpeg", "image/webp"))
            } catch (_: Exception) {
                nativeOnMediaPicked("")
            }
        }
    }

    @Suppress("unused")
    fun updatePlayback(title: String, artist: String, playing: Boolean) {
        runOnUiThread {
            try {
                val intent = Intent(this, PlaybackService::class.java).apply {
                    action = if (title.isEmpty()) PlaybackService.ACTION_STOP else PlaybackService.ACTION_UPDATE
                    putExtra(PlaybackService.EXTRA_TITLE, title)
                    putExtra(PlaybackService.EXTRA_ARTIST, artist)
                    putExtra(PlaybackService.EXTRA_PLAYING, playing)
                }
                if (title.isEmpty()) {
                    stopService(intent)
                } else if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                    startForegroundService(intent)
                } else {
                    startService(intent)
                }
            } catch (_: Exception) {
            }
        }
    }

    private fun copyMediaToAppStorage(uri: Uri): String? {
        return try {
            val mime = contentResolver.getType(uri).orEmpty()
            val displayName = queryDisplayName(uri)
            val ext = when {
                mime.contains("gif", ignoreCase = true) -> "gif"
                mime.contains("png", ignoreCase = true) -> "png"
                mime.contains("webp", ignoreCase = true) -> "webp"
                mime.contains("jpeg", ignoreCase = true) || mime.contains("jpg", ignoreCase = true) -> "jpg"
                displayName != null && displayName.contains('.') -> displayName.substringAfterLast('.').lowercase()
                else -> "gif"
            }
            val dir = File(filesDir, "backgrounds").apply { mkdirs() }
            // Keep one clean copy per picked file so storage never grows unbounded.
            val stamp = System.currentTimeMillis()
            dir.listFiles()?.forEach { old ->
                if (old.isFile) old.delete()
            }
            val target = File(dir, "bg_$stamp.$ext")
            contentResolver.openInputStream(uri)?.use { input ->
                target.outputStream().use { output ->
                    input.copyTo(output)
                }
            } ?: return null
            target.absolutePath
        } catch (_: Exception) {
            null
        }
    }

    private fun queryDisplayName(uri: Uri): String? {
        return contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { c ->
            if (c.moveToFirst()) c.getString(0) else null
        }
    }

    companion object {
        const val ACTION_TOGGLE = 0
        const val ACTION_NEXT = 1
        const val ACTION_PREVIOUS = 2
        const val ACTION_BACK = 3

        init {
            System.loadLibrary("rustify")
        }

        @JvmStatic
        external fun nativeOnMediaPicked(path: String)

        @JvmStatic
        external fun nativeOnMediaAction(action: Int)

        fun dispatchMediaAction(action: Int) {
            try {
                nativeOnMediaAction(action)
            } catch (_: UnsatisfiedLinkError) {
            }
        }
    }
}
