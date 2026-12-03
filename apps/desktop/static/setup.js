// The 「서버 연결」 screen (setup.html). A plain browser script: no module, no Node. window.zmBaton
// comes from dist/setup-preload.js and is the page's only way to the app.
'use strict';
(() => {
  const bridge = window.zmBaton;
  const form = document.getElementById('connect');
  const field = document.getElementById('server');
  const button = document.getElementById('go');
  const problem = document.getElementById('problem');

  const say = (message) => {
    problem.textContent = message;
    problem.hidden = false;
  };

  void bridge.suggested().then((s) => {
    if (s && !field.value) field.value = s.server;
    if (s && s.problem) say(s.problem);
    field.select();
  });

  form.addEventListener('submit', async (e) => {
    e.preventDefault();
    button.disabled = true;
    button.textContent = '확인하는 중…';
    problem.hidden = true;
    const result = await bridge.connect(field.value);
    if (!result.ok) {
      say(result.message || '연결하지 못했다');
      button.disabled = false;
      button.textContent = '연결';
      field.focus();
    }
  });
})();
