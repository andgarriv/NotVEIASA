// Tema claro/oscuro: automático (el de Windows), claro u oscuro. Se guarda en este equipo.
//
// El tema de Windows se pregunta a Tauri al abrir, y no a `prefers-color-scheme`: WebView2
// guarda en su carpeta de datos el último tema que se le aplicó, así que esa consulta no es
// fiable. Después se aplica siempre un tema explícito a la ventana (barra de título incluida) y
// a la página. public/theme.js pinta con el último tema usado para que no parpadee al abrir.

import { getCurrentWindow } from '@tauri-apps/api/window';
import { byId } from './dom';

type ThemeMode = 'system' | 'light' | 'dark';
type Theme = 'light' | 'dark';

const MODE_KEY = 'notveiasa-theme';
const LAST_THEME_KEY = 'notveiasa-theme-actual';
const ORDER: ThemeMode[] = ['system', 'light', 'dark'];

const LABELS: Record<ThemeMode, string> = {
  system: 'Tema automático (el de Windows)',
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

/** Tema de Windows al abrir la app (antes de forzar ninguno). */
let windowsTheme: Theme = 'light';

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

function apply(mode: ThemeMode): void {
  const theme: Theme = mode === 'system' ? windowsTheme : mode;
  document.documentElement.dataset.theme = theme;
  write(LAST_THEME_KEY, theme);
  getCurrentWindow()
    .setTheme(theme)
    .catch(() => undefined);

  const button = byId<HTMLButtonElement>('theme-toggle');
  const next = ORDER[(ORDER.indexOf(mode) + 1) % ORDER.length];
  button.innerHTML = ICONS[mode];
  const nextLabel = LABELS[next].charAt(0).toLowerCase() + LABELS[next].slice(1);
  button.title = `${LABELS[mode]}. Pulsa para cambiar a: ${nextLabel}.`;
  button.setAttribute('aria-label', button.title);
}

export async function initTheme(): Promise<void> {
  try {
    windowsTheme = (await getCurrentWindow().theme()) === 'dark' ? 'dark' : 'light';
  } catch {
    windowsTheme = document.documentElement.dataset.theme === 'dark' ? 'dark' : 'light';
  }
  apply(savedMode());
  byId('theme-toggle').addEventListener('click', () => {
    const next = ORDER[(ORDER.indexOf(savedMode()) + 1) % ORDER.length];
    write(MODE_KEY, next);
    apply(next);
  });
}
