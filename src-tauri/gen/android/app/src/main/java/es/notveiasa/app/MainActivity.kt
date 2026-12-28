package es.notveiasa.app

import android.Manifest
import android.annotation.SuppressLint
import android.app.AlertDialog
import android.content.ActivityNotFoundException
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.PowerManager
import android.provider.Settings
import android.view.View
import android.webkit.WebSettings
import android.webkit.WebView
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.core.app.NotificationManagerCompat
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import java.lang.ref.WeakReference

class MainActivity : TauriActivity() {
  private val notifications = registerForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
    if (granted) askBattery() else explainNotifications()
  }

  override fun onCreate(savedInstanceState: Bundle?) {
    enableEdgeToEdge()
    Bridge.connect(this)
    Bridge.activity = WeakReference(this)
    super.onCreate(savedInstanceState)
    // La página no pasa por debajo de las barras del sistema ni del teclado.
    ViewCompat.setOnApplyWindowInsetsListener(findViewById<View>(android.R.id.content)) { view, insets ->
      val types = WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout() or WindowInsetsCompat.Type.ime()
      val space = insets.getInsets(types)
      view.setPadding(space.left, space.top, space.right, space.bottom)
      WindowInsetsCompat.CONSUMED
    }
    // Desde «Recientes» llega el mismo intent que la primera vez: ese aviso ya se atendió.
    val fromHistory = intent.flags and Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY != 0
    if (savedInstanceState == null && !fromHistory) openFromNotice(intent)
    checkWebView()
  }

  /**
   * La interfaz se dibuja con el WebView del móvil, que se actualiza como una app más. Con uno muy
   * antiguo saldría en blanco: se explica qué hay que actualizar.
   */
  private fun checkWebView() {
    // La versión del paquete no sirve: algunos fabricantes numeran a su manera.
    val chrome = Regex("Chrome/(\\d+)").find(WebSettings.getDefaultUserAgent(this)) ?: return
    if (chrome.groupValues[1].toInt() >= MIN_CHROME) return
    val webView = WebView.getCurrentWebViewPackage() ?: return
    val name = webView.applicationInfo?.loadLabel(packageManager) ?: webView.packageName
    AlertDialog.Builder(this)
      .setTitle("Falta una actualización")
      .setMessage("NotVEIASA necesita una versión más reciente de «$name», un componente de Android. Actualízalo y vuelve a abrir la app.")
      .setPositiveButton("Actualizar") { _, _ ->
        try {
          startActivity(Intent(Intent.ACTION_VIEW, Uri.parse("https://play.google.com/store/apps/details?id=${webView.packageName}")))
        } catch (e: ActivityNotFoundException) {
          Logger.warn("No hay con qué abrir la tienda")
        }
        finish()
      }
      .setNegativeButton("Cerrar") { _, _ -> finish() }
      .setCancelable(false)
      .show()
  }

  override fun onNewIntent(intent: Intent) {
    super.onNewIntent(intent)
    openFromNotice(intent)
  }

  /** Aviso de un hueco: la interfaz prepara la reserva. Aviso fijo: se pide el permiso que lo quita. */
  private fun openFromNotice(intent: Intent) {
    val station = intent.getIntExtra(Alerts.EXTRA_STATION, -1)
    if (station >= 0) Bridge.requestBooking(station)
    if (intent.getBooleanExtra(Alerts.EXTRA_BATTERY, false)) askBattery(again = true)
  }

  override fun onResume() {
    super.onResume()
    Watcher.refresh(this)
  }

  override fun onStart() {
    super.onStart()
    Bridge.setVisible(true)
  }

  override fun onStop() {
    Bridge.setVisible(false)
    super.onStop()
  }

  override fun onUserInteraction() {
    super.onUserInteraction()
    Alerts.silence(this)
  }

  /** Primero los avisos y, al responder, el permiso para seguir funcionando con el móvil en reposo. */
  fun askPermissions() {
    when {
      NotificationManagerCompat.from(this).areNotificationsEnabled() -> askBattery()
      Build.VERSION.SDK_INT >= 33 -> notifications.launch(Manifest.permission.POST_NOTIFICATIONS)
      else -> explainNotifications()
    }
  }

  /** Sin avisos la app no sirve de nada, y Android deja de preguntar si se le ha dicho que no dos veces. */
  private fun explainNotifications() {
    AlertDialog.Builder(this)
      .setTitle("Así no puedo avisarte")
      .setMessage("Tienes desactivadas las notificaciones de NotVEIASA. Seguirá buscando, pero no te enterarás cuando aparezca una cita.")
      .setPositiveButton("Activarlas") { _, _ ->
        startActivity(Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS).putExtra(Settings.EXTRA_APP_PACKAGE, packageName))
      }
      .setNegativeButton("Ahora no") { _, _ -> askBattery() }
      .show()
  }

  /**
   * Se pregunta una sola vez, salvo que se pida con `again`. Sin él la app funciona, pero con un aviso
   * fijo y Android puede retrasar las consultas.
   */
  @SuppressLint("BatteryLife")
  private fun askBattery(again: Boolean = false) {
    val settings = getPreferences(MODE_PRIVATE)
    if (!again && settings.getBoolean(BATTERY_ASKED, false)) return
    if (getSystemService(PowerManager::class.java).isIgnoringBatteryOptimizations(packageName)) return
    settings.edit().putBoolean(BATTERY_ASKED, true).apply()
    try {
      startActivity(Intent(Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS, Uri.parse("package:$packageName")))
    } catch (e: ActivityNotFoundException) {
      Logger.warn("Este móvil no permite pedir el permiso de batería")
    }
  }

  private companion object {
    /** Primera versión de Chrome con todo lo que usa `src/styles.css` (`:has`). */
    const val MIN_CHROME = 105
    const val BATTERY_ASKED = "battery_asked"
  }
}
