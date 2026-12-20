// Pestaña "Estado": estado del vigilante, resultados por estación, avisos enviados y registro.

import {
  api,
  errorMessage,
  type AlertRecord,
  type Snapshot,
  type StationResult,
  type WatcherState,
  type WatcherStatus,
} from './api';
import { byId, h, toast } from './dom';
import { formatCountdown, formatDate, formatDateTime, formatTime } from './format';

const STATE_LABELS: Record<WatcherState, string> = {
  active: 'Activo',
  paused: 'En pausa',
  error: 'Error',
  unconfigured: 'Sin configurar',
};

let status: WatcherStatus;
const results = new Map<number, StationResult>();
let alerts: AlertRecord[] = [];
let showConfigTab: () => void;

function stateClass(state: WatcherState): string {
  return state === 'active' ? 'active' : state === 'error' ? 'error' : '';
}

export function updateStatus(next: WatcherStatus): void {
  status = next;
  const pill = byId('state-pill');
  pill.textContent = status.checking ? 'Comprobando…' : STATE_LABELS[status.state];
  pill.className = `state-pill ${status.checking ? 'active' : stateClass(status.state)}`;
  byId('tab-state-dot').className = `state-dot ${stateClass(status.state)}`;
  byId('status-message').textContent = status.message ?? '';
  byId('last-check').textContent = formatDateTime(status.lastCheckAt);

  const toggle = byId<HTMLButtonElement>('toggle-watcher');
  const running = status.state === 'active' || status.state === 'error';
  toggle.textContent = running ? 'Pausar' : status.state === 'paused' ? 'Iniciar' : 'Configurar';
  toggle.classList.toggle('primary', !running);
  byId<HTMLButtonElement>('check-now').disabled = status.checking || status.state === 'unconfigured';
  updateCountdown();
}

export function getStatus(): WatcherStatus {
  return status;
}

function updateCountdown(): void {
  const target = byId('next-check');
  if (status.checking) {
    target.textContent = 'comprobando ahora…';
  } else if (status.nextCheckAt) {
    const at = new Date(status.nextCheckAt);
    const time = `${String(at.getHours()).padStart(2, '0')}:${String(at.getMinutes()).padStart(2, '0')}`;
    const remaining = at.getTime() - Date.now();
    target.textContent = remaining > 0 ? `en ${formatCountdown(remaining)} (${time})` : 'en unos segundos';
  } else {
    target.textContent = '—';
  }
}

function resultCell(result: StationResult): HTMLElement {
  const cell = h('td');
  if (result.outcome === 'error') {
    cell.append(h('span', { className: 'badge error', text: 'Error' }));
  } else if (result.outcome === 'noAvailability') {
    cell.append(h('span', { className: 'badge', text: 'Sin huecos' }));
  } else if (result.meetsDeadline) {
    cell.append(h('span', { className: 'badge ok', text: 'Hueco dentro del límite' }));
  } else {
    cell.append(h('span', { className: 'badge', text: 'Después del límite' }));
  }
  if (result.message) cell.append(h('div', { className: 'hint', text: result.message }));
  return cell;
}

function renderResults(): void {
  const body = byId('results-body');
  const rows = [...results.values()].sort((a, b) => a.stationName.localeCompare(b.stationName, 'es'));
  if (rows.length === 0) {
    body.replaceChildren(
      h('tr', {}, [h('td', { className: 'empty', text: 'Todavía no hay resultados.', attrs: { colspan: '4' } })]),
    );
    return;
  }
  body.replaceChildren(
    ...rows.map((r) => {
      const date = r.firstDate ? `${formatDate(r.firstDate)}${r.firstTime ? ` · ${formatTime(r.firstTime)}` : ''}` : '—';
      return h('tr', { className: r.meetsDeadline ? 'highlight' : '' }, [
        h('td', { text: r.stationName }),
        h('td', { text: date }),
        h('td', { text: formatDateTime(r.checkedAt) }),
        resultCell(r),
      ]);
    }),
  );
}

function renderAlerts(): void {
  const list = byId('alerts-list');
  if (alerts.length === 0) {
    list.replaceChildren(h('li', { className: 'empty', text: 'Aún no se ha enviado ningún aviso.' }));
    return;
  }
  list.replaceChildren(
    ...alerts.map((a) =>
      h('li', {}, [
        h('strong', { text: `${formatDate(a.slotDate)} · ${formatTime(a.slotTime)}` }),
        ` — ${a.stationName}`,
        h('div', { className: 'hint', text: `Avisado el ${formatDateTime(a.sentAt)}` }),
      ]),
    ),
  );
}

export function upsertResult(result: StationResult): void {
  results.set(result.stationId, result);
  renderResults();
}

export function addAlert(alert: AlertRecord): void {
  alerts = [alert, ...alerts].slice(0, 20);
  renderAlerts();
}

export async function refreshLog(): Promise<void> {
  try {
    const lines = await api.logTail(80);
    const pre = byId('log-tail');
    const atBottom = pre.scrollTop + pre.clientHeight >= pre.scrollHeight - 8;
    pre.textContent = lines.length ? lines.join('\n') : 'Sin entradas todavía.';
    if (atBottom) pre.scrollTop = pre.scrollHeight;
  } catch {
    // El registro es informativo: si falla no se molesta al usuario.
  }
}

async function toggleWatcher(): Promise<void> {
  try {
    if (status.state === 'active' || status.state === 'error') await api.pause();
    else if (status.state === 'paused') await api.start();
    else showConfigTab();
  } catch (e) {
    toast(errorMessage(e), 'error');
  }
}

async function checkNow(): Promise<void> {
  try {
    await api.checkNow(null);
  } catch (e) {
    toast(errorMessage(e), 'error');
  }
}

export function initStatusTab(snapshot: Snapshot, goToConfig: () => void): void {
  showConfigTab = goToConfig;
  for (const result of snapshot.stations) results.set(result.stationId, result);
  alerts = snapshot.alerts;
  updateStatus(snapshot.status);
  renderResults();
  renderAlerts();
  byId('toggle-watcher').addEventListener('click', toggleWatcher);
  byId('check-now').addEventListener('click', checkNow);
  byId('open-logs').addEventListener('click', async () => {
    try {
      await api.openLogs();
    } catch (e) {
      toast(errorMessage(e), 'error');
    }
  });
  window.setInterval(updateCountdown, 1000);
}
