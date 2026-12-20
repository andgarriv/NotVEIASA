// Utilidades mínimas de DOM y mensajes emergentes.

export function byId<T extends HTMLElement = HTMLElement>(id: string): T {
  const element = document.getElementById(id);
  if (!element) throw new Error(`Falta el elemento #${id} en index.html`);
  return element as T;
}

/** Crea un elemento con texto, clases y atributos. */
export function h<K extends keyof HTMLElementTagNameMap>(
  tag: K,
  options: { text?: string; className?: string; attrs?: Record<string, string> } = {},
  children: (Node | string)[] = [],
): HTMLElementTagNameMap[K] {
  const element = document.createElement(tag);
  if (options.text !== undefined) element.textContent = options.text;
  if (options.className) element.className = options.className;
  for (const [name, value] of Object.entries(options.attrs ?? {})) element.setAttribute(name, value);
  element.append(...children);
  return element;
}

let toastTimer: number | undefined;

/** Mensaje emergente en la parte inferior, con un botón de acción opcional. */
export function toast(
  text: string,
  kind: 'info' | 'error' = 'info',
  action?: { label: string; run: () => void | Promise<void> },
): void {
  const box = byId('toast');
  const button = byId<HTMLButtonElement>('toast-action');
  byId('toast-text').textContent = text;
  box.classList.toggle('error', kind === 'error');
  button.hidden = !action;
  button.onclick = action
    ? async () => {
        box.hidden = true;
        await action.run();
      }
    : null;
  if (action) button.textContent = action.label;
  box.hidden = false;
  window.clearTimeout(toastTimer);
  toastTimer = window.setTimeout(() => (box.hidden = true), action || kind === 'error' ? 9000 : 4500);
}
