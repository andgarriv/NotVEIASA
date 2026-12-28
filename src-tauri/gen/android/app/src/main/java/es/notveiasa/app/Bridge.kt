package es.notveiasa.app

import android.content.Context
import androidx.annotation.Keep
import java.lang.ref.WeakReference

/**
 * Puente con Rust (ver `src-tauri/src/android.rs`). Rust llama a los métodos `@JvmStatic` por su
 * nombre y desde cualquier hilo: si se cambia uno, hay que cambiarlo en los dos lados.
 */
@Keep
object Bridge {
  init {
    System.loadLibrary("itv_watcher_lib")
  }

  private lateinit var app: Context

  /** La ventana abierta, si la hay (para pedir permisos). */
  @Volatile
  var activity = WeakReference<MainActivity>(null)

  @Synchronized
  fun connect(context: Context) {
    if (::app.isInitialized) return
    app = context.applicationContext
    Alerts.createChannels(app)
    register(app.filesDir.path)
  }

  // De Kotlin a Rust

  @JvmStatic private external fun register(dataDir: String)

  /** Si la app no está abierta, pone en marcha un vigilante sin ventana. */
  @JvmStatic external fun ensureWatcher()

  @JvmStatic external fun setVisible(visible: Boolean)

  @JvmStatic external fun requestBooking(stationId: Int)

  // De Rust a Kotlin

  /** Muestra un aviso. Devuelve el motivo si no se puede. */
  @JvmStatic
  fun notify(title: String, body: String, alarm: Boolean, station: Int): String? =
    Alerts.show(app, title, body, alarm, station)

  @JvmStatic
  fun watcherChanged(active: Boolean, checking: Boolean, title: String, problem: String, nextCheck: Long) =
    Watcher.changed(app, active, checking, title, problem, nextCheck)

  @JvmStatic
  fun askPermissions() {
    activity.get()?.let { it.runOnUiThread(it::askPermissions) }
  }

  @JvmStatic
  fun autostart(): Boolean = Watcher.autostart(app)

  @JvmStatic
  fun setAutostart(enabled: Boolean) = Watcher.setAutostart(app, enabled)

  @JvmStatic
  fun encrypt(data: ByteArray): ByteArray = Vault.encrypt(data)

  @JvmStatic
  fun decrypt(data: ByteArray): ByteArray = Vault.decrypt(data)
}
