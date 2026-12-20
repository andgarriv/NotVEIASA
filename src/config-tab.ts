// Pestaña "Configuración": formulario, estaciones y botones Guardar / Probar.
// La validación definitiva la hace el backend; aquí solo se comprueba lo imprescindible para
// poder enviar los datos (p. ej. que haya una fecha) y se muestran los errores junto a cada campo.

import {
  api,
  errorMessage,
  isValidationError,
  type Config,
  type FieldError,
  type InspectionChoice,
  type SelectOption,
  type SiteCatalog,
  type Snapshot,
  type StationRef,
  type VehicleIdKind,
  type WatcherStatus,
} from './api';
import { byId, h, toast } from './dom';
import { formatDateTime, isoDate, normalizeText } from './format';

const NON_PERIODIC = 'noperiodica';
const DEFAULT_VEHICLE_TYPES: SelectOption[] = [{ value: 'periodica', label: 'Periódica' }];
const DEFAULT_TRAILER_TYPES: SelectOption[] = [
  { value: 'periodica', label: 'Periódica' },
  { value: NON_PERIODIC, label: 'No Periódica' },
];

interface Deps {
  showStatusTab: () => void;
  getStatus: () => WatcherStatus;
}

let deps: Deps;
let catalog: SiteCatalog | null = null;
const selected = new Map<number, StationRef>();

// ---------------------------------------------------------------- errores por campo

export function showErrors(errors: FieldError[]): void {
  document.querySelectorAll('.field-error').forEach((p) => (p.textContent = ''));
  document.querySelectorAll('.invalid').forEach((el) => el.classList.remove('invalid'));
  for (const error of errors) {
    const target = document.querySelector(`[data-error-for="${error.field}"]`);
    if (target) target.textContent = [target.textContent, error.message].filter(Boolean).join(' ');
    document.querySelectorAll(`[data-field="${error.field}"]`).forEach((el) => el.classList.add('invalid'));
  }
  const first = errors.length ? document.querySelector('.field-error:not(:empty)') : null;
  first?.closest('.card')?.scrollIntoView({ behavior: 'smooth', block: 'start' });
}

// ---------------------------------------------------------------- desplegables

function fillSelect(select: HTMLSelectElement, options: SelectOption[], value: string | null, placeholder?: string): void {
  const items = placeholder ? [{ value: '', label: placeholder }, ...options] : options;
  select.replaceChildren(...items.map((o) => h('option', { text: o.label, attrs: { value: o.value } })));
  if (value !== null && items.some((o) => o.value === value)) select.value = value;
}

/** Añade la opción guardada si la lista (aún) no la contiene. */
function withSaved(options: SelectOption[], value: string | null, label: string | null): SelectOption[] {
  if (!value || options.some((o) => o.value === value)) return options;
  return [...options, { value, label: label ?? value }];
}

function choiceFrom(kindSelect: HTMLSelectElement, subtypeSelect: HTMLSelectElement): InspectionChoice {
  const kind = kindSelect.selectedOptions[0];
  const subtype = subtypeSelect.selectedOptions[0];
  const needsSubtype = kindSelect.value === NON_PERIODIC;
  return {
    kind: kindSelect.value,
    kindLabel: kind?.textContent ?? '',
    subtype: needsSubtype && subtypeSelect.value ? subtypeSelect.value : null,
    subtypeLabel: needsSubtype && subtypeSelect.value ? (subtype?.textContent ?? null) : null,
  };
}

function renderInspection(vehicle: InspectionChoice | null, trailer: InspectionChoice | null): void {
  const options = catalog?.inspection;
  const vehicleTypes = options?.vehicleTypes.length ? options.vehicleTypes : DEFAULT_VEHICLE_TYPES;
  const trailerTypes = options?.trailerTypes.length ? options.trailerTypes : DEFAULT_TRAILER_TYPES;

  fillSelect(
    byId<HTMLSelectElement>('inspection-kind'),
    withSaved(vehicleTypes, vehicle?.kind ?? null, vehicle?.kindLabel ?? null),
    vehicle?.kind ?? vehicleTypes[0]?.value ?? null,
  );
  fillSelect(
    byId<HTMLSelectElement>('inspection-subtype'),
    withSaved(options?.vehicleNonPeriodic ?? [], vehicle?.subtype ?? null, vehicle?.subtypeLabel ?? null),
    vehicle?.subtype ?? null,
    'Elige una opción',
  );
  fillSelect(
    byId<HTMLSelectElement>('trailer-kind'),
    withSaved(trailerTypes, trailer?.kind ?? null, trailer?.kindLabel ?? null),
    trailer?.kind ?? trailerTypes[0]?.value ?? null,
  );
  fillSelect(
    byId<HTMLSelectElement>('trailer-subtype'),
    withSaved(options?.trailerNonPeriodic ?? [], trailer?.subtype ?? null, trailer?.subtypeLabel ?? null),
    trailer?.subtype ?? null,
    'Elige una opción',
  );
  byId('inspection-hint').textContent = options
    ? ''
    : 'Pulsa «Cargar estaciones» para ver todos los tipos de inspección que ofrece la web.';
  updateVisibility();
}

function updateVisibility(): void {
  const idKind = currentIdKind();
  byId('vin-field').hidden = idKind !== 'vin';
  byId('registration-field').hidden = idKind !== 'registrationDate';
  byId('inspection-subtype-field').hidden = byId<HTMLSelectElement>('inspection-kind').value !== NON_PERIODIC;
  const trailerOn = byId<HTMLInputElement>('trailer-enabled').checked;
  byId('trailer-fields').hidden = !trailerOn;
  byId('trailer-subtype-field').hidden = byId<HTMLSelectElement>('trailer-kind').value !== NON_PERIODIC;
  byId('active-hours-fields').hidden = !byId<HTMLInputElement>('active-hours-enabled').checked;
}

function currentIdKind(): VehicleIdKind {
  const checked = document.querySelector<HTMLInputElement>('input[name="id-kind"]:checked');
  return checked?.value === 'registrationDate' ? 'registrationDate' : 'vin';
}

// ---------------------------------------------------------------- estaciones

function renderChips(): void {
  const container = byId('selected-stations');
  const stations = [...selected.values()].sort((a, b) => a.name.localeCompare(b.name, 'es'));
  if (stations.length === 0) {
    container.replaceChildren(h('span', { className: 'empty', text: 'Ninguna estación seleccionada.' }));
    return;
  }
  container.replaceChildren(
    ...stations.map((station) => {
      const remove = h('button', { text: '×', attrs: { title: 'Quitar', 'aria-label': `Quitar ${station.name}` } });
      remove.onclick = () => {
        selected.delete(station.id);
        const box = document.querySelector<HTMLInputElement>(`input[data-station-id="${station.id}"]`);
        if (box) box.checked = false;
        renderChips();
        updateGroupCounts();
      };
      return h('span', { className: 'chip', attrs: { title: station.province } }, [station.name, remove]);
    }),
  );
}

function updateGroupCounts(): void {
  document.querySelectorAll<HTMLElement>('[data-province-count]').forEach((el) => {
    const province = catalog?.provinces.find((p) => p.id === el.dataset.provinceCount);
    if (!province) return;
    const count = province.stations.filter((s) => selected.has(s.id)).length;
    el.textContent = count ? `${count} de ${province.stations.length}` : `${province.stations.length}`;
  });
}

function renderStationList(): void {
  const list = byId('station-list');
  const search = byId<HTMLInputElement>('station-search');
  if (!catalog) {
    list.replaceChildren();
    search.hidden = true;
    return;
  }
  search.hidden = false;
  const query = normalizeText(search.value.trim());
  const groups = catalog.provinces.flatMap((province) => {
    const stations = province.stations.filter((s) => !query || normalizeText(s.name).includes(query));
    if (stations.length === 0) return [];
    const details = h('details');
    details.open = query.length > 0 || stations.some((s) => selected.has(s.id));
    details.append(
      h('summary', {}, [
        province.name,
        h('span', { className: 'count', attrs: { 'data-province-count': province.id } }),
      ]),
      h(
        'div',
        { className: 'stations' },
        stations.map((station) => {
          const box = h('input', { attrs: { type: 'checkbox', 'data-station-id': String(station.id) } });
          box.checked = selected.has(station.id);
          box.onchange = () => {
            if (box.checked) selected.set(station.id, { id: station.id, name: station.name, province: province.name });
            else selected.delete(station.id);
            renderChips();
            updateGroupCounts();
          };
          return h('label', {}, [box, station.name]);
        }),
      ),
    );
    return [details];
  });
  list.replaceChildren(...(groups.length ? groups : [h('p', { className: 'empty', text: '  No hay estaciones con ese nombre.' })]));
  updateGroupCounts();
}

function renderCatalogInfo(): void {
  if (!catalog) return;
  const count = catalog.provinces.reduce((n, p) => n + p.stations.length, 0);
  byId('catalog-info').textContent = `${count} estaciones cargadas de la web el ${formatDateTime(catalog.loadedAt)}. Marca las que te vengan bien.`;
}

// ---------------------------------------------------------------- formulario

/** Lee el formulario. `errors` contiene solo lo que impide enviarlo al backend. */
function readForm(): { config: Config; errors: FieldError[] } {
  const errors: FieldError[] = [];
  const value = (id: string) => byId<HTMLInputElement>(id).value.trim();

  const deadline = value('deadline');
  if (!deadline) errors.push({ field: 'deadline', message: 'Elige la fecha límite.' });

  const interval = Number(value('interval'));
  if (!Number.isInteger(interval) || interval < 5) {
    errors.push({ field: 'intervalMinutes', message: 'Indica cada cuántos minutos consultar (número entero, mínimo 5).' });
  }

  const activeOn = byId<HTMLInputElement>('active-hours-enabled').checked;
  const from = value('active-from');
  const to = value('active-to');
  if (activeOn && (!from || !to)) {
    errors.push({ field: 'activeHours', message: 'Indica la hora de inicio y la de fin.' });
  }

  const trailerOn = byId<HTMLInputElement>('trailer-enabled').checked;
  const config: Config = {
    vehicle: {
      plate: value('plate'),
      idKind: currentIdKind(),
      registrationDate: value('registration-date') || null,
      vin: value('vin') || null,
    },
    inspection: choiceFrom(byId('inspection-kind'), byId('inspection-subtype')),
    trailer: trailerOn
      ? { plate: value('trailer-plate'), inspection: choiceFrom(byId('trailer-kind'), byId('trailer-subtype')) }
      : null,
    stations: [...selected.values()],
    deadline,
    intervalMinutes: Number.isFinite(interval) ? Math.round(interval) : 0,
    activeHours: activeOn && from && to ? { from, to } : null,
    autostart: byId<HTMLInputElement>('autostart').checked,
  };
  return { config, errors };
}

function fillForm(config: Config | null, snapshot: Snapshot): void {
  byId<HTMLInputElement>('plate').value = config?.vehicle.plate ?? '';
  const idKind = config?.vehicle.idKind ?? 'vin';
  document.querySelectorAll<HTMLInputElement>('input[name="id-kind"]').forEach((r) => (r.checked = r.value === idKind));
  byId<HTMLInputElement>('vin').value = config?.vehicle.vin ?? '';
  byId<HTMLInputElement>('registration-date').value = config?.vehicle.registrationDate ?? '';
  byId<HTMLInputElement>('registration-date').max = isoDate(new Date());

  byId<HTMLInputElement>('trailer-enabled').checked = !!config?.trailer;
  byId<HTMLInputElement>('trailer-plate').value = config?.trailer?.plate ?? '';
  renderInspection(config?.inspection ?? null, config?.trailer?.inspection ?? null);

  selected.clear();
  for (const station of config?.stations ?? []) selected.set(station.id, station);
  renderChips();
  renderStationList();

  byId<HTMLInputElement>('deadline').value = config?.deadline ?? '';
  byId<HTMLInputElement>('deadline').min = isoDate(new Date());
  byId<HTMLInputElement>('interval').value = String(config?.intervalMinutes ?? snapshot.defaultIntervalMinutes);
  byId<HTMLInputElement>('interval').min = String(snapshot.minIntervalMinutes);
  byId<HTMLInputElement>('active-hours-enabled').checked = !!config?.activeHours;
  byId<HTMLInputElement>('active-from').value = config?.activeHours?.from ?? '08:00';
  byId<HTMLInputElement>('active-to').value = config?.activeHours?.to ?? '22:00';
  byId<HTMLInputElement>('autostart').checked = snapshot.autostart;
  updateVisibility();
}

function showBanner(snapshot: Snapshot): void {
  const banner = byId('config-banner');
  banner.classList.remove('error');
  if (snapshot.configProblem) {
    banner.textContent = snapshot.configProblem;
    banner.classList.add('error');
  } else if (!snapshot.config) {
    banner.textContent =
      'Bienvenido. 1) Escribe la matrícula y el bastidor (o la fecha de matriculación). 2) Pulsa «Cargar estaciones» y marca las que te interesen. 3) Elige la fecha límite y pulsa «Guardar». Después, inicia el vigilante.';
  } else if (snapshot.configErrors.length) {
    banner.textContent = 'La configuración guardada necesita cambios antes de poder vigilar. Revisa los campos marcados.';
    banner.classList.add('error');
  } else {
    banner.hidden = true;
    return;
  }
  banner.hidden = false;
}

// ---------------------------------------------------------------- acciones

async function withButton(id: string, run: () => Promise<void>): Promise<void> {
  const button = byId<HTMLButtonElement>(id);
  button.disabled = true;
  try {
    await run();
  } finally {
    button.disabled = false;
  }
}

async function loadStations(): Promise<void> {
  const { config } = readForm();
  const progress = byId('catalog-progress');
  showErrors([]);
  progress.hidden = false;
  progress.textContent = 'Conectando con la web…';
  try {
    const inspection = config.inspection.kind ? config.inspection : null;
    catalog = await api.loadCatalog(config.vehicle, inspection, config.trailer);
    renderInspection(config.inspection.kind ? config.inspection : null, config.trailer?.inspection ?? null);
    renderCatalogInfo();
    renderStationList();
    progress.hidden = true;
    toast('Datos del vehículo correctos. Estaciones cargadas.');
  } catch (e) {
    progress.hidden = true;
    if (isValidationError(e)) showErrors(e.errors);
    toast(errorMessage(e), 'error');
  }
}

async function save(): Promise<void> {
  const { config, errors } = readForm();
  if (errors.length) {
    showErrors(errors);
    toast('Revisa los campos marcados en rojo.', 'error');
    return;
  }
  try {
    const result = await api.saveConfig(config);
    showErrors([]);
    byId('config-banner').hidden = true;
    fillSelectsFromSaved(result.config);
    if (result.warning) {
      toast(result.warning, 'error');
      return;
    }
    const state = deps.getStatus().state;
    if (state === 'active' || state === 'error') {
      toast('Configuración guardada. El vigilante ya usa los nuevos datos.');
    } else {
      toast('Configuración guardada.', 'info', {
        label: 'Iniciar vigilante',
        run: async () => {
          try {
            await api.start();
            deps.showStatusTab();
          } catch (e) {
            toast(errorMessage(e), 'error');
          }
        },
      });
    }
  } catch (e) {
    if (isValidationError(e)) showErrors(e.errors);
    toast(errorMessage(e), 'error');
  }
}

/** Refleja la normalización del backend (p. ej. matrícula en mayúsculas). */
function fillSelectsFromSaved(config: Config): void {
  byId<HTMLInputElement>('plate').value = config.vehicle.plate;
  byId<HTMLInputElement>('vin').value = config.vehicle.vin ?? '';
  if (config.trailer) byId<HTMLInputElement>('trailer-plate').value = config.trailer.plate;
}

async function testNow(): Promise<void> {
  const { config, errors } = readForm();
  if (errors.length) {
    showErrors(errors);
    toast('Revisa los campos marcados en rojo.', 'error');
    return;
  }
  try {
    await api.checkNow(config);
    showErrors([]);
    deps.showStatusTab();
    toast('Comprobando… los resultados irán apareciendo en la tabla.');
  } catch (e) {
    if (isValidationError(e)) showErrors(e.errors);
    toast(errorMessage(e), 'error');
  }
}

async function testNotification(): Promise<void> {
  try {
    await api.testNotification();
    toast('Notificación enviada. Si no la ves, revisa las notificaciones de Windows y el modo «No molestar».');
  } catch (e) {
    toast(errorMessage(e), 'error');
  }
}

// ---------------------------------------------------------------- inicio

export function initConfigTab(snapshot: Snapshot, dependencies: Deps): void {
  deps = dependencies;
  catalog = snapshot.catalog;
  fillForm(snapshot.config, snapshot);
  renderCatalogInfo();
  showBanner(snapshot);
  if (snapshot.configErrors.length) showErrors(snapshot.configErrors);

  document.querySelectorAll('input[name="id-kind"]').forEach((r) => r.addEventListener('change', updateVisibility));
  for (const id of ['inspection-kind', 'trailer-kind', 'trailer-enabled', 'active-hours-enabled']) {
    byId(id).addEventListener('change', updateVisibility);
  }
  byId('station-search').addEventListener('input', renderStationList);
  byId('load-stations').addEventListener('click', () => withButton('load-stations', loadStations));
  byId('save').addEventListener('click', () => withButton('save', save));
  byId('test-now').addEventListener('click', () => withButton('test-now', testNow));
  byId('test-notification').addEventListener('click', () => withButton('test-notification', testNotification));
}

export function setCatalogProgress(message: string): void {
  const progress = byId('catalog-progress');
  if (!byId<HTMLButtonElement>('load-stations').disabled) return;
  progress.hidden = false;
  progress.textContent = message;
}
