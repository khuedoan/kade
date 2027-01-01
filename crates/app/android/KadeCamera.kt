package dev.kade.mobile

import android.Manifest
import android.app.Activity
import android.content.pm.PackageManager
import android.graphics.ImageFormat
import android.hardware.camera2.*
import android.hardware.camera2.params.OutputConfiguration
import android.hardware.camera2.params.SessionConfiguration
import android.media.ImageReader

internal class KadeCamera(private val activity: Activity, val token: Long) : CameraDevice.StateCallback() {
    companion object {
        const val PERMISSION = 182
        @JvmStatic private external fun frame(token: Long, pixels: ByteArray, stride: Int, rotation: Int)
    }

    private var reader: ImageReader? = null
    private var camera: CameraDevice? = null
    private var closed = false
    private var orientation = 0
    private var next = 0L

    private inline fun capture(block: () -> Unit) {
        if (closed) return
        try {
            block()
        } catch (_: CameraAccessException) {
            fail()
        } catch (_: RuntimeException) {
            fail()
        }
    }

    fun start() = capture {
        if (activity.checkSelfPermission(Manifest.permission.CAMERA) != PackageManager.PERMISSION_GRANTED) {
            activity.requestPermissions(arrayOf(Manifest.permission.CAMERA), PERMISSION)
            return@capture
        }
        val manager = activity.getSystemService(CameraManager::class.java) ?: return@capture fail()
        for (id in manager.cameraIdList) {
            val info = manager.getCameraCharacteristics(id)
            if (info[CameraCharacteristics.LENS_FACING] != CameraCharacteristics.LENS_FACING_BACK) continue
            orientation = info[CameraCharacteristics.SENSOR_ORIENTATION] ?: continue
            manager.openCamera(id, activity.mainExecutor, this)
            return@capture
        }
        fail()
    }

    override fun onOpened(device: CameraDevice) {
        if (closed) return device.close()
        camera = device
        capture {
            val source = ImageReader.newInstance(640, 480, ImageFormat.YUV_420_888, 2)
            reader = source
            source.setOnImageAvailableListener(::read, null)
            val surface = source.surface
            val request = device.createCaptureRequest(CameraDevice.TEMPLATE_PREVIEW).apply {
                addTarget(surface)
            }.build()
            val callback = object : CameraCaptureSession.StateCallback() {
                override fun onConfigured(session: CameraCaptureSession) = capture {
                    session.setRepeatingRequest(request, null, null)
                }

                override fun onConfigureFailed(session: CameraCaptureSession) = fail()
            }
            device.createCaptureSession(SessionConfiguration(
                SessionConfiguration.SESSION_REGULAR, listOf(OutputConfiguration(surface)),
                activity.mainExecutor, callback
            ))
        }
    }

    private fun read(source: ImageReader) = capture {
        source.acquireLatestImage()?.use { image ->
            if (image.timestamp < next) return@use
            next = image.timestamp + 1_000_000_000L / 6
            val plane = image.planes.first()
            val buffer = plane.buffer
            val pixels = ByteArray(buffer.remaining()).also { buffer.get(it) }
            val display = activity.window.decorView.display.rotation * 90
            frame(token, pixels, plane.rowStride, (orientation - display + 360) % 360)
        }
    }

    override fun onDisconnected(device: CameraDevice) {
        device.close()
        fail()
    }

    override fun onError(device: CameraDevice, error: Int) = onDisconnected(device)

    fun fail() {
        if (!closed) frame(token, byteArrayOf(), 0, 0)
        close()
    }

    fun close() {
        if (closed) return
        closed = true
        camera?.close()
        reader?.close()
    }
}
