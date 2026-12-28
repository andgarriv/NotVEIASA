// Diálogo para reservar una cita o cambiar la guardada. El backend habla con la web (booking.rs);
// aquí se enseña cada paso y la persona resuelve la operación y confirma.

import { api, errorMessage, type BookingView, type ConfirmResult } from './api';
import { byId } from './dom';
import { formatDate, formatTime } from './format';

type State = 'loading' | 'ready' | 'none' | 'error' | 'done';

/** Estación en la que se reserva, o `null` si se ha pulsado «Modificar» en la cita guardada. */
let target: number | null = null;
/** Se está cambiando una cita. `null` = aún no se sabe (lo dice el backend). */
let changing: boolean | null = null;
let state: State = 'loading';
/** Enviando la confirmación: no se puede cerrar a medias. */
let confirming = false;
/** Estación avisada mientras se enseñaba una cita recién confirmada: se abre al cerrar esa pantalla. */
let queued: number | null = null;
/** Cambia al abrir o cerrar, para ignorar respuestas de una reserva anterior. */
let session = 0;

const dialog = () => byId<HTMLDialogElement>('flow-dialog');
const title = () => (changing === null ? 'Tu cita' : changing ? 'Cambia tu cita' : 'Confirma tu cita');

function show(next: State, message = ''): void {
  state = next;
  dialog().dataset.state = next;
  byId('flow-title').textContent =
    next === 'done' ? (changing ? 'Cita cambiada' : '¡Cita confirmada!') : next === 'error' ? 'No se ha podido completar' : title();
  byId('flow-message').textContent = message;
  const submit = byId<HTMLButtonElement>('flow-submit');
  submit.hidden = next === 'loading' || next === 'none';
  submit.textContent =
    next === 'done' ? 'Listo' : next === 'error' ? 'Volver a intentar' : changing ? 'Cambiar cita' : 'Confirmar cita';
  const close = byId<HTMLButtonElement>('flow-close');
  close.hidden = next === 'done' || confirming;
  // Con la casilla oculta el foco se perdería; así Intro sigue funcionando.
  if (next === 'done' || next === 'error') submit.focus();
  close.textContent = next === 'error' ? 'Cerrar' : changing ? 'Mantener la actual' : 'Cancelar';
}

function loading(text: string): void {
  byId('flow-progress').textContent = text;
  show('loading');
}

function fill(select: HTMLSelectElement, options: [string, string][], value: string): void {
  select.replaceChildren(...options.map(([v, label]) => new Option(label, v)));
  select.value = value;
}

function showOffer(station: string, date: string, time: string): void {
  byId('flow-when').textContent = `${formatDate(date)}, ${formatTime(time)}`;
  byId('flow-where').textContent = station;
}

function render(view: BookingView, message = ''): void {
  const { current } = view;
  changing = !!current;
  byId('flow-current').textContent = current
    ? `Ahora tienes ${current.station}, ${formatDate(current.date)}, ${formatTime(current.time)}. La mantienes hasta que confirmes el cambio.`
    : '';
  fill(
    byId<HTMLSelectElement>('flow-station'),
    view.stations.map((s) => [String(s.id), s.name]),
    String(view.stationId ?? ''),
  );
  if (!view.offer) {
    show('none', message);
    return;
  }
  const { station, date, time, times, question, fits } = view.offer;
  showOffer(station, date, time);
  byId('flow-unfit').hidden = fits;
  fill(byId<HTMLSelectElement>('flow-time'), times.map((t) => [t, formatTime(t)]), time);
  byId('flow-question').textContent = question;
  const answer = byId<HTMLInputElement>('flow-answer');
  answer.value = '';
  show('ready', message);
  answer.focus();
}

/** Espera al backend enseñando `text`. No hace nada con la respuesta si el diálogo ya es otro. */
async function step<T>(text: string, request: () => Promise<T>, done: (result: T) => void): Promise<void> {
  const current = session;
  loading(text);
  try {
    const result = await request();
    confirming = false;
    if (current === session) done(result);
  } catch (e) {
    confirming = false;
    if (current === session) show('error', errorMessage(e));
  }
}

function prepare(): Promise<void> {
  return step('Preparando tu cita…', () => api.startBooking(target), render);
}

export function openBooking(stationId: number | null): void {
  if (dialog().open && state === 'done') {
    queued = stationId;
    return;
  }
  // En el móvil se puede pulsar el aviso con esa misma reserva ya abierta.
  if (dialog().open && target === stationId) return;
  target = stationId;
  changing = stationId === null ? true : null;
  session += 1;
  if (!dialog().open) dialog().showModal();
  void prepare();
}

function finish(result: ConfirmResult): void {
  if (result.kind === 'retry') {
    render(result.view, result.message);
    return;
  }
  const { station, date, time, locator } = result.appointment;
  showOffer(station, date, time);
  byId('flow-current').textContent = '';
  byId('flow-unfit').hidden = true;
  byId('flow-locator').textContent = locator;
  show('done');
}

function submit(): void {
  if (state === 'done') {
    dialog().close();
  } else if (state === 'error') {
    void prepare();
  } else if (state === 'ready') {
    const answer = byId<HTMLInputElement>('flow-answer');
    if (!answer.value.trim()) {
      byId('flow-message').textContent = 'Escribe el resultado de la operación.';
      answer.focus();
      return;
    }
    confirming = true;
    void step('Confirmando con VEIASA…', () => api.confirmBooking(answer.value), finish);
  }
}

export function initBookingFlow(): void {
  byId('flow-form').addEventListener('submit', (event) => {
    event.preventDefault();
    submit();
  });
  byId('flow-close').addEventListener('click', () => dialog().close());
  dialog().addEventListener('cancel', (event) => {
    if (confirming) event.preventDefault();
  });
  dialog().addEventListener('close', () => {
    session += 1;
    void api
      .closeBooking()
      .catch(() => undefined)
      .then(() => {
        const next = queued;
        queued = null;
        if (next !== null) openBooking(next);
      });
  });
  byId<HTMLSelectElement>('flow-station').addEventListener('change', (event) => {
    const id = Number((event.target as HTMLSelectElement).value);
    void step('Buscando la primera cita libre…', () => api.chooseStation(id), render);
  });
  byId<HTMLSelectElement>('flow-time').addEventListener('change', (event) => {
    const time = (event.target as HTMLSelectElement).value;
    void step('Cambiando la hora…', () => api.chooseTime(time), render);
  });
}
