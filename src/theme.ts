// Tema claro/oscuro. De primeras es automático (el del sistema); al pulsar el botón se alterna solo
// entre claro y oscuro, y la elección se guarda en este equipo.
//
// El tema de Windows se pregunta a Tauri al abrir, y no a `prefers-color-scheme`: WebView2
// guarda en su carpeta de datos el último tema que se le aplicó, así que esa consulta no es
// fiable. Después se aplica siempre un tema explícito a la ventana (barra de título incluida) y
// a la página. En Android es al revés: Tauri no sabe el tema y la consulta sí es fiable. public/theme.js pinta con el último tema usado para que no parpadee al abrir.

import { getCurrentWindow } from '@tauri-apps/api/window';
import { byId, isAndroid } from './dom';

type ThemeMode = 'system' | 'light' | 'dark';
type Theme = 'light' | 'dark';

const MODE_KEY = 'notveiasa-theme';
const LAST_THEME_KEY = 'notveiasa-theme-actual';

const LABELS: Record<ThemeMode, string> = {
  system: `Tema automático (el ${isAndroid ? 'del móvil' : 'de Windows'})`,
  light: 'Tema claro',
  dark: 'Tema oscuro',
};

// Iconos fijos (no contienen datos del usuario).
const ICONS: Record<ThemeMode, string> = {
  system:
    '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><circle cx="12" cy="12" r="8.5"/><path d="M12 3.5a8.5 8.5 0 0 1 0 17z" fill="currentColor" stroke="none"/></svg>',
  light:
    '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><circle cx="12" cy="12" r="4"/><path d="M12 2.5v2M12 19.5v2M4.6 4.6l1.4 1.4M18 18l1.4 1.4M2.5 12h2M19.5 12h2M4.6 19.4 6 18M18 6l1.4-1.4"/></svg>',
  dark: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linejoin="round"><path d="M20 14.2A8.5 8.5 0 1 1 9.8 4a6.8 6.8 0 0 0 10.2 10.2z"/></svg>',
};

/** Tema del sistema al abrir la app (antes de forzar ninguno). */
let systemTheme: Theme = 'light';

function read(key: string): string | null {
  try {
    return localStorage.getItem(key);
  } catch {
    return null;
  }
}

function write(key: string, value: string): void {
  try {
    localStorage.setItem(key, value);
  } catch {
    // Sin almacenamiento el cambio dura hasta cerrar la app.
  }
}

function savedMode(): ThemeMode {
  const value = read(MODE_KEY);
  return value === 'light' || value === 'dark' ? value : 'system';
}

/** El contrario del que se ve ahora, para que cada clic cambie algo. */
function nextTheme(): Theme {
  return document.documentElement.dataset.theme === 'dark' ? 'light' : 'dark';
}

function apply(mode: ThemeMode): void {
  const theme: Theme = mode === 'system' ? systemTheme : mode;
  document.documentElement.dataset.theme = theme;
  write(LAST_THEME_KEY, theme);
  getCurrentWindow()
    .setTheme(theme)
    .catch(() => undefined);

  const button = byId<HTMLButtonElement>('theme-toggle');
  const next = nextTheme();
  button.innerHTML = ICONS[mode];
  const nextLabel = LABELS[next].charAt(0).toLowerCase() + LABELS[next].slice(1);
  button.title = `${LABELS[mode]}. Pulsa para cambiar a: ${nextLabel}.`;
  button.setAttribute('aria-label', button.title);
}

/** Olvida el tema elegido y vuelve al del sistema (se aplica al recargar la página). */
export async function resetTheme(): Promise<void> {
  try {
    localStorage.removeItem(MODE_KEY);
    localStorage.removeItem(LAST_THEME_KEY);
  } catch {
    // Sin almacenamiento no hay nada que olvidar.
  }
  await getCurrentWindow()
    .setTheme(null)
    .catch(() => undefined);
}

async function readSystemTheme(): Promise<Theme> {
  if (isAndroid) return window.matchMedia('(prefers-color-scheme: dark)').matches ? 'dark' : 'light';
  return (await getCurrentWindow().theme()) === 'dark' ? 'dark' : 'light';
}

export async function initTheme(): Promise<void> {
  try {
    systemTheme = await readSystemTheme();
  } catch {
    systemTheme = document.documentElement.dataset.theme === 'dark' ? 'dark' : 'light';
  }
  apply(savedMode());
  byId('theme-toggle').addEventListener('click', () => {
    const next = nextTheme();
    write(MODE_KEY, next);
    apply(next);
  });
}
