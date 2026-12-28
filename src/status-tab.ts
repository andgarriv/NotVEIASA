// Pestaña "Estado": estado del vigilante, resultados por estación y avisos enviados.

import {
  api,
  errorMessage,
  type AlertRecord,
  type Snapshot,
  type StationResult,
  type WatcherState,
  type WatcherStatus,
} from './api';
import { bookStation, startWatcher } from './booking';
import { byId, h, toast } from './dom';
import { formatCountdown, formatDate, formatDateTime, formatTime } from './format';

const TITLES: Record<WatcherState, string> = {
  active: 'Buscando cita',
  paused: 'En pausa',
  error: 'Hay un problema',
  unconfigured: 'Falta configurar la app',
};

let status: WatcherStatus;
const results = new Map<number, StationResult>();
let alerts: AlertRecord[] = [];
let showConfigTab: () => void;

/** En marcha, aunque la última consulta fallara. */
export function isRunning(): boolean {
  return status.state === 'active' || status.state === 'error';
}

function setText(id: string, text: string): void {
  const element = byId(id);
  // Sin cambios no se toca, para que los lectores de pantalla no lo repitan.
  if (element.textContent !== text) element.textContent = text;
}

export function updateStatus(next: WatcherStatus): void {
  status = next;
  const { state, checking } = status;
  setText('state-title', checking ? 'Comprobando…' : TITLES[state]);
  byId('hero').className = `hero ${checking ? 'active checking' : state}`;
  setText('status-message', status.message ?? '');

  const toggle = byId<HTMLButtonElement>('toggle-watcher');
  toggle.textContent = isRunning() ? 'Pausar' : state === 'paused' ? 'Iniciar' : 'Configurar';
  toggle.classList.toggle('primary', !isRunning());
  const check = byId<HTMLButtonElement>('check-now');
  check.disabled = checking;
  check.hidden = state === 'unconfigured';
  updateCountdown();
}

function updateCountdown(): void {
  let text = '';
  if (!status.checking && status.nextCheckAt) {
    const remaining = new Date(status.nextCheckAt).getTime() - Date.now();
    text = remaining > 0 ? `Próxima consulta en ${formatCountdown(remaining)}` : 'Próxima consulta en unos segundos';
  }
  setText('next-check', text);
}

function resultRow(result: StationResult): HTMLElement {
  const fits = result.meetsDeadline;
  const failed = result.outcome === 'error';
  const when = failed
    ? 'No se pudo consultar'
    : result.firstDate
      ? [formatDate(result.firstDate), formatTime(result.firstTime)].filter(Boolean).join(', ')
      : 'Sin citas';
  const detail = [result.message, `Consultada: ${formatDateTime(result.checkedAt)}`].filter(Boolean).join(' ');
  const row = h('li', { className: fits ? 'fits' : failed ? 'failed' : '' }, [
    h('div', {}, [h('div', { text: result.stationName }), h('div', { className: 'hint', text: detail })]),
    h('div', { className: 'when', text: when }),
  ]);
  if (fits) {
    const button = h('button', { className: 'button primary', text: 'Reservar' });
    button.onclick = () => bookStation(result.stationId);
    row.append(button);
  }
  return row;
}

/** Primero lo que encaja y, dentro de cada grupo, la fecha más próxima. */
function compare(a: StationResult, b: StationResult): number {
  const key = (r: StationResult) => `${r.meetsDeadline ? 0 : 1}${r.firstDate ?? '9'}${r.firstTime ?? ''}`;
  return key(a).localeCompare(key(b)) || a.stationName.localeCompare(b.stationName, 'es');
}

function renderResults(): void {
  const rows = [...results.values()].sort(compare).map(resultRow);
  const empty = h('li', { className: 'empty', text: 'Tras la primera consulta verás aquí la primera cita libre de cada estación.' });
  byId('results').replaceChildren(...(rows.length ? rows : [empty]));
}

function renderAlerts(): void {
  const rows = alerts.map((a) =>
    h('li', {}, [
      h('div', { text: `${a.stationName}: ${formatDate(a.slotDate)}, ${formatTime(a.slotTime)}` }),
      h('div', { className: 'hint', text: `Avisado: ${formatDateTime(a.sentAt)}` }),
    ]),
  );
  const empty = h('li', { className: 'empty', text: 'Aún no se ha enviado ningún aviso.' });
  byId('alerts-list').replaceChildren(...(rows.length ? rows : [empty]));
}

export function upsertResult(result: StationResult): void {
  results.set(result.stationId, result);
  renderResults();
}

/** Quita los resultados de estaciones que ya no se vigilan. */
export function retainStations(ids: number[]): void {
  for (const id of [...results.keys()]) if (!ids.includes(id)) results.delete(id);
  renderResults();
}

export function addAlert(alert: AlertRecord): void {
  alerts = [alert, ...alerts].slice(0, 20);
  renderAlerts();
}

async function toggleWatcher(): Promise<void> {
  if (isRunning()) await api.pause();
  else if (status.state === 'paused') startWatcher();
  else showConfigTab();
}

export function initStatusTab(snapshot: Snapshot, goToConfig: () => void): void {
  showConfigTab = goToConfig;
  for (const result of snapshot.stations) results.set(result.stationId, result);
  alerts = snapshot.alerts;
  updateStatus(snapshot.status);
  renderResults();
  renderAlerts();
  const onClick = (id: string, run: () => Promise<void>) =>
    byId(id).addEventListener('click', () => run().catch((e) => toast(errorMessage(e), 'error')));
  onClick('toggle-watcher', toggleWatcher);
  onClick('check-now', api.checkNow);
  window.setInterval(updateCountdown, 1000);
}
