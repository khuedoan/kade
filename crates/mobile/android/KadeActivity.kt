package dev.kade.mobile

import android.content.Context
import android.content.pm.PackageManager
import android.os.Bundle
import android.system.Os
import dev.gpui.mobile.GpuiInputActivity

class KadeActivity : GpuiInputActivity() {
    private external fun init(context: Context)
    private var scanner: KadeCamera? = null

    override fun onCreate(state: Bundle?) {
        Os.setenv("HOME", filesDir.absolutePath, true)
        Os.setenv("TMPDIR", cacheDir.absolutePath, true)
        System.loadLibrary("kade_mobile")
        init(applicationContext)
        super.onCreate(state)
    }

    // Called from the Rust workspace over JNI.
    fun camera(token: Long) = runOnUiThread {
        if (token < 0 && scanner?.token != -token) return@runOnUiThread
        scanner?.close()
        scanner = if (token > 0) KadeCamera(this, token) else null
        scanner?.start()
    }

    override fun onRequestPermissionsResult(code: Int, permissions: Array<out String>, grants: IntArray) {
        super.onRequestPermissionsResult(code, permissions, grants)
        if (code == KadeCamera.PERMISSION) {
            if (grants.firstOrNull() == PackageManager.PERMISSION_GRANTED) scanner?.start()
            else scanner?.fail()
        }
    }

    override fun onStop() {
        scanner?.fail()
        scanner = null
        super.onStop()
    }
}
