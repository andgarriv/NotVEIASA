// Formato de fechas y horas en español.

const weekday = new Intl.DateTimeFormat('es-ES', { weekday: 'short' });

/** "2027-01-19" → Date local (sin desfase de zona horaria). */
export function parseDate(iso: string): Date {
  const [y, m, d] = iso.split('-').map(Number);
  return new Date(y, (m ?? 1) - 1, d ?? 1);
}

/** "2027-01-19" → "mar 19/01/2027". */
export function formatDate(iso: string | null): string {
  if (!iso) return '—';
  const date = parseDate(iso);
  const day = weekday.format(date).replace('.', '');
  return `${day} ${pad(date.getDate())}/${pad(date.getMonth() + 1)}/${date.getFullYear()}`;
}

/** "07:59:00" → "07:59". */
export function formatTime(time: string | null): string {
  return time ? time.slice(0, 5) : '';
}

/** Fecha-hora RFC 3339 → "18/12 10:43". */
export function formatDateTime(iso: string | null): string {
  if (!iso) return '—';
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return '—';
  return `${pad(d.getDate())}/${pad(d.getMonth() + 1)} ${pad(d.getHours())}:${pad(d.getMinutes())}`;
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
