// The 「서버 연결」 screen (setup.html). A plain browser script: no module, no Node. window.zmBaton
// comes from dist/setup-preload.js and is the page's only way to the app.
'use strict';
(() => {
  const bridge = window.zmBaton;
  const form = document.getElementById('connect');
  const field = document.getElementById('server');
  const button = document.getElementById('go');
  const problem = document.getElementById('problem');

  void bridge.suggested().then((s) => {
    if (!field.value) field.value = s;
    field.select();
  });

  form.addEventListener('submit', async (e) => {
    e.preventDefault();
    button.disabled = true;
    button.textContent = '확인하는 중…';
    problem.hidden = true;
    const result = await bridge.connect(field.value);
    if (!result.ok) {
      problem.textContent = result.message || '연결하지 못했다';
      problem.hidden = false;
      button.disabled = false;
      button.textContent = '연결';
      field.focus();
    }
  });
})();
