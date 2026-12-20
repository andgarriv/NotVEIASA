// Arranque de la interfaz: pestañas, carga inicial y eventos del backend.

import { api, events, errorMessage } from './api';
import { initConfigTab, setCatalogProgress } from './config-tab';
import { byId, toast } from './dom';
import { initTheme } from './theme';
import { addAlert, getStatus, initStatusTab, refreshLog, updateStatus, upsertResult } from './status-tab';

type Tab = 'config' | 'status';
let current: Tab = 'config';
let logTimer: number | undefined;

function showTab(tab: Tab): void {
  current = tab;
  document.querySelectorAll<HTMLButtonElement>('.tab').forEach((button) => {
    button.setAttribute('aria-selected', String(button.dataset.tab === tab));
  });
  byId('tab-config').hidden = tab !== 'config';
  byId('tab-status').hidden = tab !== 'status';
  window.clearInterval(logTimer);
  if (tab === 'status') {
    void refreshLog();
    logTimer = window.setInterval(() => {
      if (!document.hidden) void refreshLog();
    }, 4000);
  }
}

async function start(): Promise<void> {
  await initTheme();
  const snapshot = await api.snapshot();
  initStatusTab(snapshot, () => showTab('config'));
  initConfigTab(snapshot, { showStatusTab: () => showTab('status'), getStatus });

  document.querySelectorAll<HTMLButtonElement>('.tab').forEach((button) => {
    button.addEventListener('click', () => showTab(button.dataset.tab === 'status' ? 'status' : 'config'));
  });

  await events.onStatus(updateStatus);
  await events.onStation((result) => {
    upsertResult(result);
    if (current === 'status') void refreshLog();
  });
  await events.onAlert(addAlert);
  await events.onCatalogProgress((p) => setCatalogProgress(p.message));

  // Sin configuración válida se empieza en Configuración; si no, en Estado.
  const needsSetup = !snapshot.config || snapshot.configErrors.length > 0 || !!snapshot.configProblem;
  showTab(needsSetup ? 'config' : 'status');
}

start().catch((e) => toast(`No se pudo iniciar la interfaz: ${errorMessage(e)}`, 'error'));
