// Tipos y llamadas al backend (Rust). Los nombres coinciden con los structs de `src-tauri`
// (serializados en camelCase).

import { invoke } from '@tauri-apps/api/core';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';

export type VehicleIdKind = 'vin' | 'registrationDate';

export interface Vehicle {
  plate: string;
  idKind: VehicleIdKind;
  registrationDate: string | null; // AAAA-MM-DD
  vin: string | null;
}

export interface InspectionChoice {
  kind: string;
  kindLabel: string;
  subtype: string | null;
  subtypeLabel: string | null;
}

export interface Trailer {
  plate: string;
  inspection: InspectionChoice;
}

export interface StationRef {
  id: number;
  name: string;
  province: string;
}

export interface HourRange {
  from: string; // HH:MM
  to: string;
}

/** Datos que pide la web para confirmar la cita (reserva asistida). */
export interface BookingContact {
  name: string;
  surname: string;
  postalCode: string;
  phone: string;
  email: string;
}

export interface Config {
  vehicle: Vehicle;
  inspection: InspectionChoice;
  trailer: Trailer | null;
  stations: StationRef[];
  startDate: string | null; // AAAA-MM-DD
  deadline: string;
  /** Horas a las que interesa la cita. */
  slotHours: HourRange | null;
  intervalMinutes: number;
  /** Horas a las que se consulta la web. */
  activeHours: HourRange | null;
  autostart: boolean;
}

export interface FieldError {
  field: string;
  message: string;
}

export type WatcherState = 'unconfigured' | 'paused' | 'active' | 'error';

export interface WatcherStatus {
  state: WatcherState;
  checking: boolean;
  message: string | null;
  nextCheckAt: string | null;
  lastCheckAt: string | null;
}

export type Outcome = 'available' | 'noAvailability' | 'error';

export interface StationResult {
  stationId: number;
  stationName: string;
  firstDate: string | null;
  firstTime: string | null; // HH:MM:SS
  meetsDeadline: boolean;
  checkedAt: string;
  outcome: Outcome;
  message: string | null;
}

export interface AlertRecord {
  stationId: number;
  stationName: string;
  slotDate: string;
  slotTime: string;
  sentAt: string;
}

export interface SelectOption {
  value: string;
  label: string;
}

export interface InspectionOptions {
  vehicleTypes: SelectOption[];
  vehicleNonPeriodic: SelectOption[];
  trailerTypes: SelectOption[];
  trailerNonPeriodic: SelectOption[];
  plateIsTrailer: boolean;
}

export interface StationEntry {
  id: number;
  name: string;
}

export interface ProvinceStations {
  id: string;
  name: string;
  stations: StationEntry[];
}

export interface SiteCatalog {
  loadedAt: string;
  inspection: InspectionOptions;
  provinces: ProvinceStations[];
}

/** Cita ya reservada. */
export interface Appointment {
  locator: string;
  plate: string;
  station: string;
  date: string; // AAAA-MM-DD
  time: string; // HH:MM:SS
}

/** Reserva en curso (ver booking.rs). */
export interface BookingView {
  /** La cita que se está cambiando. `null` = reserva nueva. */
  current: Appointment | null;
  stations: StationRef[];
  stationId: number | null;
  /** `null` = la estación elegida no tiene citas. */
  offer: {
    station: string;
    date: string;
    time: string;
    times: string[];
    /** Operación que pide la web; la resuelve la persona. */
    question: string;
    fits: boolean;
  } | null;
}

export type ConfirmResult =
  | { kind: 'confirmed'; appointment: Appointment }
  | { kind: 'retry'; message: string; view: BookingView };

export interface Snapshot {
  version: string;
  config: Config | null;
  configErrors: FieldError[];
  configProblem: string | null;
  status: WatcherStatus;
  stations: StationResult[];
  alerts: AlertRecord[];
  catalog: SiteCatalog | null;
  appointment: Appointment | null;
  autostart: boolean;
  /** Datos de contacto guardados. */
  contact: BookingContact | null;
  defaultIntervalMinutes: number;
  minIntervalMinutes: number;
}

export interface SaveResult {
  config: Config;
  warning: string | null;
}

export interface CatalogProgress {
  message: string;
  done: number;
  total: number;
}

export type CommandError = { kind: 'validation'; errors: FieldError[] } | { kind: 'failed'; message: string };

export function isValidationError(e: unknown): e is { kind: 'validation'; errors: FieldError[] } {
  return typeof e === 'object' && e !== null && (e as CommandError).kind === 'validation';
}

/** Mensaje legible para cualquier error devuelto por un comando. */
export function errorMessage(e: unknown): string {
  if (typeof e === 'string') return e;
  if (typeof e === 'object' && e !== null) {
    const err = e as CommandError;
    if (err.kind === 'failed') return err.message;
    if (err.kind === 'validation') return 'Revisa los campos marcados en rojo.';
  }
  return 'Error inesperado. Inténtalo otra vez.';
}

export const api = {
  snapshot: () => invoke<Snapshot>('get_snapshot'),
  saveConfig: (config: Config) => invoke<SaveResult>('save_config', { config }),
  loadCatalog: (vehicle: Vehicle, inspection: InspectionChoice | null, trailer: Trailer | null) =>
    invoke<SiteCatalog>('load_site_catalog', { vehicle, inspection, trailer }),
  start: (contact: BookingContact | null) => invoke<void>('start_watcher', { contact }),
  /** Cambia los datos de la reserva asistida (`null` = solo avisar). */
  saveContact: (contact: BookingContact | null) => invoke<void>('save_contact', { contact }),
  pause: () => invoke<void>('pause_watcher'),
  checkNow: () => invoke<void>('check_now'),
  /** Estación con un hueco cuya reserva hay que preparar ya. Solo la devuelve una vez. */
  takeBookingRequest: () => invoke<number | null>('take_booking_request'),
  /** Sin estación, prepara el cambio de la cita guardada. */
  startBooking: (stationId: number | null) => invoke<BookingView>('start_booking', { stationId }),
  chooseStation: (stationId: number) => invoke<BookingView>('choose_station', { stationId }),
  chooseTime: (time: string) => invoke<BookingView>('choose_time', { time }),
  confirmBooking: (answer: string) => invoke<ConfirmResult>('confirm_booking', { answer }),
  saveAppointment: (locator: string) => invoke<void>('save_appointment', { locator }),
  /** `false` = la web ya no la tiene y se ha quitado de la app. */
  refreshAppointment: () => invoke<boolean>('refresh_appointment'),
  forgetAppointment: () => invoke<void>('forget_appointment'),
  cancelAppointment: () => invoke<void>('cancel_appointment'),
  closeBooking: () => invoke<void>('close_booking'),
  testNotification: () => invoke<void>('test_notification'),
  /** Borra todo lo guardado en este equipo. No anula la cita en la web. */
  wipeData: () => invoke<void>('wipe_data'),
};

export const events = {
  onStatus: (cb: (s: WatcherStatus) => void): Promise<UnlistenFn> =>
    listen<WatcherStatus>('status-changed', (e) => cb(e.payload)),
  onStation: (cb: (r: StationResult) => void): Promise<UnlistenFn> =>
    listen<StationResult>('station-updated', (e) => cb(e.payload)),
  onAlert: (cb: (a: AlertRecord) => void): Promise<UnlistenFn> => listen<AlertRecord>('alert-sent', (e) => cb(e.payload)),
  /** Hay que preparar una reserva: `takeBookingRequest` dice en qué estación. */
  onBookingRequested: (cb: () => void): Promise<UnlistenFn> => listen('booking-requested', cb),
  onAppointment: (cb: (a: Appointment | null) => void): Promise<UnlistenFn> =>
    listen<Appointment | null>('appointment-changed', (e) => cb(e.payload)),
  onCatalogProgress: (cb: (p: CatalogProgress) => void): Promise<UnlistenFn> =>
    listen<CatalogProgress>('catalog-progress', (e) => cb(e.payload)),
};
