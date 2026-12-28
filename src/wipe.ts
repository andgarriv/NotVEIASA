// «Borrar datos»: deja la app como recién instalada.

import { api, errorMessage } from './api';
import { byId, toast } from './dom';
import { resetTheme } from './theme';

export function initWipe(): void {
  const dialog = byId<HTMLDialogElement>('wipe-dialog');
  const open = byId<HTMLButtonElement>('wipe-open');
  open.addEventListener('click', async () => {
    try {
      const { appointment } = await api.snapshot();
      byId('wipe-appointment').hidden = !appointment;
      byId('wipe-locator').textContent = appointment?.locator ?? '';
      dialog.showModal();
    } catch (e) {
      toast(errorMessage(e), 'error');
    }
  });
  byId('wipe-no').addEventListener('click', () => dialog.close());
  byId('wipe-yes').addEventListener('click', async () => {
    dialog.close();
    open.disabled = true;
    try {
      await api.wipeData();
      await resetTheme();
      window.location.reload();
    } catch (e) {
      toast(errorMessage(e), 'error');
      open.disabled = false;
    }
  });
}
