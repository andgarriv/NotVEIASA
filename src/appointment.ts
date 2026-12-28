// Tarjeta «Tu cita»: localizador guardado y botones para consultar, modificar o anular.

import { api, errorMessage, type Appointment } from './api';
import { openBooking } from './booking-flow';
import { byId, toast } from './dom';
import { formatDate, formatTime } from './format';

const GONE = 'La web ya no tiene esa cita: la he quitado de la app. Si la has cambiado, escribe el localizador nuevo.';

let appointment: Appointment | null = null;

export function setAppointment(next: Appointment | null): void {
  appointment = next;
  byId('appointment-saved').hidden = !next;
  byId('appointment-empty').hidden = !!next;
  if (!next) return;
  byId('appointment-when').textContent = `${formatDate(next.date)}, ${formatTime(next.time)}`;
  byId('appointment-where').textContent = next.station;
  byId('appointment-plate').textContent = next.plate;
  byId('appointment-locator').textContent = next.locator;
}

async function run(buttonId: string, action: () => Promise<void>): Promise<void> {
  const button = byId<HTMLButtonElement>(buttonId);
  button.disabled = true;
  try {
    await action();
  } catch (e) {
    toast(errorMessage(e), 'error');
  } finally {
    button.disabled = false;
  }
}

export function initAppointment(initial: Appointment | null): void {
  setAppointment(initial);
  byId('appointment-form').addEventListener('submit', (event) => {
    event.preventDefault();
    const input = byId<HTMLInputElement>('appointment-input');
    void run('appointment-save', async () => {
      await api.saveAppointment(input.value);
      input.value = '';
      toast('Cita guardada.');
    });
  });
  byId('appointment-refresh').addEventListener('click', () =>
    run('appointment-refresh', async () => {
      toast((await api.refreshAppointment()) ? 'La cita sigue en pie en la web.' : GONE);
    }),
  );
  byId('appointment-modify').addEventListener('click', () => openBooking(null));
  const dialog = byId<HTMLDialogElement>('cancel-dialog');
  byId('appointment-cancel').addEventListener('click', () => {
    if (!appointment) return;
    byId('cancel-text').textContent =
      `${appointment.station}, ${formatDate(appointment.date)}, ${formatTime(appointment.time)}. No se puede deshacer.`;
    dialog.showModal();
  });
  byId('cancel-no').addEventListener('click', () => dialog.close());
  byId('cancel-yes').addEventListener('click', () => {
    dialog.close();
    toast('Anulando tu cita…');
    void run('appointment-cancel', async () => {
      await api.cancelAppointment();
      toast('Cita anulada.');
    });
  });
  byId('appointment-forget').addEventListener('click', () => run('appointment-forget', api.forgetAppointment));
}
