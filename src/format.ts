// Formato de fechas y horas en español.

const dayFormat = new Intl.DateTimeFormat('es-ES', { weekday: 'long', day: 'numeric', month: 'long' });

/** "2027-01-19" → Date local (sin desfase de zona horaria). */
export function parseDate(iso: string): Date {
  const [y, m, d] = iso.split('-').map(Number);
  return new Date(y, (m ?? 1) - 1, d ?? 1);
}

/** "2027-01-19" → "martes, 19 de enero" (con el año si no es el actual). */
export function formatDate(iso: string | null): string {
  if (!iso) return '—';
  const date = parseDate(iso);
  const day = dayFormat.format(date);
  return date.getFullYear() === new Date().getFullYear() ? day : `${day} de ${date.getFullYear()}`;
}

/** "07:59:00" → "07:59". */
export function formatTime(time: string | null): string {
  return time ? time.slice(0, 5) : '';
}

/** Fecha-hora RFC 3339 → "hoy a las 10:43" o "18/12 a las 10:43". */
export function formatDateTime(iso: string | null): string {
  if (!iso) return '—';
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return '—';
  const day = isoDate(d) === isoDate(new Date()) ? 'hoy' : `${pad(d.getDate())}/${pad(d.getMonth() + 1)}`;
  return `${day} a las ${pad(d.getHours())}:${pad(d.getMinutes())}`;
}

/** Cuenta atrás legible: "12 min 05 s", "1 h 03 min". */
export function formatCountdown(ms: number): string {
  if (ms <= 0) return 'ahora';
  const total = Math.round(ms / 1000);
  const h = Math.floor(total / 3600);
  const m = Math.floor((total % 3600) / 60);
  const s = total % 60;
  if (h > 0) return `${h} h ${pad(m)} min`;
  if (m > 0) return `${m} min ${pad(s)} s`;
  return `${s} s`;
}

/** Fecha de hoy + `days` en formato AAAA-MM-DD (para <input type="date">). */
export function isoDate(date: Date): string {
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}`;
}

export function pad(n: number): string {
  return String(n).padStart(2, '0');
}

/** Para buscar sin tildes ni mayúsculas. */
export function normalizeText(text: string): string {
  return text.normalize('NFD').replace(/[\u0300-\u036f]/g, '').toLowerCase();
}
