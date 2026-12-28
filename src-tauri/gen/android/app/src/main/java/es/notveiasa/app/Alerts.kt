package es.notveiasa.app

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.media.AudioAttributes
import android.media.RingtoneManager
import android.os.Handler
import android.os.Looper
import androidx.core.app.NotificationCompat

/** Notificaciones de la app. Cada tipo tiene su canal, para poder ajustarlo en Android por separado. */
object Alerts {
  const val WATCHING_ID = 1
  const val EXTRA_STATION = "station"
  const val EXTRA_BATTERY = "battery"

  private const val WATCHING = "vigilante"
  private const val ALARMS = "alarma"
  private const val SLOTS = "citas"
  private const val NOTICES = "avisos"
  private const val NOTICE_ID = 2

  /** La alarma se repite hasta que se atiende, pero no más de este tiempo. El aviso se queda. */
  private const val ALARM_MILLIS = 2 * 60_000L

  private fun manager(context: Context) = context.getSystemService(NotificationManager::class.java)

  fun createChannels(context: Context) {
    val channel = { id: String, name: String, importance: Int -> NotificationChannel(id, name, importance) }
    val alarms = channel(ALARMS, "Cita con la reserva preparada (alarma)", NotificationManager.IMPORTANCE_HIGH).apply {
      setSound(
        RingtoneManager.getDefaultUri(RingtoneManager.TYPE_ALARM),
        AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_ALARM).build(),
      )
      enableVibration(true)
    }
    val slots = channel(SLOTS, "Citas disponibles", NotificationManager.IMPORTANCE_HIGH).apply { enableVibration(true) }
    val notices = channel(NOTICES, "Problemas y pruebas", NotificationManager.IMPORTANCE_HIGH)
    val watching = channel(WATCHING, "Búsqueda en marcha", NotificationManager.IMPORTANCE_LOW).apply { setShowBadge(false) }
    manager(context).createNotificationChannels(listOf(alarms, slots, notices, watching))
  }

  /** Muestra un aviso. Devuelve el motivo si no se puede. `station` es -1 si no es de un hueco. */
  fun show(context: Context, title: String, body: String, alarm: Boolean, station: Int): String? {
    val channel = if (alarm) ALARMS else if (station >= 0) SLOTS else NOTICES
    val manager = manager(context)
    if (!manager.areNotificationsEnabled() ||
      manager.getNotificationChannel(channel)?.importance == NotificationManager.IMPORTANCE_NONE
    ) {
      return "las notificaciones de NotVEIASA están desactivadas. Actívalas en los ajustes del móvil"
    }
    val builder = NotificationCompat.Builder(context, channel)
      .setSmallIcon(R.drawable.ic_notification)
      .setContentTitle(title)
      .setContentText(body.replace("\n", " · "))
      .setStyle(NotificationCompat.BigTextStyle().bigText(body))
      .setCategory(if (alarm) NotificationCompat.CATEGORY_ALARM else NotificationCompat.CATEGORY_EVENT)
      .setVisibility(NotificationCompat.VISIBILITY_PUBLIC)
      .setAutoCancel(true)
      .setContentIntent(openApp(context, if (alarm) station else -1))
    val id = if (station >= 0) station else NOTICE_ID
    val notification = builder.build()
    if (alarm) {
      notification.flags = notification.flags or Notification.FLAG_INSISTENT
      Watcher.ringing(ALARM_MILLIS)
      Handler(Looper.getMainLooper()).postDelayed({ quiet(context, id, notification.`when`, builder) }, ALARM_MILLIS)
    }
    manager.notify(channel, id, notification)
    return null
  }

  /**
   * Deja de sonar, pero el aviso sigue ahí (si no se ha quitado ya ni lo ha sustituido otro). Android
   * no corta el sonido al actualizar un aviso, solo al quitarlo: se quita y se vuelve a poner callado.
   */
  private fun quiet(context: Context, id: Int, at: Long, builder: NotificationCompat.Builder) {
    val manager = manager(context)
    if (manager.activeNotifications.any { it.tag == ALARMS && it.id == id && it.notification.`when` == at }) {
      manager.cancel(ALARMS, id)
      manager.notify(ALARMS, id, builder.setSilent(true).build())
    }
  }

  /** Quita las alarmas: la persona ya está usando la app. */
  fun silence(context: Context) {
    val manager = manager(context)
    manager.activeNotifications.filter { it.tag == ALARMS }.forEach { manager.cancel(it.tag, it.id) }
  }

  /** El aviso fijo que Android exige para vigilar en segundo plano sin el permiso de batería. Al tocarlo, se pide. */
  fun watching(context: Context, title: String, problem: String): Notification {
    val text = problem.ifEmpty { "Para quitar este aviso, tócalo y permite que funcione en segundo plano." }
    return NotificationCompat.Builder(context, WATCHING)
      .setSmallIcon(R.drawable.ic_notification)
      .setContentTitle(title)
      .setContentText(text)
      .setStyle(NotificationCompat.BigTextStyle().bigText(text))
      .setOngoing(true)
      .setOnlyAlertOnce(true)
      .setShowWhen(false)
      .setForegroundServiceBehavior(NotificationCompat.FOREGROUND_SERVICE_IMMEDIATE)
      .setContentIntent(openApp(context, -2, battery = true))
      .build()
  }

  fun updateWatching(context: Context, title: String, problem: String) =
    manager(context).notify(WATCHING_ID, watching(context, title, problem))

  private fun openApp(context: Context, station: Int, battery: Boolean = false): PendingIntent {
    val intent = Intent(context, MainActivity::class.java)
      .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
      .putExtra(EXTRA_STATION, station)
      .putExtra(EXTRA_BATTERY, battery)
    val flags = PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
    return PendingIntent.getActivity(context, station, intent, flags)
  }
}
