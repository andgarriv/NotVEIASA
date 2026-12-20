// Pinta con el último tema usado antes de cargar la página, para que no parpadee al abrir.
// La lógica completa (tema de Windows, botón) está en src/theme.ts, con las mismas claves.
(function () {
  function read(key) {
    try {
      return localStorage.getItem(key);
    } catch (e) {
      return null;
    }
  }
  var mode = read('notveiasa-theme');
  var last = read('notveiasa-theme-actual');
  var theme = mode === 'light' || mode === 'dark' ? mode : last;
  if (theme !== 'light' && theme !== 'dark') {
    theme = window.matchMedia('(prefers-color-scheme: dark)').matches ? 'dark' : 'light';
  }
  document.documentElement.dataset.theme = theme;
})();
