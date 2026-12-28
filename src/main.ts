// Arranque de la interfaz: pestañas, carga inicial y eventos del backend.

import { api, events, errorMessage } from './api';
import { initAppointment, setAppointment } from './appointment';
import { initBooking } from './booking';
import { initBookingFlow, openBooking } from './booking-flow';
import { initConfigTab, setCatalogProgress } from './config-tab';
import { byId, isAndroid, toast } from './dom';
import { initTheme } from './theme';
import { initWipe } from './wipe';
import { addAlert, initStatusTab, updateStatus, upsertResult } from './status-tab';

type Tab = 'config' | 'status';

function showTab(tab: Tab): void {
  document.querySelectorAll<HTMLButtonElement>('.tab').forEach((button) => {
    button.setAttribute('aria-selected', String(button.dataset.tab === tab));
  });
  byId('tab-config').hidden = tab !== 'config';
  byId('tab-status').hidden = tab !== 'status';
  window.scrollTo(0, 0);
}

/** Prepara la reserva del hueco que se acaba de encontrar o, en el móvil, del aviso que se ha pulsado. */
async function openRequestedBooking(): Promise<void> {
  const stationId = await api.takeBookingRequest();
  if (stationId === null) return;
  showTab('status');
  openBooking(stationId);
}

async function start(): Promise<void> {
  document.documentElement.classList.toggle('android', isAndroid);
  await initTheme();
  const snapshot = await api.snapshot();
  initStatusTab(snapshot, () => showTab('config'));
  initConfigTab(snapshot);

  document.querySelectorAll<HTMLButtonElement>('.tab').forEach((button) => {
    button.addEventListener('click', () => showTab(button.dataset.tab === 'status' ? 'status' : 'config'));
  });

  initBooking(snapshot.contact);
  initBookingFlow();
  initWipe();
  await events.onBookingRequested(() => void openRequestedBooking());
  initAppointment(snapshot.appointment);
  await events.onAppointment(setAppointment);
  await events.onStatus(updateStatus);
  await events.onStation(upsertResult);
  await events.onAlert(addAlert);
  await events.onCatalogProgress((p) => setCatalogProgress(p.message));

  // Sin configuración válida se empieza en Configuración; si no, en Estado.
  const needsSetup = !snapshot.config || snapshot.configErrors.length > 0 || !!snapshot.configProblem;
  showTab(needsSetup ? 'config' : 'status');
  await openRequestedBooking();
}

start().catch((e) => toast(`No se pudo iniciar la interfaz: ${errorMessage(e)}`, 'error'));
