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

export interface ActiveHours {
  from: string; // HH:MM
  to: string;
}

export interface Config {
  vehicle: Vehicle;
  inspection: InspectionChoice;
  trailer: Trailer | null;
  stations: StationRef[];
  deadline: string; // AAAA-MM-DD
  intervalMinutes: number;
  activeHours: ActiveHours | null;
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

export interface Snapshot {
  version: string;
  config: Config | null;
  configErrors: FieldError[];
  configProblem: string | null;
  status: WatcherStatus;
  stations: StationResult[];
  alerts: AlertRecord[];
  catalog: SiteCatalog | null;
  autostart: boolean;
  defaultIntervalMinutes: number;
  minIntervalMinutes: number;
  bookingUrl: string;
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
  return 'Error inesperado. Consulta el registro.';
}

export const api = {
  snapshot: () => invoke<Snapshot>('get_snapshot'),
  saveConfig: (config: Config) => invoke<SaveResult>('save_config', { config }),
  loadCatalog: (vehicle: Vehicle, inspection: InspectionChoice | null, trailer: Trailer | null) =>
    invoke<SiteCatalog>('load_site_catalog', { vehicle, inspection, trailer }),
  start: () => invoke<void>('start_watcher'),
  pause: () => invoke<void>('pause_watcher'),
  checkNow: (config: Config | null) => invoke<void>('check_now', { config }),
  testNotification: () => invoke<void>('test_notification'),
  openLogs: () => invoke<void>('open_logs_folder'),
  logTail: (lines: number) => invoke<string[]>('get_log_tail', { lines }),
};

export const events = {
  onStatus: (cb: (s: WatcherStatus) => void): Promise<UnlistenFn> =>
    listen<WatcherStatus>('status-changed', (e) => cb(e.payload)),
  onStation: (cb: (r: StationResult) => void): Promise<UnlistenFn> =>
    listen<StationResult>('station-updated', (e) => cb(e.payload)),
  onAlert: (cb: (a: AlertRecord) => void): Promise<UnlistenFn> => listen<AlertRecord>('alert-sent', (e) => cb(e.payload)),
  onCatalogProgress: (cb: (p: CatalogProgress) => void): Promise<UnlistenFn> =>
    listen<CatalogProgress>('catalog-progress', (e) => cb(e.payload)),
};
