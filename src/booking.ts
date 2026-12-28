// Datos de contacto para reservar: se piden una vez y el backend los guarda cifrados.

import { api, errorMessage, isValidationError, type BookingContact } from './api';
import { openBooking } from './booking-flow';
import { byId, showErrors, toast } from './dom';

const INPUTS: Record<keyof BookingContact, string> = {
  name: 'booking-name',
  surname: 'booking-surname',
  postalCode: 'booking-postal-code',
  phone: 'booking-phone',
  email: 'booking-email',
};
const FIELDS = Object.keys(INPUTS) as (keyof BookingContact)[];

/** Datos aceptados (el backend los guarda cifrados). `null` = solo avisar. */
let contact: BookingContact | null = null;
/** Qué hacer con los datos del diálogo (`null` = «Solo avisarme»). */
let onSubmit: (contact: BookingContact | null) => Promise<void> = async () => undefined;

function setContact(next: BookingContact | null): void {
  contact = next;
  byId('booking-mode').textContent = next
    ? `Reserva asistida a nombre de ${next.name} ${next.surname}.`
    : 'Reserva asistida desactivada: solo te avisaré.';
  byId('booking-edit').textContent = next ? 'Cambiar' : 'Activar';
}

function read(): BookingContact {
  const entries = FIELDS.map((field) => [field, byId<HTMLInputElement>(INPUTS[field]).value.trim()]);
  return Object.fromEntries(entries) as BookingContact;
}

function ask(submitLabel: string, canSkip: boolean, run: typeof onSubmit): void {
  onSubmit = run;
  for (const field of FIELDS) byId<HTMLInputElement>(INPUTS[field]).value = contact?.[field] ?? '';
  byId('booking-submit').textContent = submitLabel;
  byId('booking-skip').hidden = !canSkip;
  showErrors([]);
  byId<HTMLDialogElement>('booking-dialog').showModal();
}

async function submit(data: BookingContact | null): Promise<void> {
  const dialog = byId<HTMLDialogElement>('booking-dialog');
  try {
    await onSubmit(data);
    setContact(data);
    dialog.close();
  } catch (e) {
    if (isValidationError(e)) {
      showErrors(e.errors);
    } else {
      dialog.close();
      toast(errorMessage(e), 'error');
    }
  }
}

/** Inicia el vigilante. Solo pregunta los datos si aún no se han dado. */
export function startWatcher(): void {
  if (contact) api.start(contact).catch((e) => toast(errorMessage(e), 'error'));
  else ask('Empezar', true, (data) => api.start(data));
}

/** «Reservar» en una estación: solo pregunta los datos si aún no se han dado. */
export function bookStation(stationId: number): void {
  if (contact) openBooking(stationId);
  else {
    ask('Reservar', false, async (data) => {
      await api.saveContact(data);
      openBooking(stationId);
    });
  }
}

export function initBooking(saved: BookingContact | null): void {
  setContact(saved);
  byId('booking-form').addEventListener('submit', (event) => {
    event.preventDefault();
    void submit(read());
  });
  byId('booking-edit').addEventListener('click', () => ask('Guardar', !!contact, (data) => api.saveContact(data)));
  byId('booking-skip').addEventListener('click', () => void submit(null));
  byId('booking-cancel').addEventListener('click', () => byId<HTMLDialogElement>('booking-dialog').close());
}
