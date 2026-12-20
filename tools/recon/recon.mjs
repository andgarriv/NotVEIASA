// Herramienta de reconocimiento de itvcita.com — SOLO DESARROLLO, no forma parte de la app.
//
// Abre un Chromium visible y permite manejarlo paso a paso desde la terminal, guardando en
// cada paso el HTML, una captura de pantalla y las peticiones de red (documentos/XHR).
//
// Uso:
//   node recon.mjs launch                      abre Chromium (CDP en 127.0.0.1:9333) y espera
//   node recon.mjs goto   <url> <nombre>       navega y vuelca la página
//   node recon.mjs fill   <selector> <valor>   rellena un campo
//   node recon.mjs select <selector> <valor>   elige una opción (por value)
//   node recon.mjs click  <selector> <nombre>  pulsa, espera la carga y vuelca la página
//   node recon.mjs dump   <nombre>             vuelca la página actual (RECON_VIEWPORT=1: solo lo visible)
//   node recon.mjs eval   "<expresión js>"     evalúa en la página e imprime el resultado
//
// Las salidas contienen datos personales: van a RECON_OUT (por defecto %TEMP%\itv-recon),
// nunca al repositorio. Los fixtures de tests se generan después, anonimizados.

import { chromium } from 'playwright';
import fs from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';

const OUT = process.env.RECON_OUT ?? path.join(os.tmpdir(), 'itv-recon');
// También sirve para manejar la propia app: arrancarla con
// WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--remote-debugging-port=9333 y usar los mismos comandos.
const CDP = process.env.RECON_CDP ?? 'http://127.0.0.1:9333';
const STATIC = new Set(['image', 'stylesheet', 'font', 'media']);

async function launch() {
  await fs.mkdir(OUT, { recursive: true });
  const context = await chromium.launchPersistentContext(path.join(OUT, 'profile'), {
    headless: false,
    viewport: null,
    args: ['--remote-debugging-port=9333'],
  });
  console.log(`Chromium abierto. Salidas en ${OUT}. Cierra la ventana para terminar.`);
  context.on('close', () => process.exit(0));
}

async function connect() {
  const browser = await chromium.connectOverCDP(CDP);
  const context = browser.contexts()[0];
  const pages = context.pages();
  // En la app, la página útil es la de Tauri (tauri.localhost / localhost:1420).
  const page = pages.find((p) => /tauri\.localhost|localhost:1420/.test(p.url())) ?? pages.at(-1) ?? (await context.newPage());
  return { context, page };
}

function recordNetwork(context, step) {
  const entries = [];
  context.on('response', async (res) => {
    const req = res.request();
    if (STATIC.has(req.resourceType())) return;
    const headers = await res.allHeaders().catch(() => ({}));
    const isXhr = ['xhr', 'fetch'].includes(req.resourceType());
    const body = isXhr ? (await res.text().catch(() => '')).slice(0, 2000) : null;
    entries.push({
      responseBody: body,
      step,
      type: req.resourceType(),
      method: req.method(),
      url: req.url(),
      postData: req.postData() ?? null,
      status: res.status(),
      contentType: headers['content-type'] ?? null,
      setCookie: (headers['set-cookie'] ?? '')
        .split('\n')
        .filter(Boolean)
        .map((c) => c.split('=')[0]),
      location: headers['location'] ?? null,
    });
  });
  return async () => {
    if (entries.length === 0) return;
    const lines = entries.map((e) => JSON.stringify(e)).join('\n') + '\n';
    await fs.appendFile(path.join(OUT, 'network.jsonl'), lines);
    console.log('--- red ---');
    for (const e of entries) {
      console.log(`${e.status} ${e.method} ${e.type} ${e.url}${e.location ? ' -> ' + e.location : ''}`);
      if (e.postData) console.log(`    body: ${e.postData}`);
      if (e.setCookie.length) console.log(`    set-cookie: ${e.setCookie.join(', ')}`);
      if (e.responseBody !== null) console.log(`    respuesta: ${JSON.stringify(e.responseBody)}`);
    }
  };
}

async function settle(page) {
  await page.waitForLoadState('load', { timeout: 30_000 }).catch(() => {});
  await page.waitForLoadState('networkidle', { timeout: 10_000 }).catch(() => {});
}

async function dump(page, name) {
  await fs.mkdir(OUT, { recursive: true });
  const existing = (await fs.readdir(OUT)).filter((f) => f.endsWith('.html')).length;
  const base = `${String(existing + 1).padStart(2, '0')}_${name}`;
  await fs.writeFile(path.join(OUT, `${base}.html`), await page.content());
  await page.screenshot({ path: path.join(OUT, `${base}.png`), fullPage: process.env.RECON_VIEWPORT !== '1' }).catch(() => {});

  const summary = await page.evaluate(() => {
    const visible = (el) => !!(el.offsetWidth || el.offsetHeight || el.getClientRects().length);
    const forms = [...document.forms].map((f) => ({
      name: f.getAttribute('name'),
      id: f.id,
      method: f.method,
      action: f.getAttribute('action'),
      fields: [...f.elements]
        .filter((el) => el.name)
        .map((el) => ({
          tag: el.tagName.toLowerCase(),
          type: el.type,
          name: el.name,
          id: el.id,
          value: el.tagName === 'SELECT' ? el.value : el.value?.slice(0, 60),
          visible: visible(el),
          onchange: el.getAttribute('onchange'),
          onclick: el.getAttribute('onclick'),
          options:
            el.tagName === 'SELECT'
              ? [...el.options].map((o) => `${o.value}=${o.textContent.trim().replace(/\s+/g, ' ')}`)
              : undefined,
        })),
    }));
    const errors = [...document.querySelectorAll('.error, .mensaje, .errores, .alert')]
      .filter(visible)
      .map((e) => e.textContent.trim().replace(/\s+/g, ' '))
      .filter(Boolean);
    const html = document.documentElement.outerHTML.toLowerCase();
    const captcha = ['captcha', 'recaptcha', 'hcaptcha', 'turnstile', 'g-recaptcha'].filter((k) =>
      html.includes(k),
    );
    const headings = [...document.querySelectorAll('h1,h2,h3,h4')]
      .filter(visible)
      .map((h) => h.textContent.trim().replace(/\s+/g, ' '));
    return { url: location.href, title: document.title, headings, errors, captcha, forms };
  });
  console.log(`=== ${base} ===`);
  console.log(JSON.stringify(summary, null, 1));
}

async function main() {
  const [cmd, a, b] = process.argv.slice(2);
  if (cmd === 'launch') return launch();

  const { context, page } = await connect();
  const flush = recordNetwork(context, `${cmd} ${a ?? ''}`.trim());
  switch (cmd) {
    case 'goto':
      await page.goto(a);
      await settle(page);
      await flush();
      await dump(page, b ?? 'pagina');
      break;
    case 'fill':
      await page.fill(a, b ?? '');
      await page.dispatchEvent(a, 'change');
      await flush();
      console.log(`ok fill ${a}`);
      break;
    case 'select':
      await page.selectOption(a, b);
      await settle(page);
      await flush();
      console.log(`ok select ${a} = ${b}`);
      break;
    case 'click':
      await page.click(a, { timeout: 15_000 });
      await settle(page);
      await flush();
      await dump(page, b ?? 'tras_click');
      break;
    case 'dump':
      await dump(page, a ?? 'pagina');
      break;
    case 'eval': {
      const result = await page.evaluate(a);
      await flush();
      console.log(typeof result === 'string' ? result : JSON.stringify(result, null, 1));
      break;
    }
    default:
      console.error('Comando desconocido. Mira la cabecera de recon.mjs.');
      process.exitCode = 2;
  }
  process.exit();
}

main().catch((err) => {
  console.error(`ERROR: ${err.message}`);
  process.exit(1);
});
