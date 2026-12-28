package es.notveiasa.app

import android.app.AlarmManager
import android.app.PendingIntent
import android.app.Service
import android.app.job.JobInfo
import android.app.job.JobParameters
import android.app.job.JobScheduler
import android.app.job.JobService
import android.content.BroadcastReceiver
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.os.PowerManager
import android.os.SystemClock
import android.util.Log
import androidx.core.app.ServiceCompat
import androidx.core.content.edit

/**
 * Mantiene la vigilancia con la app cerrada y la pantalla apagada. El vigilante está en Rust; aquí
 * solo se despierta el móvil a la hora de cada consulta (con una alarma del sistema, en vez de impedir
 * que se duerma: gasta menos batería) y se consigue que Android no pare la app a medias:
 *
 * - Con la batería sin restricciones basta una tarea corta por consulta ([CheckService]). Entre una y
 *   otra, Android puede cerrar la app: la alarma la vuelve a arrancar.
 * - Sin ese permiso hace falta un servicio permanente ([WatcherService]), y Android obliga a que tenga
 *   un aviso fijo.
 */
object Watcher {
  const val ACTION_WAKE = "es.notveiasa.app.WAKE"

  private const val TAG = "NotVEIASA"
  private const val ACTIVE = "active"
  private const val AUTOSTART = "autostart"
  private const val CHECK_JOB = 1

  /** El vigilante mira el reloj cada 20 s: con esto le da tiempo a ver que ya toca. */
  private const val WAKE_MILLIS = 60_000L

  /** Límite de una consulta, por si algo se queda colgado. */
  private const val CHECK_MILLIS = 10 * 60_000L

  /** Si Android corta una consulta a medias, se repite pasado este tiempo. */
  private const val RETRY_MILLIS = 15 * 60_000L

  private val main = Handler(Looper.getMainLooper())
  private var lock: PowerManager.WakeLock? = null

  // Todo lo que sigue solo se usa en el hilo principal.
  var service: WatcherService? = null
  var check: CheckService? = null
  var title = "Buscando cita para la ITV"
    private set
  var problem = ""
    private set

  /** Hay una consulta en marcha o a punto de empezar. Con el proceso recién arrancado, siempre. */
  private var busy = true

  /** Hora del próximo despertar, o 0. */
  private var wakeAt = 0L

  /** Hasta cuándo suena la alarma (reloj desde el arranque): la app tiene que seguir viva para callarla. */
  private var ringingUntil = 0L

  private val endCheck = Runnable { if (!isBusy()) check?.finish() }

  private fun settings(context: Context) = context.getSharedPreferences("vigilante", Context.MODE_PRIVATE)

  fun isActive(context: Context) = settings(context).getBoolean(ACTIVE, false)

  fun autostart(context: Context) = settings(context).getBoolean(AUTOSTART, true)

  fun setAutostart(context: Context, enabled: Boolean) = settings(context).edit { putBoolean(AUTOSTART, enabled) }

  fun isBusy() = busy || SystemClock.elapsedRealtime() < ringingUntil

  /** El permiso de batería sin restricciones. Con él no hace falta el aviso fijo. */
  private fun isUnrestricted(context: Context) =
    context.getSystemService(PowerManager::class.java).isIgnoringBatteryOptimizations(context.packageName)

  /** Rust avisa de cada cambio. `nextCheck`: milisegundos de la próxima consulta, o 0. */
  fun changed(context: Context, active: Boolean, checking: Boolean, title: String, problem: String, nextCheck: Long) {
    main.post {
      settings(context).edit { putBoolean(ACTIVE, active) }
      val now = System.currentTimeMillis()
      busy = active && (checking || nextCheck > 0 && nextCheck - now < WAKE_MILLIS)
      if (checking) stayAwake(context, CHECK_MILLIS) else if (!busy) lock?.let { if (it.isHeld) it.release() }
      scheduleWake(context, if (!active) 0 else if (checking) now + RETRY_MILLIS else nextCheck)
      val sameNotice = title == this.title && problem == this.problem
      this.title = title
      this.problem = problem
      if (active) keepAlive(context) else service?.finish()
      // Si no cambia nada no se toca, para que no reaparezca un aviso que se ha quitado con el dedo.
      if (!sameNotice && service != null) Alerts.updateWatching(context, title, problem)
      main.removeCallbacks(endCheck)
      if (!busy) main.postDelayed(endCheck, maxOf(0, ringingUntil - SystemClock.elapsedRealtime()))
    }
  }

  private fun keepAlive(context: Context) {
    if (isUnrestricted(context)) {
      service?.finish()
      if (isBusy()) startCheck(context)
    } else if (service == null) {
      try {
        context.startForegroundService(Intent(context, WatcherService::class.java))
      } catch (e: IllegalStateException) {
        // Android no siempre deja arrancar un servicio desde segundo plano. La tarea sí, aunque quizá más tarde.
        Log.w(TAG, "No se pudo arrancar el servicio", e)
        if (isBusy()) startCheck(context)
      }
    }
  }

  private fun startCheck(context: Context) {
    if (check != null) return
    val job = JobInfo.Builder(CHECK_JOB, ComponentName(context, CheckService::class.java)).setMinimumLatency(0).build()
    if (context.getSystemService(JobScheduler::class.java).schedule(job) != JobScheduler.RESULT_SUCCESS) {
      Log.w(TAG, "Android no ha aceptado la tarea")
    }
  }

  /** Hay que consultar, con la app abierta o cerrada. */
  fun start(context: Context) {
    busy = true
    stayAwake(context, WAKE_MILLIS)
    scheduleWake(context, System.currentTimeMillis() + RETRY_MILLIS)
    keepAlive(context)
  }

  /** Al volver a la app: con el permiso de batería recién dado, sobra el aviso fijo y la alarma puede ser exacta. */
  fun refresh(context: Context) {
    if (service == null || !isUnrestricted(context)) return
    keepAlive(context)
    scheduleWake(context, wakeAt)
  }

  /** Empieza a sonar una alarma, que habrá que callar pasados `millis`. */
  fun ringing(millis: Long) {
    main.post { ringingUntil = SystemClock.elapsedRealtime() + millis + 2_000 }
  }

  private fun stayAwake(context: Context, millis: Long) {
    val held = lock ?: context.getSystemService(PowerManager::class.java)
      .newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "NotVEIASA:consulta")
      .apply { setReferenceCounted(false) }
      .also { lock = it }
    held.acquire(millis)
  }

  private fun scheduleWake(context: Context, at: Long) {
    wakeAt = at
    val alarms = context.getSystemService(AlarmManager::class.java)
    val intent = Intent(context, SystemReceiver::class.java).setAction(ACTION_WAKE)
    val flags = PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
    val pending = PendingIntent.getBroadcast(context, 0, intent, flags)
    if (at <= 0) {
      alarms.cancel(pending)
    } else if (Build.VERSION.SDK_INT < Build.VERSION_CODES.S || alarms.canScheduleExactAlarms()) {
      // Desde Android 12, exacta solo si la app puede gastar batería sin límites (se pide al empezar).
      alarms.setExactAndAllowWhileIdle(AlarmManager.RTC_WAKEUP, at, pending)
    } else {
      alarms.setAndAllowWhileIdle(AlarmManager.RTC_WAKEUP, at, pending)
    }
  }
}

/** Tarea que dura lo que una consulta. Mientras, Android no cierra ni congela la app. No tiene ningún aviso. */
class CheckService : JobService() {
  private var params: JobParameters? = null

  override fun onStartJob(params: JobParameters): Boolean {
    Bridge.connect(this)
    // Puede empezar cuando la consulta ya ha terminado.
    if (!Watcher.isActive(this) || !Watcher.isBusy()) return false
    this.params = params
    Watcher.check = this
    Bridge.ensureWatcher()
    return true
  }

  fun finish() {
    Watcher.check = null
    params?.let { jobFinished(it, false) }
  }

  /** Android la corta antes de tiempo. Devuelve si hay que repetirla. */
  override fun onStopJob(params: JobParameters): Boolean {
    if (Watcher.check === this) Watcher.check = null
    return Watcher.isActive(this)
  }
}

/** Servicio en primer plano: con él en marcha, Android no cierra el proceso ni le corta la red. */
class WatcherService : Service() {
  override fun onBind(intent: Intent?): IBinder? = null

  override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
    Bridge.connect(this)
    val type = if (Build.VERSION.SDK_INT >= 34) ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE else 0
    try {
      ServiceCompat.startForeground(this, Alerts.WATCHING_ID, Alerts.watching(this, Watcher.title, Watcher.problem), type)
    } catch (e: IllegalStateException) {
      stopSelf()
      return START_NOT_STICKY
    }
    if (!Watcher.isActive(this)) {
      finish()
      return START_NOT_STICKY
    }
    Watcher.service = this
    Bridge.ensureWatcher()
    // Si Android cierra el proceso por falta de memoria, vuelve a arrancar el servicio.
    return START_STICKY
  }

  fun finish() {
    Watcher.service = null
    ServiceCompat.stopForeground(this, ServiceCompat.STOP_FOREGROUND_REMOVE)
    stopSelf()
  }

  override fun onDestroy() {
    if (Watcher.service === this) Watcher.service = null
    super.onDestroy()
  }
}

/** Hora de consultar, móvil recién encendido o app actualizada. */
class SystemReceiver : BroadcastReceiver() {
  override fun onReceive(context: Context, intent: Intent) {
    if (!Watcher.isActive(context)) return
    when (intent.action) {
      Watcher.ACTION_WAKE, Intent.ACTION_MY_PACKAGE_REPLACED -> Watcher.start(context)
      Intent.ACTION_BOOT_COMPLETED -> if (Watcher.autostart(context)) Watcher.start(context)
    }
  }
}
